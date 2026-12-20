//! Real X11 fixture. This test owns its display and changes global pointer,
//! keyboard focus and clipboard state. Run only inside a fresh Xvfb server.
use super::*;
use crate::tools::input::InputTarget;
use x11rb::{protocol::Event, wrapper::ConnectionExt as _};

#[test]
#[ignore = "requires an isolated Xvfb display without a WM, xclip and xdotool"]
fn x11_desktop_round_trip() -> Result<()> {
    let x = X11::connect()?;
    let conn = &x.conn;
    let id = conn.generate_id()?;
    let pid = std::process::id() as i32;
    let title = "Nova X11 fixture";
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        id,
        x.root,
        40,
        50,
        160,
        100,
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new()
            .background_pixel(0x00aa77)
            .event_mask(EventMask::KEY_PRESS | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE),
    )?
    .check()?;
    conn.change_property8(
        PropMode::REPLACE,
        id,
        AtomEnum::WM_NAME,
        AtomEnum::STRING,
        title.as_bytes(),
    )?
    .check()?;
    conn.change_property32(
        PropMode::REPLACE,
        id,
        x.atoms._NET_WM_PID,
        AtomEnum::CARDINAL,
        &[pid as u32],
    )?
    .check()?;
    conn.map_window(id)?.check()?;
    conn.set_input_focus(InputFocus::PARENT, id, x11rb::CURRENT_TIME)?
        .check()?;
    let target = Some((pid, u64::from(id)));
    assert_eq!(active_window(), target);
    assert_eq!(window_at(80, 80), target);
    assert!(capture_live_window(pid + 1, id.into()).is_err());
    let shot = screen_capture()
        .capture_window(title)
        .map_err(anyhow::Error::msg)?;
    assert_eq!(shot.window_pid, Some(pid));
    assert_eq!(shot.view.origin, (40., 50.));
    assert_eq!(shot.image.dimensions(), (160, 100));
    assert_eq!(shot.image.get_pixel(0, 0).0, [0, 170, 119]);
    let crop = screen_capture()
        .capture_region((41., 51., 20., 20.))
        .map_err(anyhow::Error::msg)?;
    assert_eq!(crop.image.dimensions(), (20, 20));
    assert_eq!(crop.image.get_pixel(0, 0), shot.image.get_pixel(0, 0));
    let display = screen_capture()
        .capture_display()
        .map_err(anyhow::Error::msg)?;
    assert!(display.view.region.0 >= 200. && display.view.region.1 >= 150.);
    input().mouse_move(10., 10.)?;
    assert!(input()
        .left_click_at(80., 80., InputTarget::Pid(pid + 1))
        .is_err());
    let recipient = InputTarget::Pid(pid);
    input().left_click_at(80., 80., recipient)?;
    assert_eq!(input().cursor_position()?, (10., 10.));
    input().scroll_at(80., 80., -1, recipient)?;
    input().type_text("nova", recipient)?;
    input().key_combo("ctrl+a", recipient)?;
    let mut buttons = Vec::new();
    let mut releases = Vec::new();
    let mut keys = 0;
    while let Some(event) = conn.poll_for_event()? {
        match event {
            Event::ButtonPress(event) => buttons.push(event.detail),
            Event::ButtonRelease(event) => releases.push(event.detail),
            Event::KeyPress(_) => keys += 1,
            _ => {}
        }
    }
    assert_eq!(buttons, vec![1, 5]);
    assert_eq!(releases, buttons);
    assert!(keys >= 6, "missing X11 key events: {keys}");
    clipboard().write("测试 Nova")?;
    assert_eq!(clipboard().read()?, "测试 Nova");
    conn.destroy_window(id)?.check()?;
    Ok(())
}

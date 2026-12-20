//! GTK 4 leaves stacking and global coordinates to the compositor. Use EWMH
//! only when GTK has given us a real X11 surface. Never move the pointer.
use anyhow::Result;
use gdk4_x11::X11Surface;
use gtk4::prelude::*;
use std::cell::Cell;
use x11rb::{connection::Connection, protocol::xproto::*};

pub(super) fn attach(surface: &X11Surface) -> Result<()> {
    surface.display().sync();
    let (conn, screen) = x11rb::connect(None)?;
    let root = conn.setup().roots[screen].root;
    let id = surface.xid() as u32;
    let state = conn.intern_atom(false, b"_NET_WM_STATE")?.reply()?.atom;
    let above = conn
        .intern_atom(false, b"_NET_WM_STATE_ABOVE")?
        .reply()?
        .atom;
    let event = ClientMessageEvent::new(32, id, state, [1, above, 0, 1, 0]);
    conn.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )?
    .check()?;

    // A window moved to the lower right still needs room for the editor
    // and the full reply. Preserve its lower right corner on size changes.
    let previous = Cell::new((surface.width(), surface.height()));
    surface.connect_layout(move |surface, w, h| {
        let (old_w, old_h) = previous.replace((w, h));
        if (old_w, old_h) == (w, h) || old_w <= 1 || old_h <= 1 {
            return;
        }
        let Some(monitor) = surface.display().monitor_at_surface(surface) else {
            return;
        };
        let bounds = monitor.geometry();
        let scale = surface.scale_factor();
        let reposition = || -> Result<()> {
            let origin = conn.translate_coordinates(id, root, 0, 0)?.reply()?;
            let x = adjust(origin.dst_x, old_w, w, bounds.x(), bounds.width(), scale);
            let y = adjust(origin.dst_y, old_h, h, bounds.y(), bounds.height(), scale);
            conn.configure_window(id, &ConfigureWindowAux::new().x(x).y(y))?
                .check()?;
            Ok(())
        };
        if let Err(error) = reposition() {
            tracing::debug!(%error,"Could not move the resized panel");
        }
    });
    Ok(())
}

fn adjust(origin: i16, old: i32, new: i32, start: i32, length: i32, scale: i32) -> i32 {
    (i32::from(origin) + (old - new) * scale)
        .clamp(start * scale, (start + (length - new).max(0)) * scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_and_replies_fit_after_dragging_to_an_edge() {
        assert_eq!(adjust(1884, 36, 440, 0, 1920, 1), 1480);
        assert_eq!(adjust(1480, 440, 36, 0, 1920, 1), 1884);
        assert_eq!(adjust(-1900, 36, 440, -1920, 1920, 1), -1920);
        assert_eq!(adjust(1920, 36, 440, 960, 960, 2), 1920);
        assert_eq!(adjust(32, 36, 440, 0, 360, 1), 0);
    }
}

use super::{helper, is_wayland, Desktop, X11};
use crate::{
    error::{NovaError, Result as Native},
    platform::{Clipboard, InputInjector},
    tools::input::InputTarget,
};
use anyhow::{bail, ensure, Result};
use serde_json::json;
use x11rb::protocol::{xproto::*, xtest::ConnectionExt as _};

fn input<T>(f: impl FnOnce(&X11) -> Result<T>) -> Native<T> {
    X11::connect()
        .and_then(|x| f(&x))
        .map_err(|e| NovaError::Input(e.to_string()))
}
fn combo(keys: &str) -> Result<String> {
    let mut result = Vec::new();
    let mut main = false;
    for token in keys.split('+') {
        let name = token.trim().to_ascii_lowercase();
        let key = match name.as_str() {
            "shift" => "Shift_L",
            "ctrl" | "control" => "Control_L",
            "alt" | "option" => "Alt_L",
            "cmd" | "command" | "super" | "win" | "meta" => "Super_L",
            other => {
                ensure!(!main, "expected one non-modifier key");
                main = true;
                match other {
                    "esc" | "escape" => "Escape",
                    "space" => "space",
                    "backspace" => "BackSpace",
                    "tab" => "Tab",
                    "enter" | "return" => "Return",
                    "delete" | "del" => "Delete",
                    "insert" => "Insert",
                    "home" => "Home",
                    "end" => "End",
                    "up" => "Up",
                    "down" => "Down",
                    "left" => "Left",
                    "right" => "Right",
                    "pageup" | "page_up" => "Page_Up",
                    "pagedown" | "page_down" => "Page_Down",
                    "." => "period",
                    "," => "comma",
                    "-" => "minus",
                    "=" => "equal",
                    "plus" => "plus",
                    "/" => "slash",
                    "[" => "bracketleft",
                    "]" => "bracketright",
                    ";" => "semicolon",
                    "'" => "apostrophe",
                    "\\" => "backslash",
                    "`" => "grave",
                    key if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() => key,
                    key if key
                        .strip_prefix('f')
                        .and_then(|s| s.parse::<u8>().ok())
                        .is_some_and(|n| (1..=24).contains(&n)) =>
                    {
                        result.push(key.to_uppercase());
                        continue;
                    }
                    _ => bail!("unsupported keyboard key"),
                }
            }
        };
        result.push(key.to_owned());
    }
    ensure!(main, "expected a main key");
    Ok(result.join("+"))
}
// XKB is already a GTK dependency. Use its canonical key names for the
// same shortcuts accepted on X11 without connecting to an X server.
#[link(name = "xkbcommon")]
unsafe extern "C" {
    fn xkb_keysym_from_name(name: *const std::ffi::c_char, flags: u32) -> u32;
    fn xkb_utf32_to_keysym(codepoint: u32) -> u32;
}
fn chord(keys: &str) -> Native<Vec<u32>> {
    let names = combo(keys).map_err(|e| NovaError::Input(e.to_string()))?;
    let mut symbols = Vec::new();
    for name in names.split('+') {
        let name = std::ffi::CString::new(name).expect("normalized key");
        // SAFETY: name remains a valid NUL-terminated string throughout the call.
        let sym = unsafe { xkb_keysym_from_name(name.as_ptr(), 0) };
        if sym == 0 || symbols.contains(&sym) {
            return Err(NovaError::Input("unknown or repeated key".into()));
        }
        symbols.push(sym);
    }
    Ok(symbols)
}
fn symbols(text: &str) -> Native<Vec<u32>> {
    text.chars()
        .map(|c| match c {
            '\n' | '\r' => Ok(0xff0d),
            '\t' => Ok(0xff09),
            c if c.is_control() => Err(NovaError::Input("unsupported control character".into())),
            // SAFETY: Rust char is a valid Unicode scalar, no pointers involved.
            c => Ok(unsafe { xkb_utf32_to_keysym(c as u32) }),
        })
        .collect()
}

impl X11 {
    fn coords(&self, x: f64, y: f64) -> Result<(i16, i16)> {
        let (w, h) = self.dimensions()?;
        ensure!(
            x >= 0.
                && x < f64::from(w)
                && x <= i16::MAX as f64
                && y >= 0.
                && y < f64::from(h)
                && y <= i16::MAX as f64,
            "pointer position outside X11 display"
        );
        Ok((x as i16, y as i16))
    }
    fn position(&self) -> Result<(i16, i16)> {
        let p = self.conn.query_pointer(self.root)?.reply()?;
        ensure!(p.same_screen, "pointer on another X11 screen");
        Ok((p.root_x, p.root_y))
    }
    fn motion(&self, (x, y): (i16, i16)) -> Result<()> {
        self.conn
            .xtest_fake_input(MOTION_NOTIFY_EVENT, 0, 0, self.root, x, y, 0)?
            .check()?;
        Ok(())
    }
    fn buttons(&self, x: f64, y: f64, target: InputTarget, button: u8, count: u32) -> Result<()> {
        ensure!(count <= 100, "too many scroll lines, use at most 100");
        if count == 0 {
            return Ok(());
        }
        let point = self.coords(x, y)?;
        let old = self.position()?;
        // Preserve the exact native client across hover effects and scroll
        // sequences, including popups belonging to the same process.
        let owner = match target {
            InputTarget::Global => None,
            InputTarget::Pid(pid) => Some(
                self.owner_at(point.0, point.1)
                    .filter(|(owner, _)| *owner == pid)
                    .ok_or_else(|| anyhow::anyhow!("another window may receive this X11 event"))?,
            ),
        };
        self.motion(point)?;
        let result = (|| {
            for _ in 0..count {
                ensure!(self.position()? == point, "pointer moved during X11 input");
                ensure!(
                    owner.is_none() || self.owner_at(point.0, point.1) == owner,
                    "X11 window changed during input"
                );
                // Queue the release before waiting for either acknowledgement.
                let press = self.conn.xtest_fake_input(
                    BUTTON_PRESS_EVENT,
                    button,
                    0,
                    self.root,
                    0,
                    0,
                    0,
                )?;
                let release = self.conn.xtest_fake_input(
                    BUTTON_RELEASE_EVENT,
                    button,
                    0,
                    self.root,
                    0,
                    0,
                    0,
                )?;
                press.check()?;
                release.check()?;
            }
            Ok(())
        })();
        // Live watches for user takeover. Only restore our own move and
        // never pull the cursor back after the user has moved it.
        if matches!(target, InputTarget::Pid(_)) && point != old {
            // GTK consults the live pointer while consuming the button event.
            // XSync only waits for the server, not the application's event loop.
            std::thread::sleep(std::time::Duration::from_millis(20));
            if self.position()? == point {
                self.motion(old)?;
            }
        }
        result
    }
    fn keyboard(&self, target: InputTarget, args: &[&str], data: &[u8]) -> Result<()> {
        if let InputTarget::Pid(pid) = target {
            ensure!(
                self.focused().is_some_and(|(owner, _)| owner == pid),
                "X11 keyboard focus belongs to another process"
            );
        }
        helper("xdotool", args, data, false)?;
        Ok(())
    }
}
impl InputInjector for Desktop {
    fn mouse_move(&self, x: f64, y: f64) -> Native<()> {
        if is_wayland() {
            return self
                .portal
                .input(InputTarget::Global, json!({"op":"move","x":x,"y":y}));
        }
        input(|s| s.motion(s.coords(x, y)?))
    }
    fn cursor_position(&self) -> Native<(f64, f64)> {
        if is_wayland() {
            return Err(NovaError::Input(
                "Wayland does not expose the global cursor position".into(),
            ));
        }
        input(|s| {
            let (x, y) = s.position()?;
            Ok((x.into(), y.into()))
        })
    }
    fn left_click_at(&self, x: f64, y: f64, t: InputTarget) -> Native<()> {
        if is_wayland() {
            return self
                .portal
                .input(t, json!({"op":"click","x":x,"y":y,"button":272,"count":1}));
        }
        input(|s| s.buttons(x, y, t, 1, 1))
    }
    fn right_click_at(&self, x: f64, y: f64, t: InputTarget) -> Native<()> {
        if is_wayland() {
            return self
                .portal
                .input(t, json!({"op":"click","x":x,"y":y,"button":273,"count":1}));
        }
        input(|s| s.buttons(x, y, t, 3, 1))
    }
    fn double_click_at(&self, x: f64, y: f64, t: InputTarget) -> Native<()> {
        if is_wayland() {
            return self
                .portal
                .input(t, json!({"op":"click","x":x,"y":y,"button":272,"count":2}));
        }
        input(|s| s.buttons(x, y, t, 1, 2))
    }
    fn scroll_at(&self, x: f64, y: f64, lines: i32, t: InputTarget) -> Native<()> {
        if is_wayland() {
            return self
                .portal
                .input(t, json!({"op":"scroll","x":x,"y":y,"lines":lines}));
        }
        input(|s| s.buttons(x, y, t, if lines > 0 { 4 } else { 5 }, lines.unsigned_abs()))
    }
    fn key_combo(&self, keys: &str, t: InputTarget) -> Native<()> {
        if is_wayland() {
            return self
                .portal
                .input(t, json!({"op":"keys","keysyms":chord(keys)?}));
        }
        input(|s| s.keyboard(t, &["key", "--clearmodifiers", &combo(keys)?], &[]))
    }
    fn type_text(&self, text: &str, t: InputTarget) -> Native<()> {
        if text.is_empty() {
            return Ok(());
        }
        if is_wayland() {
            return self
                .portal
                .input(t, json!({"op":"type","keysyms":symbols(text)?}));
        }
        input(|s| {
            ensure!(!text.contains('\0'), "NUL cannot be typed on X11");
            s.keyboard(
                t,
                &["type", "--clearmodifiers", "--delay", "1", "--file", "-"],
                text.as_bytes(),
            )
        })
    }
}
impl Clipboard for Desktop {
    fn read(&self) -> Native<String> {
        let data = if is_wayland() {
            helper("wl-paste", &["--no-newline", "--type", "text"], &[], true)
        } else {
            helper("xclip", &["-selection", "clipboard", "-out"], &[], true)
        };
        String::from_utf8(data.map_err(|e| NovaError::Clipboard(e.to_string()))?)
            .map_err(|_| NovaError::Clipboard("clipboard is not UTF-8 text".into()))
    }
    fn write(&self, text: &str) -> Native<()> {
        let data = if is_wayland() {
            helper(
                "wl-copy",
                &["--type", "text/plain;charset=utf-8"],
                text.as_bytes(),
                false,
            )
        } else {
            helper(
                "xclip",
                &["-selection", "clipboard", "-in"],
                text.as_bytes(),
                false,
            )
        };
        data.map(|_| ())
            .map_err(|e| NovaError::Clipboard(e.to_string()))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portal_keysyms() {
        assert_eq!(chord("Ctrl+Shift+T").unwrap(), [0xffe3, 0xffe1, 0x74]);
        assert_eq!(symbols("A中\n").unwrap(), [65, 0x01004e2d, 0xff0d]);
        assert!(symbols("\0").is_err());
        assert!(chord("Ctrl+ctrl+a").is_err());
    }
    #[test]
    fn combo_allows_only_a_chord() {
        assert_eq!(combo("Ctrl+Shift+T").unwrap(), "Control_L+Shift_L+t");
        assert_eq!(combo("alt+f4").unwrap(), "Alt_L+F4");
        for invalid in ["--window", "shift", "a+b", "ctrl+", "x key Return"] {
            assert!(combo(invalid).is_err())
        }
    }
}

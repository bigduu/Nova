use super::{helper, is_wayland, Desktop, X11};
use crate::{
    error::{NovaError, Result as Native},
    platform::{Clipboard, InputInjector},
    tools::input::InputTarget,
};
use anyhow::{bail, ensure, Result};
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
                    _ => bail!("unsupported X11 key"),
                }
            }
        };
        result.push(key.to_owned());
    }
    ensure!(main, "expected a main key");
    Ok(result.join("+"))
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
        input(|s| s.motion(s.coords(x, y)?))
    }
    fn cursor_position(&self) -> Native<(f64, f64)> {
        input(|s| {
            let (x, y) = s.position()?;
            Ok((x.into(), y.into()))
        })
    }
    fn left_click_at(&self, x: f64, y: f64, t: InputTarget) -> Native<()> {
        input(|s| s.buttons(x, y, t, 1, 1))
    }
    fn right_click_at(&self, x: f64, y: f64, t: InputTarget) -> Native<()> {
        input(|s| s.buttons(x, y, t, 3, 1))
    }
    fn double_click_at(&self, x: f64, y: f64, t: InputTarget) -> Native<()> {
        input(|s| s.buttons(x, y, t, 1, 2))
    }
    fn scroll_at(&self, x: f64, y: f64, lines: i32, t: InputTarget) -> Native<()> {
        input(|s| s.buttons(x, y, t, if lines > 0 { 4 } else { 5 }, lines.unsigned_abs()))
    }
    fn key_combo(&self, keys: &str, t: InputTarget) -> Native<()> {
        input(|s| s.keyboard(t, &["key", "--clearmodifiers", &combo(keys)?], &[]))
    }
    fn type_text(&self, text: &str, t: InputTarget) -> Native<()> {
        if text.is_empty() {
            return Ok(());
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
    fn combo_allows_only_a_chord() {
        assert_eq!(combo("Ctrl+Shift+T").unwrap(), "Control_L+Shift_L+t");
        assert_eq!(combo("alt+f4").unwrap(), "Alt_L+F4");
        for invalid in ["--window", "shift", "a+b", "ctrl+", "x key Return"] {
            assert!(combo(invalid).is_err())
        }
    }
}

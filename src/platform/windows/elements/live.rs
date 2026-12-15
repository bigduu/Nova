//! Live uses UIA patterns scoped to a verified HWND. The generic Windows
//! input backend uses global SendInput even when passed a PID.
use super::automation::{
    configure_deadline, invoke_pattern, pattern_for, value_pattern, with_automation,
};
use std::time::{Duration, Instant};
use windows::{
    core::BSTR,
    Win32::{
        Foundation::{HWND, POINT},
        UI::{
            Accessibility::*,
            WindowsAndMessaging::{GetGUIThreadInfo, GetWindowThreadProcessId, GUITHREADINFO},
        },
    },
};

pub enum Input<'a> {
    Click(i32, i32, Option<&'a str>),
    Scroll(i32, i32, i32),
    Type(&'a str),
}

pub fn perform(
    id: u64,
    pid: i32,
    input: Input<'_>,
    still_selected: impl Fn() -> bool,
) -> Result<(), String> {
    let hwnd = HWND(id as usize as *mut _);
    let deadline = Instant::now() + Duration::from_secs(3);
    let check = || {
        if Instant::now() < deadline && still_selected() {
            Ok(())
        } else {
            Err("window changed or input expired".to_owned())
        }
    };
    let failed = |_: windows::core::Error| "cannot verify UI Automation control".to_owned();
    with_automation(|uia| {
        configure_deadline(uia, deadline);
        // SAFETY: with_automation joins COM on this thread. All UIA handles
        // remain local, and Win32 receives initialized buffers of the declared size.
        unsafe {
            let mut owner = 0;
            let thread = GetWindowThreadProcessId(hwnd, Some(&mut owner));
            if thread == 0 || owner as i32 != pid {
                return Err("window owner changed".into());
            }
            let root = uia.ElementFromHandle(hwnd).map_err(failed)?;
            let walker = uia.RawViewWalker().map_err(failed)?;
            let focused = || {
                // Windowless edits (WPF, Chromium) share an HWND with
                // their host. UIA can identify the actual focused child.
                let focus = uia.GetFocusedElement().map_err(failed)?;
                if focus.CurrentProcessId().map_err(failed)? == pid {
                    if !focus.CurrentHasKeyboardFocus().map_err(failed)?.as_bool() {
                        return Err("UIA focus changed".to_owned());
                    }
                    return Ok((focus, true));
                }
                // Approval can leave the terminal in front. Only a native
                // edit with its own retained focus HWND can work then.
                let mut info = GUITHREADINFO {
                    cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                    ..Default::default()
                };
                GetGUIThreadInfo(thread, &mut info).map_err(failed)?;
                if info.hwndFocus.0.is_null() {
                    return Err("no focused control in target thread".to_owned());
                }
                Ok((
                    uia.ElementFromHandle(info.hwndFocus).map_err(failed)?,
                    false,
                ))
            };
            let (mut element, had_uia_focus) = match input {
                Input::Click(x, y, _) | Input::Scroll(x, y, _) => {
                    (uia.ElementFromPoint(POINT { x, y }).map_err(failed)?, false)
                }
                Input::Type(_) => focused()?,
            };
            // Resolve the nearest supported ancestor but do not act until
            // the entire path to this exact window has been verified.
            let mut chain = Vec::new();
            for _ in 0..64 {
                if Instant::now() >= deadline {
                    return Err("UIA verification expired".into());
                }
                let at_root = uia
                    .CompareElements(&element, &root)
                    .map_err(failed)?
                    .as_bool();
                chain.push(element.clone());
                if at_root {
                    break;
                }
                element = walker.GetParentElement(&element).map_err(failed)?;
            }
            if !uia
                .CompareElements(chain.last().unwrap(), &root)
                .map_err(failed)?
                .as_bool()
            {
                return Err("control outside selected window".into());
            }
            for el in chain {
                if el.CurrentProcessId().map_err(failed)? != pid
                    || !el.CurrentIsEnabled().map_err(failed)?.as_bool()
                    || el.CurrentIsOffscreen().map_err(failed)?.as_bool()
                {
                    return Err("unavailable or foreign control".into());
                }
                match input {
                    Input::Click(_, _, label) => {
                        let Some(pattern) = pattern_for(&el) else {
                            continue;
                        };
                        if let Some(name) = label {
                            if el.CurrentControlType().map_err(failed)? != UIA_ButtonControlTypeId
                                || el.CurrentName().map_err(failed)? != name
                            {
                                return Err("button identity changed".into());
                            }
                        }
                        check()?;
                        return invoke_pattern(&el, pattern);
                    }
                    Input::Scroll(_, _, lines) => {
                        let Ok(scroll) = el
                            .GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId)
                        else {
                            continue;
                        };
                        if !scroll
                            .CurrentVerticallyScrollable()
                            .map_err(failed)?
                            .as_bool()
                        {
                            continue;
                        }
                        let amount = if lines > 0 {
                            ScrollAmount_SmallDecrement
                        } else {
                            ScrollAmount_SmallIncrement
                        };
                        for _ in 0..lines.unsigned_abs() {
                            check()?;
                            scroll
                                .Scroll(ScrollAmount_NoAmount, amount)
                                .map_err(failed)?;
                        }
                        return Ok(());
                    }
                    Input::Type(text) => {
                        if el.CurrentControlType().map_err(failed)? != UIA_EditControlTypeId
                            || el.CurrentIsPassword().map_err(failed)?.as_bool()
                        {
                            return Err("expected a focused non-password edit control".into());
                        }
                        let field = value_pattern(&el).map_err(failed)?;
                        if field.CurrentIsReadOnly().map_err(failed)?.as_bool()
                            || !field.CurrentValue().map_err(failed)?.is_empty()
                        {
                            return Err("expected an empty focused writable field".into());
                        }
                        check()?;
                        let (current, has_uia_focus) = focused()?;
                        if had_uia_focus != has_uia_focus
                            || !uia
                                .CompareElements(&el, &current)
                                .map_err(failed)?
                                .as_bool()
                        {
                            return Err("focused edit changed".into());
                        }
                        return field.SetValue(&BSTR::from(text)).map_err(failed);
                    }
                }
            }
            Err("no supported UI Automation action at this point".into())
        }
    })
}

//! Win32 Nova Live window. The owner thread dispatches all UI events.
//! EDIT controls use the system IME. No keyboard hooks or synthetic input.
mod voice;
use super::{controls::*, Ui};
use anyhow::{ensure, Result};
use std::cell::Cell;
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{EM_SCROLLCARET, EM_SETCUEBANNER, EM_SETLIMITTEXT, EM_SETSEL},
            HiDpi::GetDpiForSystem,
            Input::KeyboardAndMouse::{
                GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_D,
                VK_ESCAPE, VK_MENU, VK_OEM_COMMA, VK_RETURN, VK_SHIFT,
            },
            WindowsAndMessaging::*,
        },
    },
};

const BASE: COLORREF = COLORREF(0x00242320);
use super::layout::{layout, ARTBOARD, BAR, GAP, ORB, WIDTH};
const GOAL: usize = 11;
const DICTATE: usize = 12;

fn voice_unavailable() -> String {
    tr(
        "No speech recognized. Check your microphone and speech pack, or try Win+H.",
        "未识别到语音。请检查麦克风和语音包，或试试 Win+H。",
    )
    .into()
}

// Win32 can call our window procedure synchronously from a setter. Queue only
// value types there; no pointer to Rust state ever escapes to native code.
thread_local! {
    static ACTION: Cell<usize> = const { Cell::new(0) };
    static EDITED: Cell<bool> = const { Cell::new(false) };
    static SPINNER: Cell<Option<u8>> = const { Cell::new(None) };
    static FOLDED: Cell<bool> = const { Cell::new(true) };
    static DRAG: Cell<Option<(POINT,RECT)>> = const { Cell::new(None) };
    static LOGO: Cell<bool> = const { Cell::new(false) };
    static MOVED: Cell<bool> = const { Cell::new(false) };
}

unsafe fn draw_orb(hwnd: HWND) {
    let mut paint = PAINTSTRUCT::default();
    let dc = BeginPaint(hwnd, &mut paint);
    let mut area = RECT::default();
    if GetClientRect(hwnd, &mut area).is_ok() {
        let brush = CreateSolidBrush(BASE);
        FillRect(dc, &area, brush);
        let _ = DeleteObject(brush);
        let star = CreateSolidBrush(COLORREF(0x00d4ff96));
        let circle = CreateSolidBrush(COLORREF(0x0030330a));
        let old = SelectObject(dc, circle);
        let pen = SelectObject(dc, GetStockObject(NULL_PEN));
        let folded = FOLDED.get();
        let [x, y, w, _] = layout(0, false).logo;
        let scale = |n| n * area.right / WIDTH;
        let size = if folded { area.right } else { scale(w) };
        let left = if folded { 0 } else { scale(x) };
        let top = if folded {
            0
        } else {
            area.bottom - scale(BAR - y)
        };
        let _ = Ellipse(dc, left, top, left + size, top + size);
        SelectObject(dc, star);
        let points = [
            (28, 11),
            (32, 24),
            (45, 28),
            (32, 32),
            (28, 45),
            (24, 32),
            (11, 28),
            (24, 24),
        ]
        .map(|(x, y)| POINT {
            x: left + x * size / ARTBOARD,
            y: top + y * size / ARTBOARD,
        });
        let _ = Polygon(dc, &points);
        let _ = Ellipse(
            dc,
            left + size * 36 / ARTBOARD,
            top + size * 15 / ARTBOARD,
            left + size * 41 / ARTBOARD,
            top + size * 20 / ARTBOARD,
        );
        if let Some(frame) = SPINNER.get().filter(|_| !folded) {
            let k = f64::from(size) / f64::from(ARTBOARD);
            for (x, y, r) in super::activity::trail(frame) {
                let x = left + (x * k).round() as i32;
                let y = top + (y * k).round() as i32;
                let r = ((r * k).round() as i32).max(1);
                let _ = Ellipse(dc, x - r, y - r, x + r, y + r);
            }
        }
        SelectObject(dc, pen);
        SelectObject(dc, old);
        let _ = DeleteObject(star);
        let _ = DeleteObject(circle);
    }
    let _ = EndPaint(hwnd, &paint);
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND if wp.0 & 0xffff == GOAL && (wp.0 >> 16) as u32 == EN_CHANGE => EDITED.set(true),
        WM_MOUSEACTIVATE if FOLDED.get() => return LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
            let dc = HDC(wp.0 as *mut _);
            SetTextColor(dc, COLORREF(0xffffff));
            SetBkColor(dc, BASE);
            SetDCBrushColor(dc, BASE);
            return LRESULT(GetStockObject(DC_BRUSH).0 as isize);
        }
        WM_PAINT => draw_orb(hwnd),
        WM_LBUTTONDOWN => {
            let mut p = POINT::default();
            let mut bounds = RECT::default();
            if GetCursorPos(&mut p).is_ok() && GetWindowRect(hwnd, &mut bounds).is_ok() {
                let handle = (bounds.right - bounds.left) * BAR / WIDTH;
                LOGO.set(
                    FOLDED.get() || (p.x - bounds.left < handle && bounds.bottom - p.y < handle),
                );
                DRAG.set(Some((p, bounds)));
                MOVED.set(false);
                SetCapture(hwnd);
            }
        }
        WM_MOUSEMOVE if DRAG.get().is_some() => {
            let mut p = POINT::default();
            if let Some((start, rect)) = DRAG.get() {
                if GetCursorPos(&mut p).is_ok() {
                    let (dx, dy) = (p.x - start.x, p.y - start.y);
                    if MOVED.get() || dx.abs() >= 4 || dy.abs() >= 4 {
                        MOVED.set(true);
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            rect.left + dx,
                            rect.top + dy,
                            0,
                            0,
                            SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                }
            }
        }
        WM_LBUTTONUP if DRAG.take().is_some() => {
            let _ = ReleaseCapture();
            if LOGO.get() && !MOVED.get() {
                ACTION.set(FOLD);
            }
        }
        WM_CAPTURECHANGED => DRAG.set(None),
        WM_CLOSE => ACTION.set(QUIT),
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    LRESULT(0)
}

struct Panel {
    hwnd: HWND,
    dpi: i32,
    font: HFONT,
}

impl Panel {
    // SAFETY: all methods are called only on the creating UI thread. Native
    // controls and font live until the parent window is destroyed in Drop.
    unsafe fn new() -> Result<Self> {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: GetSysColorBrush(COLOR_BTNFACE),
            lpszClassName: w!("NovaLiveOverlay"),
            ..Default::default()
        };
        ensure!(
            RegisterClassW(&class) != 0,
            "Cannot register Nova Live window"
        );
        let work = work_area(HWND::default())?;
        let dpi = GetDpiForSystem() as i32;
        let size = ORB * dpi / 96;
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            class.lpszClassName,
            w!("Nova Live"),
            WS_POPUP | WS_CLIPCHILDREN,
            work.right - size - 36,
            work.bottom - size - 56,
            size,
            size,
            None,
            None,
            instance,
            None,
        )?;
        let font = CreateFontW(
            -17 * dpi / 96,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            w!("Segoe UI"),
        );
        Ok(Self { hwnd, dpi, font })
    }

    unsafe fn child(
        &mut self,
        id: usize,
        class: PCWSTR,
        text: &str,
        style: WINDOW_STYLE,
        bounds: [i32; 4],
    ) -> Result<HWND> {
        let [x, y, w, h] = bounds.map(|n| n * self.dpi / 96);
        let child = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            &HSTRING::from(text),
            WS_CHILD | style,
            x,
            y,
            w,
            h,
            self.hwnd,
            HMENU(id as *mut _),
            None,
            None,
        )?;
        SendMessageW(child, WM_SETFONT, WPARAM(self.font.0 as usize), LPARAM(0));

        Ok(child)
    }

    unsafe fn resize(&self, fold: bool, caption: i32) -> Result<()> {
        FOLDED.set(fold);
        let mut r = RECT::default();
        GetWindowRect(self.hwnd, &mut r)?;
        let work = work_area(self.hwnd)?;
        let scale = |n| n * self.dpi / 96;
        let h = if fold {
            scale(ORB)
        } else {
            scale(BAR + caption)
        };
        let w = if fold { h } else { scale(WIDTH) };
        let x = (r.right - w).min(work.right - w).max(work.left);
        let y = (r.bottom - h).min(work.bottom - h).max(work.top);
        SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, w, h, SWP_NOACTIVATE)?;
        let region = if fold {
            CreateEllipticRgn(0, 0, w + 1, h + 1)
        } else {
            let bar = scale(BAR);
            let pill = CreateRoundRectRgn(0, h - bar, w + 1, h + 1, bar, bar);
            if caption > 0 {
                let bubble =
                    CreateRoundRectRgn(0, 0, w + 1, scale(caption - GAP), scale(30), scale(30));
                CombineRgn(pill, pill, bubble, RGN_OR);
                let _ = DeleteObject(bubble);
            }
            pill
        };
        // Windows takes ownership only if the call succeeds.
        if SetWindowRgn(self.hwnd, region, true) == 0 {
            let _ = DeleteObject(region);
            anyhow::bail!("Cannot shape Nova Live panel")
        }
        let _ = InvalidateRect(self.hwnd, None, true);
        Ok(())
    }

    unsafe fn place(&self, child: HWND, show: bool, bounds: [i32; 4]) -> Result<()> {
        let [x, y, w, h] = bounds.map(|n| n * self.dpi / 96);
        SetWindowPos(
            child,
            None,
            x,
            y,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE | if show { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW },
        )?;
        Ok(())
    }
}
impl Drop for Panel {
    fn drop(&mut self) {
        // SAFETY: uniquely owned parent window and font, on the UI thread.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            let _ = DeleteObject(self.font);
        }
    }
}

unsafe fn work_area(window: HWND) -> Result<RECT> {
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    ensure!(
        GetMonitorInfoW(
            MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
            &mut info
        )
        .as_bool(),
        "Missing monitor"
    );
    Ok(info.rcWork)
}

unsafe fn text(control: HWND) -> String {
    let mut buf = vec![0; GetWindowTextLengthW(control) as usize + 1];
    let n = GetWindowTextW(control, &mut buf);
    String::from_utf16_lossy(&buf[..n as usize])
}

pub(super) fn run(ui: Ui) -> Result<()> {
    // SAFETY: native window dispatch and reads stay on this thread. All strings
    // passed to synchronous calls live until the calls return.
    unsafe {
        let mut panel = Panel::new()?;
        let hwnd = panel.hwnd;
        SetLayeredWindowAttributes(hwnd, COLORREF(0), 225, LWA_ALPHA)?;
        let input = panel.child(
            GOAL,
            w!("EDIT"),
            "",
            WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            layout(0, false).input,
        )?;
        let hint = HSTRING::from(tr(
            "Ask Nova · Ctrl+D to speak and send",
            "问我，或按 Ctrl+D 说话并发送",
        ));
        SendMessageW(
            input,
            EM_SETCUEBANNER,
            WPARAM(1),
            LPARAM(hint.as_ptr() as isize),
        );
        SendMessageW(input, EM_SETLIMITTEXT, WPARAM(4096), LPARAM(0));
        let message = panel.child(
            0,
            w!("EDIT"),
            "",
            WS_VSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32),
            layout(1, false).reply,
        )?;
        let mut controls = Controls::new(ui);
        panel.resize(true, 0)?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        ensure!(
            SetTimer(hwnd, 1, 32, None) != 0,
            "Cannot start Nova Live timer"
        );
        let mut msg = MSG::default();
        let mut previous = None;
        let mut animations = 1i32;
        let _ = SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(std::ptr::addr_of_mut!(animations).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
        let mut voice: Option<voice::Session> = None;
        loop {
            let outcome = GetMessageW(&mut msg, None, 0, 0).0;
            ensure!(outcome >= 0, "Nova Live message loop failed");
            if outcome == 0 {
                break;
            }
            if GetForegroundWindow() != hwnd {
                controls.capture_target(false);
            }
            // IME-consumed keystrokes use VK_PROCESSKEY. Require an actual
            // Return keydown and never treat autorepeat as a fresh approval.
            if msg.message == WM_KEYDOWN && msg.wParam.0 == VK_ESCAPE.0 as usize {
                if msg.lParam.0 & (1 << 30) == 0 {
                    ACTION.set(STOP);
                }
            } else if msg.message == WM_KEYDOWN
                && (msg.wParam.0 == VK_D.0 as usize || msg.wParam.0 == VK_OEM_COMMA.0 as usize)
                && msg.hwnd == input
                && GetKeyState(VK_CONTROL.0 as i32) < 0
                && GetKeyState(VK_MENU.0 as i32) >= 0
                && GetKeyState(VK_SHIFT.0 as i32) >= 0
            {
                if msg.lParam.0 & (1 << 30) == 0 {
                    if msg.wParam.0 == VK_OEM_COMMA.0 as usize {
                        controls.settings();
                        if voice.is_some() {
                            ACTION.set(STOP);
                        }
                    } else {
                        ACTION.set(DICTATE);
                    }
                }
            } else if msg.message == WM_KEYDOWN
                && msg.wParam.0 == VK_RETURN.0 as usize
                && msg.hwnd == input
            {
                if msg.lParam.0 & (1 << 30) == 0 {
                    ACTION.set(if GetKeyState(VK_CONTROL.0 as i32) < 0 {
                        APPROVE
                    } else {
                        START
                    });
                }
            } else {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if msg.message == WM_TIMER {
                super::cursor::tick();
            }
            let mut action = ACTION.take();
            if action == QUIT {
                break;
            }
            let changed = EDITED.take();
            let edited = changed && controls.view.running();
            let mut folded = FOLDED.get();
            // Prefer any edit or takeover to an utterance already queued.
            let focused = !folded && GetForegroundWindow() == hwnd && GetFocus() == input;
            let mut voice_changed = false;
            if voice.is_some() && (!focused || changed || action != 0) {
                voice = None;
                controls.view.message.clear();
                voice_changed = true;
                // Never submit the old field value when stopping dictation.
                if action != FOLD {
                    action = 0;
                }
            } else if let Some(result) = voice.as_ref().and_then(voice::Session::poll) {
                voice = None;
                voice_changed = true;
                match result {
                    Ok(phrase) => {
                        SetWindowTextW(input, &HSTRING::from(&phrase))?;
                        EDITED.set(false); // synchronous EN_CHANGE from SetWindowTextW
                        controls.action(START, phrase);
                    }
                    Err(_) => controls.view.message = voice_unavailable(),
                }
            } else if action == DICTATE && focused && !controls.view.running() {
                voice = voice::Session::start().ok();
                controls.view.message = if voice.is_some() {
                    tr(
                        "Listening… Pause to send · Esc to cancel",
                        "正在听… 说完自动发送，Esc 取消",
                    )
                    .into()
                } else {
                    voice_unavailable()
                };
            }
            if edited {
                controls.stop();
            }
            if matches!(action, FOLD | STOP) {
                if controls.view.running() {
                    controls.stop();
                } else if folded {
                    controls.capture_target(true);
                    folded = false;
                } else {
                    controls.view.message.clear();
                    folded = true;
                }
            } else if action != 0 && !edited && !folded {
                controls.action(action, text(input));
            }
            if controls.update() || edited || voice_changed || action != 0 {
                let v = &controls.view;
                let mut answer = v.message.replace("\r\n", "\n").replace('\n', "\r\n");
                if v.approval.is_some() {
                    answer.push_str(tr(
                        "\r\nCtrl+Enter to approve once · Esc to stop",
                        "\r\nCtrl+Enter 确认这一步 · Esc 停止",
                    ));
                }
                let lines = caption_lines(v) as i32 + i32::from(v.approval.is_some());
                let layout = layout(lines as usize, false);
                let caption = layout.caption;
                let opening = FOLDED.get() && !folded;
                if previous != Some((folded, caption)) {
                    panel.resize(folded, caption)?;
                    panel.place(input, !folded, layout.input)?;
                    panel.place(message, !folded && lines != 0, layout.reply)?;
                    previous = Some((folded, caption));
                }
                if opening {
                    let _ = SetForegroundWindow(hwnd);
                    let _ = SetFocus(input);
                }
                SetWindowTextW(message, &HSTRING::from(answer))?;
                let end = GetWindowTextLengthW(message);
                SendMessageW(
                    message,
                    EM_SETSEL,
                    WPARAM(end as usize),
                    LPARAM(end as isize),
                );
                SendMessageW(message, EM_SCROLLCARET, WPARAM(0), LPARAM(0));
            }
            let frame = controls.spinner(animations == 0).filter(|_| !folded);
            if SPINNER.replace(frame) != frame {
                let mut dirty = RECT::default();
                if GetClientRect(hwnd, &mut dirty).is_ok() {
                    dirty.right = BAR * panel.dpi / 96;
                    dirty.top = dirty.bottom - dirty.right;
                    let _ = InvalidateRect(hwnd, Some(&dirty), false);
                }
            }
        }
        controls.stop();
        Ok(())
    }
}

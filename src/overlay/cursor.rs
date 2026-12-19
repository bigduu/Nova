//! A visual marker for a verified physical-pixel target. Only the UI thread
//! owns a window. Worker updates coalesce instead of queuing stale positions.
use ::windows::{
    core::w,
    Win32::{
        Foundation::{COLORREF, HWND, POINT, SIZE},
        Graphics::Gdi::{
            CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetMonitorInfoW,
            MonitorFromPoint, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, MONITORINFO,
            MONITOR_DEFAULTTONULL,
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, SetWindowDisplayAffinity, ShowWindow,
                UpdateLayeredWindow, SW_SHOWNOACTIVATE, ULW_ALPHA, WDA_EXCLUDEFROMCAPTURE,
                WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
};
use std::{
    cell::RefCell,
    sync::Mutex,
    time::{Duration, Instant},
};

const PULSE: Duration = Duration::from_millis(380);
#[derive(Clone, Copy, PartialEq)]
struct Marker {
    point: POINT,
    clicked: Option<Instant>,
}

static TARGET: Mutex<Option<Marker>> = Mutex::new(None);
thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
}

pub(super) fn show((x, y): (f64, f64), clicked: bool) {
    let point = POINT {
        x: x.round() as i32,
        y: y.round() as i32,
    };
    *TARGET.lock().unwrap() = (x.is_finite() && y.is_finite()).then(|| Marker {
        point,
        clicked: clicked.then(Instant::now),
    });
}

pub(super) fn clear() {
    *TARGET.lock().unwrap() = None;
}

/// The caller pumps Win32 messages on this thread. Static pending markers
/// consume no GDI resources per tick.
pub(super) fn tick() {
    let target = *TARGET.lock().unwrap();
    let target = target.filter(|m| m.clicked.is_none_or(|time| time.elapsed() < PULSE));
    PANEL.with_borrow_mut(|slot| {
        let Some(marker) = target else {
            *slot = None;
            return;
        };
        if marker.clicked.is_none() && slot.as_ref().is_some_and(|p| p.last == marker) {
            return;
        }
        if slot.is_none() {
            *slot = Panel::new(marker);
        }
        if let Some(panel) = slot {
            if !panel.draw(marker) {
                *slot = None;
            }
        }
    });
}

struct Panel {
    hwnd: HWND,
    last: Marker,
}

impl Drop for Panel {
    fn drop(&mut self) {
        // SAFETY: this thread created and exclusively owns the popup.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

// Keep the entire HWND away from the target, including at display edges.
// UI Automation may use rectangle hit testing even for layered windows.
fn offset(value: i32, edge: i32, side: i32) -> (i32, bool) {
    let flip = edge.saturating_sub(value) < side + 4;
    if flip {
        (value.saturating_sub(side + 4), true)
    } else {
        (value.saturating_add(4), false)
    }
}

impl Panel {
    fn new(last: Marker) -> Option<Self> {
        // SAFETY: the stock STATIC class has no application callback. The window
        // starts hidden. A transparent layered popup passes through all input.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_LAYERED,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
            .ok()?
        };
        // SAFETY: this is our top-level window. Capture exclusion is best effort.
        unsafe {
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
        }
        Some(Self { hwnd, last })
    }

    fn draw(&mut self, marker: Marker) -> bool {
        let point = marker.point;
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut dx, mut dy) = (96, 96);
        // SAFETY: PMv2 coordinates, initialized monitor info and writable DPI values.
        unsafe {
            let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONULL);
            if monitor.is_invalid() || !GetMonitorInfoW(monitor, &mut info).as_bool() {
                return false;
            }
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        }
        let scale = dx.clamp(96, 384) as f32 / 96.;
        let side = (40. * scale).ceil() as i32;
        let (x, flip_x) = offset(point.x, info.rcMonitor.right, side);
        let (y, flip_y) = offset(point.y, info.rcMonitor.bottom, side);
        let t = marker.clicked.map_or(0., |start| {
            (start.elapsed().as_secs_f32() / PULSE.as_secs_f32()).min(1.)
        });
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
            SourceConstantAlpha: ((1. - t * t) * 255.) as u8,
            BlendFlags: 0,
        };
        let bitmap = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: side,
                biHeight: -side,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        // SAFETY: the top-down 32-bit DIB has exactly side*side BGRA pixels
        // and no row padding. Restore the DC selection before deleting handles.
        let ok = unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return false;
            }
            let Ok(image) = CreateDIBSection(dc, &bitmap, DIB_RGB_COLORS, &mut bits, None, 0)
            else {
                let _ = DeleteDC(dc);
                return false;
            };
            let old = SelectObject(dc, image);
            let mut ok = false;
            if !old.is_invalid() {
                if !bits.is_null() {
                    let pixels =
                        std::slice::from_raw_parts_mut(bits.cast::<u32>(), (side * side) as usize);
                    let zoom = scale * (1. + 0.2 * (t * std::f32::consts::PI).sin());
                    for j in 0..side {
                        for i in 0..side {
                            let col = if flip_x { side - 1 - i } else { i };
                            let row = if flip_y { side - 1 - j } else { j };
                            pixels[(row * side + col) as usize] = arrow(i, j, zoom);
                        }
                    }
                    ok = UpdateLayeredWindow(
                        self.hwnd,
                        None,
                        Some(&POINT { x, y }),
                        Some(&SIZE { cx: side, cy: side }),
                        dc,
                        Some(&POINT::default()),
                        COLORREF(0),
                        Some(&blend),
                        ULW_ALPHA,
                    )
                    .is_ok();
                }
                SelectObject(dc, old);
            }
            let _ = DeleteObject(image);
            let _ = DeleteDC(dc);
            ok
        };
        if ok {
            // SAFETY: showing this non-activating window never moves the mouse.
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.last = marker;
        }
        ok
    }
}

// Concave arrow head with a white keyline and antialiased premultiplied edges.
fn arrow(x: i32, y: i32, scale: f32) -> u32 {
    let hi = (x.max(y) as f32 + 0.5) / scale - 4.;
    let lo = (x.min(y) as f32 + 0.5) / scale - 4.;
    let edge = (lo - 0.4 * hi).min(15. - lo - 0.3 * hi) * scale;
    let alpha = (edge + 1.6 * scale + 0.5).clamp(0., 1.);
    let fill = (edge + 0.5).clamp(0., 1.);
    let channel = |c: f32| ((255. - fill * (255. - c)) * alpha).round() as u32;
    channel(255.) << 24 | channel(19.) << 16 | channel(153.) << 8 | channel(119.)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rectangle_avoids_target_even_on_negative_monitors() {
        for edge in [-500, 0, 1920] {
            for point in [edge - 1, edge - 40, edge - 44, edge - 100] {
                let (left, mirrored) = offset(point, edge, 40);
                assert!(left + 40 <= edge);
                assert!(if mirrored {
                    left + 40 < point
                } else {
                    left > point
                });
            }
        }
    }
}

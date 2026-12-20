use super::{Desktop, X11};
use crate::{
    capture::screenshot::RawCapture,
    display::{
        scaling::{
            compute_target_dims_capped, MAX_DIMENSION, REGION_MAX_DIMENSION, WINDOW_MAX_DIMENSION,
        },
        view::ViewFrame,
    },
    platform::{ScreenCapture, WindowHandle},
};
use anyhow::{ensure, Context, Result};
use image::{imageops, Rgb, RgbImage};
use x11rb::{
    connection::Connection,
    image::{BitsPerPixel, Image, ImageOrder, PixelLayout},
    protocol::xproto::{ConnectionExt, Window},
};

#[derive(Clone, Copy)]
struct Rect {
    x: i16,
    y: i16,
    w: u16,
    h: u16,
}

fn region((x, y, w, h): (f64, f64, f64, f64), width: u16, height: u16) -> Result<Rect> {
    ensure!(
        x >= 0.
            && y >= 0.
            && w > 0.
            && h > 0.
            && x + w <= f64::from(width)
            && y + h <= f64::from(height),
        "X11 capture region is outside the screen"
    );
    ensure!(
        x.floor() <= i16::MAX as f64 && y.floor() <= i16::MAX as f64,
        "X11 capture origin is out of range"
    );
    Ok(Rect {
        x: x as i16,
        y: y as i16,
        w: ((x + w).ceil() - x.floor()) as u16,
        h: ((y + h).ceil() - y.floor()) as u16,
    })
}

impl X11 {
    pub(super) fn dimensions(&self) -> Result<(u16, u16)> {
        let geo = self.conn.get_geometry(self.root)?.reply()?;
        Ok((geo.width, geo.height))
    }

    fn grab(
        &self,
        drawable: Window,
        r: Rect,
        window_pid: Option<i32>,
        cap: u32,
    ) -> Result<RawCapture> {
        ensure!(
            u32::from(r.w) * u32::from(r.h) <= 64 * 1024 * 1024,
            "X11 capture too large, use a smaller region"
        );
        let (x, y) = if drawable == self.root {
            (r.x, r.y)
        } else {
            (0, 0)
        };
        let (data, visual) = Image::get(&self.conn, drawable, x, y, r.w, r.h)
            .context("X11 capture failed; keep the window visible and entirely on screen")?;
        let visual = self
            .conn
            .setup()
            .roots
            .iter()
            .flat_map(|s| &s.allowed_depths)
            .flat_map(|d| &d.visuals)
            .find(|v| v.visual_id == visual)
            .context("unknown X11 visual")?;
        let layout = PixelLayout::from_visual_type(*visual)?;
        let (w, h) = (u32::from(r.w), u32::from(r.h));
        let mut image = if data.bits_per_pixel() == BitsPerPixel::B32
            && data.byte_order() == ImageOrder::LsbFirst
            && (visual.red_mask, visual.green_mask, visual.blue_mask) == (0xff0000, 0xff00, 0xff)
        {
            // Common 24/32-bit little-endian XRGB visual.
            let mut image = RgbImage::new(w, h);
            for (dst, src) in image.pixels_mut().zip(data.data().as_chunks::<4>().0) {
                *dst = Rgb([src[2], src[1], src[0]]);
            }
            image
        } else {
            RgbImage::from_fn(w, h, |x, y| {
                let (r, g, b) = layout.decode(data.get_pixel(x as u16, y as u16));
                Rgb([(r >> 8) as u8, (g >> 8) as u8, (b >> 8) as u8])
            })
        };
        let dims = compute_target_dims_capped(w, h, cap);
        if (w, h) != (dims.width, dims.height) {
            image = imageops::resize(
                &image,
                dims.width,
                dims.height,
                imageops::FilterType::Triangle,
            );
        }
        Ok(RawCapture {
            image,
            window_pid,
            view: ViewFrame {
                origin: (r.x.into(), r.y.into()),
                region: (w.into(), h.into()),
                screenshot: (dims.width.into(), dims.height.into()),
            },
        })
    }
    fn capture_client(&self, win: &WindowHandle) -> Result<RawCapture> {
        let id = win.id.try_into()?;
        let (w, h) = self.dimensions()?;
        let bounds = (win.x, win.y, win.width, win.height);
        let rect = region(bounds, w, h)?;
        let capture = self.grab(
            id,
            rect,
            (win.pid > 0).then_some(win.pid),
            WINDOW_MAX_DIMENSION,
        )?;
        let now = self.describe(id)?;
        ensure!(
            now.pid == win.pid && (now.x, now.y, now.width, now.height) == bounds,
            "X11 window changed during capture"
        );
        Ok(capture)
    }
}

pub fn display_size() -> Option<(u16, u16)> {
    X11::connect().ok()?.dimensions().ok()
}

pub fn capture_live_window(pid: i32, id: u64) -> Result<RawCapture, String> {
    X11::connect()
        .and_then(|x| {
            let win = x.describe(id.try_into()?)?;
            ensure!(pid > 0 && win.pid == pid, "X11 window owner changed");
            x.capture_client(&win)
        })
        .map_err(|e| e.to_string())
}

impl ScreenCapture for Desktop {
    fn capture_display(&self) -> Result<RawCapture, String> {
        if super::is_wayland() {
            return self.portal.capture(None);
        }
        X11::connect()
            .and_then(|x| {
                let (w, h) = x.dimensions()?;
                x.grab(x.root, Rect { x: 0, y: 0, w, h }, None, MAX_DIMENSION)
            })
            .map_err(|e| e.to_string())
    }
    fn capture_region(&self, rect: (f64, f64, f64, f64)) -> Result<RawCapture, String> {
        if super::is_wayland() {
            return self.portal.capture(Some(rect));
        }
        X11::connect()
            .and_then(|x| {
                let (w, h) = x.dimensions()?;
                x.grab(x.root, region(rect, w, h)?, None, REGION_MAX_DIMENSION)
            })
            .map_err(|e| e.to_string())
    }
    fn capture_window(&self, query: &str) -> Result<RawCapture, String> {
        if super::is_wayland() {
            return Err("Wayland cannot capture a window by name. Omit window to share a monitor or use ax_read".into());
        }
        X11::connect()
            .and_then(|x| {
                let q = query.trim().to_lowercase();
                ensure!(!q.is_empty(), "missing window query");
                let win = x
                    .windows()?
                    .into_iter()
                    .filter(|w| {
                        w.title.to_lowercase().contains(&q)
                            || w.app_name.to_lowercase().contains(&q)
                    })
                    .max_by_key(|w| (w.width * w.height) as u64)
                    .context("no matching visible X11 window")?;
                x.capture_client(&win)
            })
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capture_pixel_bounds_are_checked_before_casting() {
        let r = region((1.2, 2.3, 3., 4.), 10, 10).unwrap();
        assert_eq!((r.x, r.y, r.w, r.h), (1, 2, 4, 5));
        for bad in [
            (-1., 1., 1., 1.),
            (0., 0., 0., 1.),
            (1., 1., 10., 1.),
            (f64::NAN, 0., 1., 1.),
        ] {
            assert!(region(bad, 10, 10).is_err());
        }
    }
}

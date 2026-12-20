//! One consented portal connection per MCP session. The helper owns the
//! session bus connection and the restricted PipeWire fd for its lifetime.
use crate::{
    capture::screenshot::RawCapture,
    display::{
        scaling::{compute_target_dims_capped, MAX_DIMENSION, REGION_MAX_DIMENSION},
        view::ViewFrame,
    },
    error::{NovaError, Result as Native},
    tools::input::InputTarget,
};
use anyhow::{ensure, Context, Result};
use image::{imageops, RgbImage};
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, Stdio},
    sync::Mutex,
    time::Duration,
};

#[derive(Default, Debug)]
pub(super) struct Portal(Mutex<Option<Worker>>);

#[derive(Debug)]
struct Worker {
    child: Child,
    socket: BufReader<UnixStream>,
    geometry: Option<Geometry>,
}

#[derive(serde::Deserialize)]
struct Response {
    ok: bool,
    error: Option<String>,
    #[serde(flatten)]
    geometry: Option<Geometry>,
}

#[derive(Debug, PartialEq, serde::Deserialize)]
struct Geometry {
    keyboard: bool,
    pointer: bool,
    width: u32,
    height: u32,
    logical_width: u32,
    logical_height: u32,
}

type Region = (f64, f64, f64, f64);

impl Worker {
    fn start() -> Result<Self> {
        let (socket, peer) = UnixStream::pair()?;
        socket.set_write_timeout(Some(Duration::from_secs(2)))?;
        let child = Command::new("/usr/bin/python3")
            .args(["-I", "-u", "-c", include_str!("portal.py")])
            .stdin(OwnedFd::from(peer.try_clone()?))
            .stdout(OwnedFd::from(peer))
            .stderr(Stdio::null())
            .spawn()
            .context("install system Python 3 and the Wayland portal dependencies")?;
        Ok(Self {
            child,
            socket: BufReader::new(socket),
            geometry: None,
        })
    }

    fn request(&mut self, command: Value) -> Result<Response> {
        let socket = self.socket.get_mut();
        socket.set_read_timeout(Some(Duration::from_secs(if self.geometry.is_some() {
            10
        } else {
            85
        })))?;
        writeln!(socket, "{command}")?;
        let mut line = Vec::new();
        (&mut self.socket).take(4097).read_until(b'\n', &mut line)?;
        ensure!(
            line.len() <= 4096 && line.last() == Some(&b'\n'),
            "desktop sharing ended, take a new screenshot"
        );
        let response: Response = serde_json::from_slice(&line)?;
        ensure!(
            response.ok,
            "{}",
            response.error.as_deref().unwrap_or("portal request failed")
        );
        Ok(response)
    }

    fn capture(&mut self, region: Option<Region>) -> Result<RawCapture> {
        let g = self
            .request(json!({"op":"capture"}))?
            .geometry
            .context("missing stream geometry")?;
        let pixels = u64::from(g.width) * u64::from(g.height);
        ensure!(
            (1..=64 * 1024 * 1024).contains(&pixels) && g.logical_width > 0 && g.logical_height > 0,
            "invalid stream geometry"
        );
        let logical = (g.logical_width, g.logical_height);
        ensure!(
            self.geometry.as_ref().is_none_or(|old| old == &g),
            "shared monitor changed, take a new screenshot"
        );
        let mut frame = RgbImage::new(g.width, g.height);
        self.socket.read_exact(frame.as_mut())?;
        let raw = render(frame, logical, region)?;
        self.geometry = Some(g);
        Ok(raw)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // A clean EOF lets the helper close the portal. Killing a stuck
        // helper also releases its unique D-Bus owner and all associated grants.
        let _ = self.socket.get_ref().shutdown(std::net::Shutdown::Both);
        for _ in 0..20 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Portal {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Option<Worker>>> {
        let mut slot = self
            .0
            .try_lock()
            .map_err(|_| anyhow::anyhow!("Wayland desktop busy, wait for the previous request"))?;
        if slot
            .as_mut()
            .is_some_and(|w| matches!(w.child.try_wait(), Ok(Some(_))))
        {
            *slot = None;
        }
        Ok(slot)
    }

    pub(super) fn capture(&self, region: Option<Region>) -> Result<RawCapture, String> {
        let capture = || -> Result<RawCapture> {
            let mut slot = self.lock()?;
            if slot.is_none() && region.is_none() {
                *slot = Some(Worker::start()?);
            }
            let worker = slot
                .as_mut()
                .context("take a full screenshot before selecting a region")?;
            let result = worker.capture(region);
            if result.is_err() {
                *slot = None;
            }
            result
        };
        capture().map_err(|e| format!("Wayland capture: {e}"))
    }

    pub(super) fn input(&self, target: InputTarget, command: Value) -> Native<()> {
        self.send(target, command)
            .map_err(|e| NovaError::Input(format!("Wayland input: {e}")))
    }

    fn send(&self, target: InputTarget, command: Value) -> Result<()> {
        ensure!(target == InputTarget::Global, "foreground input only");
        let mut slot = self.lock()?;
        let worker = slot
            .as_mut()
            .context("take a screenshot and grant Wayland desktop control before sending input")?;
        let g = worker.geometry.as_ref().context("no shared monitor")?;
        if command.get("keysyms").is_some() {
            ensure!(g.keyboard, "keyboard control unavailable for this share");
        } else {
            ensure!(g.pointer, "pointer control unavailable for this share");
            let x = command["x"].as_f64().context("invalid x")?;
            let y = command["y"].as_f64().context("invalid y")?;
            ensure!(
                x >= 0. && y >= 0. && x < g.logical_width.into() && y < g.logical_height.into(),
                "outside the shared monitor"
            );
            if let Some(lines) = command["lines"].as_i64() {
                ensure!(
                    (1..=100).contains(&lines.unsigned_abs()),
                    "expected 1 to 100 scroll lines"
                );
            }
        }
        // Never retry an input: it may already have reached the compositor.
        if let Err(e) = worker.request(command) {
            *slot = None;
            return Err(e);
        }
        Ok(())
    }
}

impl super::Desktop {
    pub(crate) fn grant(&self) -> &'static str {
        let Ok(slot) = self.portal.lock() else {
            return "busy";
        };
        match slot
            .as_ref()
            .and_then(|w| w.geometry.as_ref())
            .map(|g| (g.pointer, g.keyboard))
        {
            Some((true, true)) => "pointer and keyboard",
            Some((true, false)) => "pointer only",
            Some((false, true)) => "keyboard only",
            Some((false, false)) => "read-only",
            None => "inactive",
        }
    }
}

pub fn local_grant() -> &'static str {
    super::LOCAL.grant()
}

// The portal accepts logical coordinates relative to the selected monitor.
// Keep the actual crop edges, even for a fractional display scale.
fn render(mut image: RgbImage, logical: (u32, u32), region: Option<Region>) -> Result<RawCapture> {
    let (w, h) = image.dimensions();
    let (lw, lh) = (f64::from(logical.0), f64::from(logical.1));
    let (sx, sy) = (lw / f64::from(w), lh / f64::from(h));
    let (origin, cap) = if let Some((x, y, width, height)) = region {
        ensure!(
            x >= 0. && y >= 0. && width > 0. && height > 0. && x + width <= lw && y + height <= lh,
            "region outside shared monitor"
        );
        let (left, top) = ((x / sx).floor() as u32, (y / sy).floor() as u32);
        let right = (((x + width) / sx).ceil() as u32).min(w);
        let bottom = (((y + height) / sy).ceil() as u32).min(h);
        ensure!(right > left && bottom > top, "empty capture region");
        image = imageops::crop_imm(&image, left, top, right - left, bottom - top).to_image();
        ((left as f64 * sx, top as f64 * sy), REGION_MAX_DIMENSION)
    } else {
        ((0., 0.), MAX_DIMENSION)
    };
    let (w, h) = image.dimensions();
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
        window_pid: None,
        view: ViewFrame {
            origin,
            region: (w as f64 * sx, h as f64 * sy),
            screenshot: (dims.width.into(), dims.height.into()),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fractional_scale_and_crop_use_monitor_coordinates() {
        let raw = render(
            RgbImage::new(300, 150),
            (200, 100),
            Some((10., 12., 60., 40.)),
        )
        .unwrap();
        assert_eq!(raw.image.dimensions(), (90, 60));
        assert_eq!(raw.view.to_logical(45., 30.), (40., 32.));
        assert!(render(RgbImage::new(20, 20), (10, 10), Some((9., 0., 2., 1.))).is_err());
    }
    #[test]
    fn input_cannot_start_a_session() {
        let p = Portal::default();
        for target in [InputTarget::Global, InputTarget::Pid(42)] {
            assert!(p.input(target, json!({"op":"click"})).is_err());
        }
        assert!(p.0.lock().unwrap().is_none());
    }
}

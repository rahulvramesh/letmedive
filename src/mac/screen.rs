//! Live view of the main display through a ScreenCaptureKit stream.
//!
//! This is Letmedive's stand-in for Skydive's live video feed. The stream runs
//! for the whole session and always holds the newest frame, so taking a
//! "screenshot" for the model costs nothing at decision time. ScreenCaptureKit
//! only delivers a frame when the screen changes, so the arrival times of
//! frames also tell us when the screen has settled after an action, which
//! replaces fixed sleeps.

use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use screencapturekit::cm::CMSampleBufferExt;
use screencapturekit::cv::CVPixelBufferLockFlags;
use screencapturekit::prelude::*;

use super::ax::Rect;

/// Long edge of frames sent to the model. DeepSeek rescales images to about
/// 1300×1300 in area, so larger frames only cost bandwidth.
const MAX_EDGE: u32 = 1280;
const THUMB_W: usize = 48;
const THUMB_H: usize = 30;

pub struct Frame {
    pub bgra: Vec<u8>,
    pub width: usize,
    pub height: usize,
    pub bytes_per_row: usize,
}

#[derive(Default)]
struct Shared {
    frame: Option<Arc<Frame>>,
    thumb: Vec<u8>,
    /// When the picture last changed by more than a caret blink.
    changed_at: Option<Instant>,
    frames: u64,
}

unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

/// Asks for Screen Recording if it isn't granted yet. Called at launch so the
/// prompt doesn't interrupt the first task.
pub fn request_access() {
    unsafe {
        if !CGPreflightScreenCaptureAccess() {
            CGRequestScreenCaptureAccess();
        }
    }
}

pub struct Screen {
    shared: Arc<Mutex<Shared>>,
    stream: SCStream,
}

impl Screen {
    /// Start streaming the main display, leaving out every window of this process.
    pub fn start() -> Result<Self> {
        let content =
            SCShareableContent::get().map_err(|e| anyhow!("screen recording permission? {e:?}"))?;
        let display = content
            .displays()
            .into_iter()
            .next()
            .context("no display")?;
        let me = std::process::id() as i32;
        let apps = content.applications();
        let mine: Vec<&SCRunningApplication> =
            apps.iter().filter(|a| a.process_id() == me).collect();
        let filter = SCContentFilter::create()
            .with_display(&display)
            .with_excluding_applications(&mine, &[])
            .build()
            .map_err(|e| anyhow!("content filter: {e:?}"))?;

        let f = display.frame();
        let rect = Rect {
            x: f.origin.x,
            y: f.origin.y,
            w: f.size.width,
            h: f.size.height,
        };
        let scale = (MAX_EDGE as f64 / rect.w.max(rect.h)).min(2.0);
        let config = SCStreamConfiguration::new()
            .with_width((rect.w * scale).round() as u32)
            .with_height((rect.h * scale).round() as u32)
            .with_pixel_format(PixelFormat::BGRA)
            .with_shows_cursor(false)
            .with_minimum_frame_interval(&CMTime::new(1, 15))
            .with_queue_depth(4);

        let shared = Arc::new(Mutex::new(Shared::default()));
        let sink = shared.clone();
        let mut stream = SCStream::new(&filter, &config).map_err(|e| anyhow!("SCStream: {e:?}"))?;
        stream
            .add_output_handler(
                move |sample: CMSampleBuffer, kind: SCStreamOutputType| {
                    if kind != SCStreamOutputType::Screen {
                        return;
                    }
                    // Idle frames (nothing changed) carry no pixel buffer.
                    let Some(pb) = sample.pixel_buffer() else {
                        return;
                    };
                    let Ok(guard) = pb.lock(CVPixelBufferLockFlags::READ_ONLY) else {
                        return;
                    };
                    let Some(bytes) = (unsafe { guard.as_slice() }) else {
                        return;
                    };
                    let frame = Frame {
                        bgra: bytes.to_vec(),
                        width: guard.width(),
                        height: guard.height(),
                        bytes_per_row: guard.bytes_per_row(),
                    };
                    let thumb = thumbnail(&frame);
                    let mut s = sink.lock().unwrap();
                    if s.thumb.is_empty() || difference(&s.thumb, &thumb) > 0.004 {
                        s.changed_at = Some(Instant::now());
                    }
                    s.thumb = thumb;
                    s.frame = Some(Arc::new(frame));
                    s.frames += 1;
                },
                SCStreamOutputType::Screen,
            )
            .map_err(|e| anyhow!("output handler: {e:?}"))?;
        stream
            .start_capture()
            .map_err(|e| anyhow!("start capture: {e:?}"))?;
        Ok(Screen { shared, stream })
    }

    pub fn latest(&self) -> Option<Arc<Frame>> {
        self.shared.lock().unwrap().frame.clone()
    }

    /// Wait for the screen to react to an action that ended at `since`, then
    /// to be still for `quiet`. If nothing changes within `no_change`, the
    /// action had no visible effect and waiting longer won't help. Never waits
    /// more than `max`. Returns how long it waited.
    pub fn settle(
        &self,
        since: Instant,
        quiet: Duration,
        no_change: Duration,
        max: Duration,
    ) -> Duration {
        let started = Instant::now();
        loop {
            let changed_at = self.shared.lock().unwrap().changed_at;
            let reacted = changed_at.filter(|t| *t > since);
            let ready = match reacted {
                Some(t) => t.elapsed() >= quiet,
                None => since.elapsed() >= no_change,
            };
            if ready || started.elapsed() >= max {
                return started.elapsed();
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Wait for the first frame after the stream starts.
    pub fn first_frame(&self, max: Duration) -> Result<()> {
        let started = Instant::now();
        while self.latest().is_none() {
            if started.elapsed() > max {
                anyhow::bail!("no frames from ScreenCaptureKit (is Screen Recording allowed?)");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }

    pub fn stop(&self) {
        let _ = self.stream.stop_capture();
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Frame {
    /// JPEG bytes for the model.
    pub fn to_jpeg(&self, quality: u8) -> Result<Vec<u8>> {
        let mut rgb = Vec::with_capacity(self.width * self.height * 3);
        for row in 0..self.height {
            let line =
                &self.bgra[row * self.bytes_per_row..row * self.bytes_per_row + self.width * 4];
            for px in line.chunks_exact(4) {
                rgb.extend_from_slice(&[px[2], px[1], px[0]]);
            }
        }
        let mut out = Cursor::new(Vec::new());
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality);
        image::ImageEncoder::write_image(
            encoder,
            &rgb,
            self.width as u32,
            self.height as u32,
            image::ExtendedColorType::Rgb8,
        )?;
        Ok(out.into_inner())
    }
}

fn thumbnail(f: &Frame) -> Vec<u8> {
    let mut out = Vec::with_capacity(THUMB_W * THUMB_H);
    for ty in 0..THUMB_H {
        let y = (ty * f.height + f.height / (2 * THUMB_H)) / THUMB_H;
        for tx in 0..THUMB_W {
            let x = (tx * f.width + f.width / (2 * THUMB_W)) / THUMB_W;
            let i = y * f.bytes_per_row + x * 4;
            let (b, g, r) = (f.bgra[i] as u32, f.bgra[i + 1] as u32, f.bgra[i + 2] as u32);
            out.push(((r * 3 + g * 6 + b) / 10) as u8);
        }
    }
    out
}

/// Mean absolute luminance difference between two thumbnails, 0..1.
fn difference(a: &[u8], b: &[u8]) -> f64 {
    if a.len() != b.len() {
        return 1.0;
    }
    let sum: u64 = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as u64).sum();
    sum as f64 / (a.len() as f64 * 255.0)
}

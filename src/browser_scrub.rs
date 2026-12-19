//! One cancellable decode plus a bounded, session-only texture LRU.
use super::*;
use std::{
    io::Read,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

#[derive(PartialEq, Eq, Clone)]
struct Key(u64, MediaId, Fingerprint, u64, u16);
struct Request {
    key: Key,
    since: Instant,
    done: bool,
    texture: Option<egui::TextureHandle>,
}
enum Frame {
    Reuse,
    Pixels(egui::ColorImage),
}
struct Flight {
    key: Key,
    stop: Arc<AtomicBool>,
    cached: Option<egui::TextureHandle>,
    rx: mpsc::Receiver<Option<Frame>>,
}
impl Drop for Flight {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
#[derive(Default)]
pub(super) struct Preview {
    pub hovered: bool,
    recent: std::collections::VecDeque<(Key, egui::TextureHandle)>,
    pub hits: u64,
    pub decodes: u64,
    request: Option<Request>,
    flight: Option<Flight>,
}
fn frame(file: &MediaFile, ms: u64, angle: u16, stop: &AtomicBool) -> Option<egui::ColorImage> {
    let valid = || {
        !stop.load(Ordering::Acquire)
            && Fingerprint::read(&file.path).ok().as_ref() == Some(&file.fingerprint)
    };
    if !valid() {
        return None;
    }
    let mut cmd =
        crate::thumbnails::hidden_command(crate::native::runtime_dir().join("ffmpeg.exe"));
    let rotate = match angle {
        90 => "transpose=clock,",
        180 => "hflip,vflip,",
        270 => "transpose=cclock,",
        _ => "",
    };
    let filter = format!(
        "{rotate}scale=192:108:force_original_aspect_ratio=decrease:force_divisible_by=2,pad=192:108:(ow-iw)/2:(oh-ih)/2"
    );
    let mut child = cmd
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "file,pipe",
            "-threads",
            "1",
            "-filter_threads",
            "1",
            "-ss",
            &format!("{:.3}", ms as f64 / 1000.),
            "-i",
        ])
        .arg(&file.path)
        .args([
            "-map",
            "0:V:0",
            "-an",
            "-sn",
            "-frames:v",
            "1",
            "-vf",
            &filter,
            "-threads",
            "1",
            "-pix_fmt",
            "rgba",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    const BYTES: usize = 192 * 108 * 4;
    let pipe = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut data = vec![0; BYTES];
        pipe.take(BYTES as u64).read_exact(&mut data).ok()?;
        Some(data)
    });
    let start = Instant::now();
    let ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None)
                if !stop.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(5) =>
            {
                std::thread::sleep(Duration::from_millis(15))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let data = reader.join().ok()??;
    (ok && valid()).then(|| egui::ColorImage::from_rgba_unmultiplied([192, 108], &data))
}
impl Preview {
    pub fn ready(&self) -> bool {
        self.request.as_ref().is_some_and(|r| r.texture.is_some())
    }
    pub fn clear(&mut self) {
        self.request = None;
        if let Some(f) = &self.flight {
            f.stop.store(true, Ordering::Release);
            if !matches!(f.rx.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                self.flight = None;
            }
        }
    }
    pub fn show(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        duration: f64,
        generation: u64,
        record: &MediaRecord,
        angle: u16,
    ) {
        let Some(pos) = response.hover_pos() else {
            return;
        };
        self.hovered = true;
        let fraction = ((pos.x - response.rect.left()) / response.rect.width()).clamp(0., 1.);
        let ms = (duration * 1000. * fraction as f64) as u64;
        let target = (ms / 100 * 100).min(((duration * 1000.) as u64).saturating_sub(100));
        let key = Key(
            generation,
            record.id,
            record.file.fingerprint.clone(),
            target,
            angle,
        );
        let ctx = ui.ctx();
        if self.request.as_ref().is_none_or(|r| r.key != key) {
            self.clear();
            self.recent.retain(|(k, _)| {
                k.0 == generation
                    && k.1 == record.id
                    && k.2 == record.file.fingerprint
                    && k.4 == angle
            });
            self.request = Some(Request {
                key: key.clone(),
                since: Instant::now(),
                done: false,
                texture: None,
            });
        }
        let r = self.request.as_mut().unwrap();
        if let Some(f) = &self.flight {
            let result = f.rx.try_recv();
            if !matches!(result, Err(mpsc::TryRecvError::Empty)) {
                if f.key == key && !f.stop.load(Ordering::Acquire) {
                    r.done = true;
                    if let Ok(Some(img)) = result {
                        let texture = match img {
                            Frame::Reuse => {
                                self.hits += 1;
                                f.cached.as_ref().unwrap().clone()
                            }
                            Frame::Pixels(img) => {
                                ctx.load_texture("seek-frame", img, egui::TextureOptions::LINEAR)
                            }
                        };
                        self.recent.push_front((key.clone(), texture.clone()));
                        self.recent.truncate(8);
                        r.texture = Some(texture);
                    }
                }
                self.flight = None;
            }
        }
        if !r.done && self.flight.is_none() {
            let hit = self.recent.iter().position(|(k, _)| k == &key);
            let delay = Duration::from_millis(if hit.is_some() { 0 } else { 180 });
            if r.since.elapsed() >= delay {
                let (tx, rx) = mpsc::channel();
                let stop = Arc::new(AtomicBool::new(false));
                let cached = hit.and_then(|i| self.recent.remove(i)).map(|(_, t)| t);
                let reuse = cached.is_some();
                if !reuse {
                    self.decodes += 1;
                }
                self.flight = Some(Flight {
                    cached,
                    rx,
                    stop: stop.clone(),
                    key,
                });
                let file = record.file.clone();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let result = if reuse {
                        (Fingerprint::read(&file.path).ok() == Some(file.fingerprint))
                            .then_some(Frame::Reuse)
                    } else {
                        frame(&file, target, angle, &stop).map(Frame::Pixels)
                    };
                    let _ = tx.send(result);
                    ctx.request_repaint();
                });
            } else {
                ctx.request_repaint_after(delay.saturating_sub(r.since.elapsed()));
            }
        }
        let size = egui::vec2(200., if r.texture.is_some() { 138. } else { 26. });
        let screen = ctx.content_rect();
        let x = (pos.x - size.x / 2.)
            .min(screen.right() - size.x)
            .max(screen.left());
        let rect = Rect::from_min_size(egui::pos2(x, response.rect.top() - size.y - 6.), size);
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::unique("hover-frame"),
        ));
        painter.rect_filled(rect, 6., Color32::from_black_alpha(234));
        if let Some(t) = &r.texture {
            painter.image(
                t.id(),
                Rect::from_min_size(rect.min + Vec2::splat(4.), egui::vec2(192., 108.)),
                Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.)),
                Color32::WHITE,
            );
        }
        let mut label = format_time(ms);
        if r.done && r.texture.is_none() {
            label.push_str(" · ");
            label.push_str(media_browser::ui_text!(preview_error));
        }
        painter.text(
            rect.center_bottom() - egui::vec2(0., 13.),
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(13.),
            Color32::WHITE,
        );
    }
}

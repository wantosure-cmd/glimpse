//! One cancellable decode plus a bounded, session-only texture LRU.
use super::*;
use std::{
    io::{BufRead, BufReader, Read},
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};

#[derive(PartialEq, Eq, Clone)]
struct Key(u64, MediaId, Fingerprint, u64, u16);
impl Key {
    fn same_video(&self, other: &Self) -> bool {
        self.0 == other.0 && self.1 == other.1 && self.2 == other.2 && self.4 == other.4
    }
}

struct Request {
    key: Key,
    forward: bool,
    since: Instant,
    done: bool,
    texture: Option<egui::TextureHandle>,
}
enum Frame {
    Nearby(u64, egui::ColorImage),
    Adjacent(u64, egui::ColorImage),
    Finished,
    Reuse,
    Pixels(egui::ColorImage),
}
struct Flight {
    forward: bool,
    streamed: bool,
    key: Key,
    stop: Arc<AtomicBool>,
    cached: Option<egui::TextureHandle>,
    rx: mpsc::Receiver<Option<Frame>>,
}
impl Flight {
    // Cancelled samples may still be queued. Only a terminal event means
    // the decoder is gone and another one may start.
    fn drained(&self) -> bool {
        loop {
            match self.rx.try_recv() {
                Ok(Some(Frame::Nearby(..) | Frame::Adjacent(..))) => continue,
                Err(mpsc::TryRecvError::Empty) => return false,
                _ => return true,
            }
        }
    }
}
impl Drop for Flight {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
#[derive(Default)]
pub(super) struct Preview {
    pub hovered: bool,
    nearby: Option<(Key, u64, Instant, egui::TextureHandle)>,
    sampled_at: Option<(u64, Instant)>,
    last_remote: Option<Instant>,
    recent: std::collections::VecDeque<(Key, egui::TextureHandle)>,
    adjacent: std::collections::VecDeque<(Key, egui::TextureHandle)>,
    pub hits: u64,
    pub decodes: u64,
    request: Option<Request>,
    flight: Option<Flight>,
    retiring: Option<Flight>,
}
fn preview_threads(size: Option<(u32, u32)>, remote: bool) -> &'static str {
    // Bound additional frame buffers to local HD sources only.
    if !remote && size.is_some_and(|(w, h)| {
        (721..=1080).contains(&w.min(h)) && w.max(h) <= 1920
    }) {
        "2"
    } else {
        "1"
    }
}

// A short clip can span many pixels per 100 ms bucket. On long clips
// target the buckets actually reachable one, two and three pixels left.
fn neighbor_steps(ms: u64, ms_per_pixel: f64) -> [u64; 3] {
    if ms_per_pixel <= 100.0 {
        return [100, 200, 300];
    }
    std::array::from_fn(|i| {
        let earlier = (ms as f64 - ms_per_pixel * (i + 1) as f64).max(0.) as u64;
        (ms / 100 - earlier / 100) * 100
    })
}

struct NeighborPlan {
    forward: Option<egui::Context>,
    steps: [u64; 3],
    sender: mpsc::Sender<Option<Frame>>,
}

fn crossed_neighbor(clock: &str, target: u64, steps: [u64; 3]) -> Option<u64> {
    // FFmpeg selects the first frame crossing each boundary, as for an
    // independent seek. Reject ambiguous fractional ticks and large gaps.
    let (pts, base) = clock.split_once(' ')?;
    let (num, den) = base.split_once('/')?;
    let (pts, num, den) = (pts.parse::<i64>().ok()?, num.parse::<i32>().ok()?, den.parse::<i32>().ok()?);
    if pts >= 0 || num <= 0 || den <= 0 { return None; }
    let ticks = -(pts as i128) * num as i128 * 1000;
    let den = den as i128;
    for step in steps {
        let boundary = step as i128 * den;
        if ticks <= boundary {
            if boundary % (1000 * num as i128) != 0 || boundary - ticks >= 100 * den {
                return None;
            }
            return target.checked_sub(step);
        }
    }
    None
}

// Only reuse the first frame crossing a representable 100 ms boundary.
// The selector also emits trailing frames to bound work on sparse streams.
fn forward_neighbor(clock: &str, target: u64, next: u64) -> Option<u64> {
    let (pts, base) = clock.split_once(' ')?;
    let (num, den) = base.split_once('/')?;
    let pts = pts.parse::<i64>().ok()?;
    let num = num.parse::<i32>().ok()? as i128;
    let den = den.parse::<i32>().ok()? as i128;
    if pts < 0 || num <= 0 || den <= 0 || (100 * den) % (1000 * num) != 0 {
        return None;
    }
    let step = (pts as i128 * num * 1000 / den / 100) * 100;
    (step >= next as i128 && step <= 300).then(|| target + step as u64)
}

fn frame(file: &MediaFile, ms: u64, angle: u16, threads: &str, stop: &AtomicBool,
         adjacent: Option<NeighborPlan>,
         nearby: Option<impl FnOnce(u64, egui::ColorImage) + Send + 'static>) -> Option<Frame> {
    let progressive = nearby.is_some();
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
    let filter = if progressive {
        // Indexed local MP4/MOV files usually supply stream parameters in
        // the header. The exact-only fallback retains full stream probing.
        if !media_browser::media_path::virtual_hint(&file.path)
            && file.path.extension().and_then(|s| s.to_str()).is_some_and(|ext| {
                ["mp4", "mov", "m4v"].iter().any(|kind| ext.eq_ignore_ascii_case(kind))
            })
        {
            cmd.arg("-nofind_stream_info");
        }
        cmd.args(["-noaccurate_seek"]);
        if let Some(plan) = &adjacent {
            let forward = plan.forward.is_some();
            let mut selector = if forward {
                String::from("eq(n,0)+gte(pts,0)*lt(prev_pts,0)+gte(t,0.3)")
            } else {
                String::from("eq(n,0)+gte(t,0)")
            };
            for step in plan.steps {
                let sign = if forward { "" } else { "-" };
                let pts = format!("round({sign}{step}/(1000*TB))");
                selector.push_str(&format!("+gte(pts,{pts})*lt(prev_pts,{pts})"));
            }
            format!("select='{selector}',{filter}")
        } else {
            format!("select='eq(n,0)+gte(t,0)',{filter}")
        }
    } else { filter };
    cmd
        .args([
            "-nostdin",
            "-v",
            "quiet",
            "-protocol_whitelist",
            "file,pipe",
            "-threads",
            threads,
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
            if adjacent.is_some() { "5" } else if progressive { "2" } else { "1" },
            "-vf",
            &filter,
            "-threads",
            "1",
            "-pix_fmt",
            "rgba",
            "-flush_packets", "1",
        ]);
    if progressive {
        // Per-frame timestamps use a separate pipe. Keep original filter time
        // base for VFR, without frame-rate conversion or duplicate frames.
        cmd.args(["-fps_mode", "passthrough", "-enc_time_base", "filter",
                  "-stats_enc_pre", "pipe:2", "-stats_enc_pre_fmt", "{t} {pts} {tb}"]);
    }
    let mut child = cmd.args([
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if progressive { Stdio::piped() } else { Stdio::null() })
        .spawn()
        .ok()?;
    const BYTES: usize = 192 * 108 * 4;
    let mut pipe = child.stdout.take()?;
    let timestamps = child.stderr.take();
    let source = file.clone();
    let reader = std::thread::spawn(move || {
        let mut data = vec![0; BYTES];
        pipe.read_exact(&mut data).ok()?;
        if let (Some(callback), Some(stderr)) = (nearby, timestamps) {
            let mut lines = BufReader::new(stderr.take(512)).lines();
            let mut first = Some(callback);
            loop {
                let line = lines.next()?.ok()?;
                let (seconds, clock) = line.trim().split_once(' ')?;
                let offset = seconds.parse::<f64>().ok().filter(|v| v.is_finite())?;
                if offset >= 0. {
                    if let Some(plan) = adjacent.as_ref().filter(|p| p.forward.is_some()) {
                        // Publish the exact frame immediately. Never wait for lookahead
                        // to finish before displaying the requested position.
                        let mut at = ms;
                        let mut next_step = ((offset * 10.).floor() as u64).saturating_add(1).saturating_mul(100);
                        loop {
                            if Fingerprint::read(&source.path).ok().as_ref() != Some(&source.fingerprint) {
                                return None;
                            }
                            let pixels = egui::ColorImage::from_rgba_unmultiplied([192, 108], &data);
                            plan.sender.send(Some(Frame::Adjacent(at, pixels))).ok()?;
                            plan.forward.as_ref()?.request_repaint();
                            if pipe.read_exact(&mut data).is_err() { break; }
                            let line = lines.next()?.ok()?;
                            let (_, clock) = line.trim().split_once(' ')?;
                            let Some(next) = forward_neighbor(clock, ms, next_step) else {
                                let _ = std::io::copy(&mut pipe, &mut std::io::sink());
                                break;
                            };
                            at = next;
                            next_step = at - ms + 100;
                        }
                        return Some(Frame::Finished);
                    }
                    // VFR or a short preroll may yield fewer than three neighbors.
                    let _ = std::io::copy(&mut pipe, &mut std::io::sink());
                    break;
                }
                if Fingerprint::read(&source.path).ok().as_ref() != Some(&source.fingerprint) {
                    return None;
                }
                if let Some(callback) = first.take() {
                    let at = (ms as f64 + offset * 1000.).round().max(0.) as u64;
                    callback(at, egui::ColorImage::from_rgba_unmultiplied([192, 108], &data));
                } else if let Some(plan) = &adjacent
                    && let Some(at) = crossed_neighbor(clock, ms, plan.steps)
                {
                    let _ = plan.sender.send(Some(Frame::Adjacent(at,
                        egui::ColorImage::from_rgba_unmultiplied([192, 108], &data))));
                }
                pipe.read_exact(&mut data).ok()?;
            }
        }
        Some(Frame::Pixels(egui::ColorImage::from_rgba_unmultiplied([192, 108], &data)))
    });
    let start = Instant::now();
    let ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None)
                if !stop.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(5) =>
            {
                std::thread::sleep(Duration::from_millis(5))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let data = reader.join().ok()??;
    (ok && valid()).then_some(data)
}
impl Preview {
    pub fn ready(&self) -> bool {
        self.request.as_ref().is_some_and(|r| r.texture.is_some())
    }
    pub fn clear(&mut self) {
        self.request = None;
        self.nearby = None;
        self.sampled_at = None;
        if let Some(f) = &self.flight {
            f.stop.store(true, Ordering::Release);
            if f.drained() {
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
        let Some(mut pos) = response.interact_pointer_pos().or_else(|| response.hover_pos()) else {
            return;
        };
        pos.x = pos.x.clamp(response.rect.left(), response.rect.right());
        self.hovered = true;
        // Match egui's circular slider travel, including the two end stops.
        let inset = response.rect.height() / 2.5;
        let rail = response.rect.x_range().shrink(inset);
        let fraction = ((pos.x - rail.min) / rail.span().max(1.)).clamp(0., 1.);
        let remote = media_browser::media_path::virtual_hint(&record.file.path);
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
            let same = self.request.as_ref().is_some_and(|r| r.key.same_video(&key));
            // One decoder samples continuous pointer movement, including remote
            // volumes. A different source or file version cancels immediately.
            if !same { self.clear(); }
            let since = Instant::now();
            self.adjacent.retain(|(k, _)| k.same_video(&key));
            self.recent.retain(|(k, _)| k.same_video(&key));
            let forward = same && self.request.as_ref().is_some_and(|r| r.key.3 < target);
            self.request = Some(Request {
                forward,
                key: key.clone(),
                since,
                done: false,
                texture: None,
            });
        }
        let r = self.request.as_mut().unwrap();
        if self.retiring.as_ref().is_some_and(Flight::drained) {
            self.retiring = None;
        }
        // A cache hit needs only an asynchronous fingerprint check. Allow
        // that check while the previous lookahead process is exiting.
        let cached = !r.done && self.recent.iter().chain(&self.adjacent).any(|(k, _)| k == &key);
        if cached && self.retiring.is_none() && self.flight.as_ref().is_some_and(|f| f.streamed) {
            self.retiring = self.flight.take();
            if let Some(old) = &self.retiring {
                old.stop.store(true, Ordering::Release);
            }
        }
        let settle = Duration::from_millis(if remote { 180 } else { 85 });
        if let Some(f) = &mut self.flight {
            // During movement let sampled frames complete. Once settled, never
            // queue the exact target behind a slow seek to a different point.
            if f.key != key && !f.stop.load(Ordering::Acquire) {
                let following = f.forward && f.streamed && f.key.same_video(&key)
                    && (100..=300).contains(&target.saturating_sub(f.key.3));
                let budget = if following { Duration::from_millis(250) } else { settle };
                let left = budget.saturating_sub(r.since.elapsed());
                if !r.done && (cached || left.is_zero() || (!following && self.nearby.as_ref().is_some_and(|(k, ..)| *k == f.key))) {
                    f.stop.store(true, Ordering::Release);
                } else if !r.done {
                    ctx.request_repaint_after(left);
                }
            }
            let result = loop {
                let (at, pixels) = match f.rx.try_recv() {
                    Ok(Some(Frame::Adjacent(at, pixels))) => {
                        if f.key.same_video(&key) && !f.stop.load(Ordering::Acquire) {
                            if f.forward && at == f.key.3 { f.streamed = true; }
                            if at == target {
                                let t = ctx.load_texture("seek-frame", pixels, egui::TextureOptions::LINEAR);
                                self.recent.push_front((key.clone(), t.clone()));
                                self.recent.truncate(8);
                                self.adjacent.truncate(8 - self.recent.len());
                                self.nearby = None;
                                self.sampled_at = Some((at, Instant::now()));
                                r.texture = Some(t);
                                r.done = true;
                                if f.key != key { self.hits += 1; }
                                continue;
                            }
                            let mut earlier = f.key.clone();
                            earlier.3 = at;
                            if !self.recent.iter().any(|(k, _)| *k == earlier) {
                                // Prefer actual requests. Reclaim at most the three
                                // coldest slots, even after a long hover session.
                                self.recent.truncate(7 - self.adjacent.len().min(2));
                                self.adjacent.retain(|(k, _)| *k != earlier);
                                self.adjacent.push_front((earlier,
                                    ctx.load_texture("seek-neighbor", pixels, egui::TextureOptions::LINEAR)));
                                self.adjacent.truncate(3.min(8 - self.recent.len()));
                            }
                        }
                        continue;
                    }
                    Ok(Some(Frame::Nearby(at, pixels))) => (at, pixels),
                    other => break other,
                };
                if f.key.same_video(&key) && !f.stop.load(Ordering::Acquire) {
                    self.nearby = Some((f.key.clone(), at, Instant::now(),
                        ctx.load_texture("seek-sample", pixels, egui::TextureOptions::LINEAR)));
                    if f.key != key {
                        f.stop.store(true, Ordering::Release);
                    }
                }
            };
            if !matches!(result, Err(mpsc::TryRecvError::Empty)) {
                if !f.streamed && f.key.same_video(&key) && !f.stop.load(Ordering::Acquire) {
                    r.done = f.key == key;
                    if let Ok(Some(img)) = result {
                        let texture = match img {
                            Frame::Finished | Frame::Nearby(..) | Frame::Adjacent(..) => unreachable!("samples drained above"),
                            Frame::Reuse => {
                                self.hits += 1;
                                f.cached.as_ref().unwrap().clone()
                            }
                            Frame::Pixels(img) => {
                                ctx.load_texture("seek-frame", img, egui::TextureOptions::LINEAR)
                            }
                        };
                        self.sampled_at = Some((f.key.3, Instant::now()));
                        self.recent.push_front((f.key.clone(), texture.clone()));
                        self.recent.truncate(8);
                        self.adjacent.truncate(8 - self.recent.len());
                        if r.done { self.nearby = None; r.texture = Some(texture); }
                    }
                }
                self.flight = None;
            }
        }
        if !r.done && self.flight.is_none() && (cached || self.retiring.is_none()) {
            let hit = self.recent.iter().position(|(k, _)| k == &key);
            // Local seeks start on the first hover. Rate-limit remote reads
            // independently of pointer changes to avoid debounce starvation.
            let delay = if remote && hit.is_none() {
                self.last_remote.map_or(Duration::ZERO, |t| settle.saturating_sub(t.elapsed()))
            } else { Duration::ZERO };
            if delay.is_zero() {
                if remote && hit.is_none() { self.last_remote = Some(Instant::now()); }
                let (tx, rx) = mpsc::channel();
                let stop = Arc::new(AtomicBool::new(false));
                let cached = hit.and_then(|i| self.recent.remove(i))
                    .or_else(|| self.adjacent.iter().position(|(k, _)| k == &key)
                        .and_then(|i| self.adjacent.remove(i)))
                    .map(|(_, t)| t);
                let reuse = cached.is_some();
                if !reuse {
                    self.decodes += 1;
                }
                let threads = preview_threads(record.width.zip(record.height), remote);
                let ms_per_pixel = duration * 1000. / (rail.span().max(1.) * ctx.pixels_per_point()) as f64;
                let steps = neighbor_steps(ms, ms_per_pixel);
                let forward = r.forward && ms_per_pixel <= 100. && target + 300 < (duration * 1000.) as u64;
                let collect = !remote && target == ms / 100 * 100 && (forward || target > steps[2])
                    && steps[0] > 0 && steps[0] < steps[1] && steps[1] < steps[2]
                    && record.width.zip(record.height).is_some_and(|(w, h)| w.min(h) >= 1080);
                self.flight = Some(Flight {
                    forward: forward && collect && !reuse,
                    streamed: false,
                    cached,
                    rx,
                    stop: stop.clone(),
                    key: key.clone(),
                });
                let file = record.file.clone();
                let ctx = ctx.clone();
                std::thread::spawn(move || {
                    let result = if reuse {
                        (Fingerprint::read(&file.path).ok() == Some(file.fingerprint))
                            .then_some(Frame::Reuse)
                    } else {
                        let preview = tx.clone();
                        let wake = ctx.clone();
                        let first = move |at, pixels| {
                            let _ = preview.send(Some(Frame::Nearby(at, pixels)));
                            wake.request_repaint();
                        };
                        let began = Instant::now();
                        let pixels = frame(&file, target, angle, threads, &stop, collect.then(|| NeighborPlan { steps, forward: forward.then(|| ctx.clone()), sender: tx.clone() }), Some(first))
                            .or_else(|| {
                                // Preserve exact-only seeking for unusual containers
                                // or decoders that do not expose the filter clock.
                                if stop.load(Ordering::Acquire) || began.elapsed() >= Duration::from_secs(2) {
                                    return None;
                                }
                                frame(&file, target, angle, threads, &stop, None,
                                    None::<fn(u64, egui::ColorImage)>)
                            });
                        pixels
                    };
                    let _ = tx.send(result);
                    ctx.request_repaint();
                });
            } else {
                ctx.request_repaint_after(delay);
            }
        }
        let pending = r.texture.is_none();
        // Only a fresh sample from this gesture may appear during motion.
        // Never substitute the file poster or an old cache entry for the target.
        let sample = self.recent.front().filter(|(k, _)| pending && !r.done
            && r.since.elapsed() < settle
            && self.sampled_at.is_some_and(|(ms, t)| k.3 == ms && t.elapsed() < Duration::from_millis(300)));
        let partial = self.nearby.as_ref().filter(|(k, _, at, _)| {
            pending && !r.done && (k == &key || (k.same_video(&key)
                && r.since.elapsed() < settle && at.elapsed() < Duration::from_millis(300)))
        });
        let sample = partial.map(|(_, ms, _, t)| (*ms, t))
            .or_else(|| sample.map(|(k, t)| (k.3, t)));
        if sample.is_some() && partial.is_none_or(|(k, ..)| k != &key) {
            ctx.request_repaint_after(Duration::from_millis(30));
        }
        let Some(rect) = card_rect(ctx.content_rect(), response.rect, pos.x) else {
            return;
        };
        let p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::unique("hover-frame"),
        ));
        let accent = ui.visuals().selection.stroke.color;
        p.rect_filled(rect.translate(egui::vec2(0., 3.)).expand(2.), 12., Color32::from_black_alpha(60));
        p.rect_filled(rect, 10., modern_ui::CHROME);
        p.rect_stroke(rect, 10., egui::Stroke::new(1., modern_ui::BORDER), egui::StrokeKind::Inside);
        let image = Rect::from_min_max(rect.min + Vec2::splat(5.), rect.max - egui::vec2(5., 40.));
        if image.height() >= 18. {
            p.rect_filled(image, 6., modern_ui::CANVAS);
            if let Some(t) = r.texture.as_ref().or_else(|| sample.map(|(_, t)| t)) {
                let fit = contain(image, t.size_vec2());
                let tint = Color32::WHITE;
                p.add(egui::epaint::RectShape::filled(fit, 6., tint)
                    .with_texture(t.id(), Rect::from_min_max(Pos2::ZERO, egui::pos2(1., 1.))));
            }
            if pending && r.done {
                p.rect_filled(image, 6., Color32::from_black_alpha(150));
                modern_ui::centered_text(&p, image.center(), media_browser::ui_text!(preview_error), 11., modern_ui::TEXT);
            } else if let Some((sample_ms, _)) = sample {
                let center = image.left_bottom() + egui::vec2(36., -11.);
                p.rect_filled(Rect::from_center_size(center, egui::vec2(66., 18.)), 5., Color32::from_black_alpha(185));
                modern_ui::centered_text(&p, center, &format_time(sample_ms), 11., modern_ui::TEXT);
            } else if pending {
                let center = image.center();
                p.rect_filled(Rect::from_center_size(center, egui::vec2(32., 16.)), 8., Color32::from_black_alpha(160));
                for dx in [-7., 0., 7.] {
                    p.circle_filled(center + egui::vec2(dx, 0.), 1.6, modern_ui::TEXT);
                }
            }
        }
        let y = rect.bottom() - 27.;
        let left = rect.left() + 12.;
        let right = rect.right() - 12.;
        let clock = modern_ui::row_text(&p, egui::pos2(left, y), egui::Align2::LEFT_CENTER,
            &format_time(ms), egui::FontId::proportional(13.), modern_ui::TEXT);
        let total = format_time((duration * 1000.) as u64);
        let line = p.layout_no_wrap(total, egui::FontId::proportional(11.), modern_ui::MUTED);
        if right - line.size().x > clock.right() + 6. {
            p.galley(egui::pos2(right - line.size().x, y - modern_ui::ink_center(&line)), line, modern_ui::MUTED);
        }
        let y = rect.bottom() - 11.;
        let marker = egui::lerp(left..=right, fraction);
        let rail = |x| Rect::from_min_max(egui::pos2(left, y - 1.5), egui::pos2(x, y + 1.5));
        p.rect_filled(rail(right), 2., modern_ui::BORDER);
        p.rect_filled(rail(marker), 2., accent);
        for i in 1..=3 {
            let x = egui::lerp(left..=right, i as f32 / 4.);
            p.circle_filled(egui::pos2(x, y), 1., Color32::from_white_alpha(125));
        }
        p.circle_filled(egui::pos2(marker, y), 3.5, modern_ui::TEXT);
        p.circle_filled(egui::pos2(pos.x, response.rect.center().y), 3., accent);
    }
}

fn card_rect(screen: Rect, seek: Rect, x: f32) -> Option<Rect> {
    let bounds = screen.shrink(8.);
    let bottom = seek.top() - 6.;
    let room = bottom - bounds.top();
    if bounds.width() < 100. || room < 44. {
        return None;
    }
    let width = bounds.width().min(202.);
    let height = (45. + (width - 10.) * 9. / 16.).min(room);
    let left = (x - width * 0.5).clamp(bounds.left(), bounds.right() - width);
    Some(Rect::from_min_size(egui::pos2(left, bottom - height), egui::vec2(width, height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires generated HD and UHD switch fixtures and bundled ffmpeg"]
    fn progressive_seek_matches_exact_pixels() {
        for (name, threads) in [("ab480/media", "2"), ("uhd481", "1")] {
            let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join(name);
            let path = parent.join("0.mp4");
            let file = MediaFile { fingerprint: Fingerprint::read(&path).unwrap(),
                parent, path, kind: MediaKind::Video };
            let stop = AtomicBool::new(false);
            for (i, ms) in [0, 900, 3700, 2100].into_iter().enumerate() {
                let legacy = || {
                    let began = Instant::now();
                    let Some(Frame::Pixels(pixels)) = frame(&file, ms, 0, threads, &stop, None, None::<fn(u64, egui::ColorImage)>) else { panic!() };
                    (pixels, began.elapsed().as_millis())
                };
                let old = (i % 2 == 0).then(legacy);
                let began = Instant::now();
                let (tx, rx) = mpsc::channel();
                let (neighbors, decoded) = mpsc::channel();
                let Some(Frame::Pixels(pixels)) = frame(&file, ms, 0, threads, &stop,
                    (threads == "1" && ms >= 400).then_some(NeighborPlan { forward: None, steps: [100, 200, 300], sender: neighbors }), Some(move |at, p: egui::ColorImage| {
                    assert_eq!(p.size, [192, 108]);
                    tx.send((at, began.elapsed().as_millis())).unwrap();
                })) else { panic!() };
                let elapsed = began.elapsed().as_millis();
                let sample = rx.try_recv().ok();
                let (original, before) = old.unwrap_or_else(legacy);
                println!("{name} target={ms} before={before} sample={sample:?} exact={elapsed}");
                assert!(pixels.pixels == original.pixels);
                if ms == 3700 && name == "uhd481" {
                    assert!(sample.unwrap().0 < ms);
                    let mut seen = vec![];
                    for result in decoded.try_iter() {
                        let Some(Frame::Adjacent(at, img)) = result else { panic!() };
                        let Some(Frame::Pixels(reference)) = frame(&file, at, 0, threads, &stop, None,
                            None::<fn(u64, egui::ColorImage)>) else { panic!() };
                        assert!(reference.pixels == img.pixels);
                        seen.push(at);
                    }
                    assert_eq!(seen, [3400, 3500, 3600]);
                }
            }
        }
    }

    #[test]
    fn forward_boundaries_are_distinct_and_representable() {
        assert_eq!(forward_neighbor("1536 1/15360", 3300, 100), Some(3400));
        assert_eq!(forward_neighbor("1540 1/15360", 3300, 100), Some(3400));
        assert_eq!(forward_neighbor("1540 1/15360", 3300, 200), None);
        assert_eq!(forward_neighbor("1540 1/15361", 3300, 100), None);
        assert_eq!(forward_neighbor("6200 1/15360", 3300, 100), None);
        assert_eq!(forward_neighbor("-1 1/15360", 3300, 100), None);
    }

    #[test]
    #[ignore = "requires UHD and fractional timestamp fixtures and bundled ffmpeg"]
    fn progressive_seek_matches_exact_pixels_forward() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target");
        for name in ["uhd481/0.mp4", "offgrid494.mp4"] {
            let path = root.join(name);
            let file = MediaFile { fingerprint: Fingerprint::read(&path).unwrap(),
                parent: path.parent().unwrap().to_owned(), path, kind: MediaKind::Video };
            let stop = AtomicBool::new(false);
            let (sender, rx) = mpsc::channel();
            let plan = NeighborPlan { steps: [100, 200, 300],
                forward: Some(egui::Context::default()), sender };
            assert!(matches!(frame(&file, 3300, 0, "1", &stop, Some(plan),
                Some(|_, _: egui::ColorImage| {})), Some(Frame::Finished)));
            let mut seen = vec![];
            for result in rx.try_iter() {
                let Some(Frame::Adjacent(at, img)) = result else { panic!() };
                let Some(Frame::Pixels(reference)) = frame(&file, at, 0, "1", &stop, None,
                    None::<fn(u64, egui::ColorImage)>) else { panic!() };
                assert!(reference.pixels == img.pixels, "{name} {at}");
                seen.push(at);
            }
            println!("{name} exact matches {seen:?}");
            assert_eq!(seen, [3300, 3400, 3500, 3600]);
        }
    }

    #[test]
    fn neighbor_matches_first_crossing_with_integral_time_base() {
        let steps = [100, 200, 300];
        assert_eq!(crossed_neighbor("-1536 1/15360", 3700, steps), Some(3600));
        assert_eq!(crossed_neighbor("-1529 1/15360", 3700, steps), Some(3600));
        assert_eq!(crossed_neighbor("-1536 1/15361", 3700, steps), None);
        assert_eq!(crossed_neighbor("-300 1/1000", 100, steps), None);
        assert_eq!(crossed_neighbor("0 1/0", 100, steps), None);
        assert_eq!(crossed_neighbor("-400 1/1000", 900, steps), None);
        assert_eq!(crossed_neighbor("-1870 1/1000", 30000, [1900, 3700, 5600]), Some(28100));
        assert_eq!(crossed_neighbor("-1700 1/1000", 30000, [1900, 3700, 5600]), None);
    }

    #[test]
    fn neighbor_positions_follow_physical_pixel_spacing() {
        assert_eq!(neighbor_steps(3720, 4.), [100, 200, 300]);
        assert_eq!(neighbor_steps(2831750, 1865.), [1900, 3700, 5600]);
        assert_eq!(neighbor_steps(2831750, 932.5), [900, 1900, 2800]);
        assert_eq!(neighbor_steps(50, 1865.), [0, 0, 0]);
    }

    #[test]
    fn preview_parallelism_is_bounded_by_source_and_size() {
        assert_eq!(preview_threads(Some((1080, 1920)), false), "2");
        assert_eq!(preview_threads(Some((1920, 1080)), true), "1");
        assert_eq!(preview_threads(Some((3840, 2160)), false), "1");
        assert_eq!(preview_threads(None, false), "1");
    }

    #[test]
    fn preview_stays_above_seek_and_inside_small_windows() {
        for (w, h) in [(1920., 1080.), (320., 180.), (160., 110.)] {
            let screen = Rect::from_min_size(Pos2::ZERO, egui::vec2(w, h));
            let seek = Rect::from_min_size(egui::pos2(0., h - 30.), egui::vec2(w, 20.));
            for x in [0., w / 2., w] {
                let card = card_rect(screen, seek, x).unwrap();
                assert!(screen.contains_rect(card));
                assert!(card.bottom() < seek.top());
            }
        }
    }
}

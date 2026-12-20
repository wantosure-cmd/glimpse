//! All cache enumeration, validation and migration run off the render thread.
use super::*;
use crate::thumbnails::ThumbMeta;
use media_browser::{
    storage::{Storage, owned_cache, real_dir},
    ui_text as tr,
};
use std::{
    fs,
    io::{self, Write},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
};
type ResultT<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const MIB: u64 = 1048576;

#[derive(Default)]
struct Usage {
    png: u64,
    side: u64,
    index: u64,
    count: usize,
}
fn ordinary(p: &Path) -> bool {
    p.symlink_metadata().is_ok_and(|m| m.is_file())
}
fn key(p: &Path) -> bool {
    p.extension().is_some_and(|e| e == "png")
        && p.file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}
fn usage(dir: &Path) -> ResultT<Usage> {
    let mut u = Usage::default();
    if !dir.try_exists()? {
        return Ok(u);
    }
    if !real_dir(dir) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
    }
    for name in [
        "index.sqlite",
        "index.sqlite-wal",
        "index.sqlite-shm",
        "index.sqlite-journal",
    ] {
        if let Ok(m) = dir.join(name).symlink_metadata() {
            if m.is_file() {
                u.index += m.len();
            }
        }
    }
    let path = dir.join("thumbnails");
    if !path.try_exists()? {
        return Ok(u);
    }
    if !real_dir(&path) {
        return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
    }
    for item in fs::read_dir(path)? {
        let item = item?;
        let p = item.path();
        if let Ok(m) = item.metadata() {
            if !m.is_file() {
                continue;
            }
            if key(&p) {
                u.png += m.len();
                u.count += 1;
            } else if p.extension().is_some_and(|e| e == "json") && key(&p.with_extension("png")) {
                u.side += m.len();
            }
        }
    }
    Ok(u)
}
fn mib(n: u64) -> String {
    format!("{:.2} MiB", n as f64 / MIB as f64)
}
#[derive(Default)]
struct Progress {
    cancel: AtomicBool,
    done: AtomicUsize,
}
impl Progress {
    fn stopped(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}
#[derive(Default)]
struct Report {
    moved: usize,
    kept: usize,
    released: u64,
    rows: usize,
}
fn read_small(p: &Path, max: u64) -> ResultT<Vec<u8>> {
    let m = p.symlink_metadata()?;
    if !m.is_file() || m.len() > max {
        return Err(io::Error::from(io::ErrorKind::InvalidData).into());
    }
    Ok(fs::read(p)?)
}
// Never replace another writer's file. Publish a fully written file with a
// no-clobber link, leaving the source untouched on unsupported filesystems.
fn publish(p: &Path, data: &[u8]) -> ResultT<()> {
    if p.try_exists()? {
        return Ok(());
    }
    let tmp = p.with_extension(format!(
        "{}.{}.partial",
        p.extension().unwrap().to_string_lossy(),
        std::process::id()
    ));
    let mut f = fs::File::create_new(&tmp)?;
    let result = (|| -> io::Result<()> {
        f.write_all(data)?;
        drop(f);
        fs::hard_link(&tmp, p)
    })();
    let _ = fs::remove_file(tmp);
    result?;
    Ok(())
}
fn rgba(bytes: &[u8]) -> ResultT<image::RgbaImage> {
    let mut reader =
        image::ImageReader::with_format(io::Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(40 * MIB);
    reader.limits(limits);
    Ok(reader.decode()?.into_rgba8())
}
fn transfer(src: &Path, dest: &Path, left: &mut u64) -> ResultT<u64> {
    let meta = src.with_extension("json");
    let json = read_small(&meta, 16384)?;
    let m: ThumbMeta = serde_json::from_slice(&json)?;
    if m.width == 0 || m.height == 0 {
        return Err(io::Error::from(io::ErrorKind::InvalidData).into());
    }
    let original = read_small(src, 20 * MIB)?;
    let pixels = rgba(&original)?;
    let target = dest.join(src.file_name().unwrap());
    let side = target.with_extension("json");
    if target.try_exists()? != side.try_exists()? {
        return Ok(0);
    }
    if !target.try_exists()? {
        let mut encoded = Vec::new();
        crate::thumbnails::encode_thumbnail(&mut encoded, &pixels)?;
        let best = if encoded.len() < original.len() {
            &encoded
        } else {
            &original
        };
        if best.len() as u64 > *left {
            return Ok(0);
        }
        publish(&target, best)?;
        *left -= best.len() as u64;
        publish(&side, &json)?;
    }
    if read_small(&side, 16384)? != json
        || rgba(&read_small(&target, 20 * MIB)?)? != pixels
        || read_small(src, 20 * MIB)? != original
        || read_small(&meta, 16384)? != json
    {
        return Ok(0);
    }
    fs::remove_file(src)?;
    fs::remove_file(meta)?;
    Ok((original.len() + json.len()) as u64)
}

// Import only valid directory relationships and missing records. Never copy
// scan IDs, overwrite newer versions, or replace a live SQLite database.
fn import_index(src: &Path, dst: &Path, progress: &Progress) -> ResultT<usize> {
    use rusqlite::{Connection, OpenFlags, params};
    let old = src.join("index.sqlite");
    if !ordinary(&old) {
        return Ok(0);
    }
    let from = Connection::open_with_flags(old, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if from.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? != 1 {
        return Err(io::Error::from(io::ErrorKind::InvalidData).into());
    }
    let mut to =
        Connection::open_with_flags(dst.join("index.sqlite"), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    to.execute_batch("PRAGMA foreign_keys=ON; PRAGMA busy_timeout=1500;")?;
    let mut query=from.prepare("SELECT path,parent,kind,bytes,modified_ns,width,height,duration_ms FROM media WHERE kind IN ('image','video') AND bytes>=0")?;
    let mut cursor = query.query([])?;
    let mut count = 0;
    while !progress.stopped() {
        let tx = to.transaction()?;
        let mut end = false;
        {
            let mut dir = tx.prepare_cached(
                "INSERT OR IGNORE INTO directories(path,parent,display) VALUES(?1,?2,?3)",
            )?;
            let mut insert=tx.prepare_cached("INSERT OR IGNORE INTO media(path,parent,kind,bytes,modified_ns,width,height,duration_ms,seen_scan,revision)
             SELECT ?1,?2,?3,?4,?5,?6,?7,?8,0,1 WHERE EXISTS(SELECT 1 FROM directories WHERE path=?2 AND state='unknown')")?;
            for _ in 0..256 {
                let Some(r) = cursor.next()? else {
                    end = true;
                    break;
                };
                let path = r.get::<_, Vec<u8>>(0)?;
                let parent = r.get::<_, Vec<u8>>(1)?;
                let Ok(p) = path_from_blob(&path) else {
                    continue;
                };
                let Some(folder) = p.parent() else { continue };
                if p.components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
                    || !p.is_absolute()
                    || path_blob(folder) != parent
                    || p.starts_with(src)
                    || p.starts_with(dst)
                {
                    continue;
                }
                dir.execute(params![
                    &parent,
                    folder.parent().map(path_blob),
                    folder.to_string_lossy()
                ])?;
                count += insert.execute(params![
                    path,
                    parent,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<u32>>(5)?,
                    r.get::<_, Option<u32>>(6)?,
                    r.get::<_, Option<u64>>(7)?
                ])?;
            }
        }
        tx.commit()?;
        if end {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    Ok(count)
}
fn migrate(src: &Path, dst: &Path, budget: u64, progress: &Progress) -> ResultT<Report> {
    if !real_dir(src) || !owned_cache(dst) || fs::canonicalize(src)? == fs::canonicalize(dst)? {
        return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
    }
    let source = src.join("thumbnails");
    let dest = dst.join("thumbnails");
    let mut left = budget.saturating_sub(usage(dst)?.png);
    let mut report = Report::default();
    // Validate the old database before moving any thumbnail.
    report.rows = import_index(src, dst, progress)?;
    if source.try_exists()? {
        if !dest.try_exists()? {
            fs::create_dir(&dest)?;
        }
        if !real_dir(&source)
            || !real_dir(&dest)
            || fs::canonicalize(&source)? == fs::canonicalize(&dest)?
        {
            return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
        }
        let mut items = Vec::new();
        for item in fs::read_dir(&source)? {
            let item = item?;
            if progress.stopped() {
                return Ok(report);
            }
            if key(&item.path()) && item.file_type()?.is_file() {
                items.push((item.metadata()?.modified()?, item.path()));
            }
        }
        items.sort_unstable_by_key(|e| std::cmp::Reverse(e.0));
        for (_, p) in items {
            if progress.stopped() {
                break;
            }
            match transfer(&p, &dest, &mut left) {
                Ok(n) if n > 0 => {
                    report.released += n;
                    report.moved += 1;
                }
                _ => report.kept += 1,
            }
            progress.done.fetch_add(1, Ordering::Relaxed);
        }
    }
    Ok(report)
}
struct Summary {
    current: Usage,
    sources: Vec<(PathBuf, Usage)>,
    report: Option<Report>,
}
#[derive(Default)]
pub(super) struct Panel {
    rx: Option<mpsc::Receiver<ResultT<Summary>>>,
    summary: Option<Summary>,
    progress: Arc<Progress>,
    error: Option<String>,
    confirm: Option<PathBuf>,
    draft: Option<u64>,
    last_frame: Option<u64>,
}
impl Drop for Panel {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}
impl Panel {
    fn run(&mut self, s: &Storage, source: Option<PathBuf>, ctx: egui::Context) {
        if self.rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.progress = Arc::default();
        self.error = None;
        self.confirm = None;
        let progress = self.progress.clone();
        let target = s.cache.clone();
        let legacy = s.legacy.clone();
        let previous = s.previous.clone();
        let budget = s.limit_mib * MIB;
        std::thread::spawn(move || {
            let result = (|| -> ResultT<Summary> {
                let mut sources = Vec::new();
                let mut report = None;
                for p in [legacy.as_ref(), previous.as_ref()].into_iter().flatten() {
                    if !real_dir(p)
                        || (Some(p) != legacy.as_ref() && !owned_cache(p))
                        || fs::canonicalize(p)? == fs::canonicalize(&target)?
                    {
                        continue;
                    }
                    if source.as_ref() == Some(p) {
                        report = Some(migrate(p, &target, budget, &progress)?);
                    }
                    let u = usage(p)?;
                    if u.count > 0 || u.index > 0 {
                        sources.push((p.clone(), u));
                    }
                }
                Ok(Summary {
                    current: usage(&target)?,
                    sources,
                    report,
                })
            })();
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }
    pub fn show(&mut self, ui: &mut egui::Ui, s: &mut Storage, thumbs: &ThumbnailService) {
        let ctx = ui.ctx().clone();
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(Ok(summary)) => {
                    if summary.report.is_some() {
                        thumbs.set_budget(s.limit_mib * MIB, true);
                    }
                    self.summary = Some(summary);
                    self.rx = None;
                    self.last_frame = Some(ctx.cumulative_frame_nr());
                }
                Ok(Err(e)) => {
                    self.error = Some(e.to_string());
                    self.rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.error = Some(tr!(cache_fail).to_owned());
                    self.rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let frame = ctx.cumulative_frame_nr();
        if self
            .last_frame
            .replace(frame)
            .is_none_or(|last| frame > last + 1)
            && self.confirm.is_none()
            && self.rx.is_none()
        {
            self.run(s, None, ctx.clone());
        }
        let busy = self.rx.is_some();
        super::workspace_ui::section(ui, tr!(cache_usage), |ui| {
            if let Some(summary) = &self.summary {
                let u = &summary.current;
                let total = u.png + u.side + u.index;
                ui.horizontal_wrapped(|ui| {
                    ui.weak(tr!(cache_sum));
                    ui.label(egui::RichText::new(mib(total)).size(17.).strong());
                    if ui.add_enabled(!busy, egui::Button::new(tr!(cache_refresh))).clicked() {
                        self.run(s, None, ctx.clone());
                    }
                });
            } else if !busy && ui.button(tr!(cache_refresh)).clicked() {
                self.run(s, None, ctx.clone());
            }
            if let Some(summary) = &self.summary {
                let u = &summary.current;
                ui.add_space(4.);
                egui::Grid::new("cache-breakdown").spacing([18., 5.]).show(ui, |ui| {
                    ui.weak(tr!(cache_png));
                    ui.label(format!("{}  ({})", mib(u.png + u.side), u.count));
                    ui.end_row();
                    ui.weak(tr!(cache_db));
                    ui.label(mib(u.index));
                    ui.end_row();
                });
                ui.add_space(5.);
                ui.separator();
                ui.add_space(4.);
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(tr!(cache_limit));
                let draft = self.draft.get_or_insert(s.limit_mib);
                ui.add_enabled(
                    !busy,
                    egui::DragValue::new(draft)
                        .range(128..=65536)
                        .speed(64)
                        .suffix(" MiB"),
                );
                if ui
                    .add_enabled(
                        !busy && *draft != s.limit_mib,
                        egui::Button::new(tr!(cache_apply)),
                    )
                    .clicked()
                {
                    match s.set_limit(*draft) {
                        Ok(()) => {
                            thumbs.set_budget(s.limit_mib * MIB, true);
                            self.error = None;
                        }
                        Err(e) => self.error = Some(e.to_string()),
                    }
                }
            });
            if let Some(summary) = &self.summary {
                let ratio = summary.current.png as f32 / (s.limit_mib * MIB) as f32;
                ui.add(egui::ProgressBar::new(ratio).desired_height(5.).fill(ui.visuals().selection.stroke.color));
            }
            ui.small(tr!(cache_cap_hint));
        });
        let mut start = None;
        if let Some(summary) = &self.summary {
            if !busy {
                if let Some(r) = &summary.report {
                    ui.label(format!(
                        "{} {}   ·   {} {}   ·   {} {}   ·   {} {}",
                        tr!(cache_moved),
                        r.moved,
                        tr!(cache_skipped),
                        r.kept,
                        tr!(cache_freed),
                        mib(r.released),
                        tr!(cache_rows),
                        r.rows
                    ));
                }
                for (src, u) in &summary.sources {
                    let header = format!("{}   ·   {}   ·   {} {}", tr!(cache_old),
                        mib(u.png + u.side + u.index), tr!(cache_png), u.count);
                    ui.add_space(8.);
                    egui::CollapsingHeader::new(header).id_salt(src).show(ui, |ui| {
                        let path=src.to_string_lossy();
                        ui.add(egui::Label::new(egui::RichText::new(path.as_ref()).weak()).truncate()).on_hover_text(path.as_ref());
                        if self.confirm.as_ref() == Some(src) {
                            ui.label(tr!(cache_warning));
                            ui.horizontal_wrapped(|ui| {
                                if ui.button(tr!(cache_yes)).clicked() {
                                    start = Some(src.clone());
                                }
                                if ui.button(tr!(cache_abort)).clicked() {
                                    self.confirm = None;
                                }
                            });
                        } else if ui
                            .add_enabled(!s.pending, egui::Button::new(tr!(cache_move)))
                            .clicked()
                        {
                            self.confirm = Some(src.clone());
                        }
                    });
                }
            }
        }
        if let Some(src) = start {
            self.run(s, Some(src), ctx.clone());
        }
        if busy {
            ctx.request_repaint_after(Duration::from_millis(250));
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!(
                    "{} {}",
                    tr!(cache_scanning),
                    self.progress.done.load(Ordering::Relaxed)
                ));
                if ui.button(tr!(cache_abort)).clicked() {
                    self.progress.cancel.store(true, Ordering::Relaxed);
                }
            });
        }
        if let Some(e) = &self.error {
            ui.colored_label(super::modern_ui::WARNING, e);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use media_browser::index::Repository;
    fn fixture() -> (PathBuf, PathBuf) {
        let base = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!(
                "cache76-owned-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        let src = base.join("legacy");
        let dst = base.join("GlimpseCache");
        fs::create_dir_all(src.join("thumbnails")).unwrap();
        fs::create_dir(&dst).unwrap();
        fs::write(dst.join(".glimpse-cache"), b"Glimpse cache v1\n").unwrap();
        (src, dst)
    }
    #[test]
    fn exact_png_roundtrip_including_hidden_rgb() {
        for alpha in [255, 0, 127] {
            let mut pixels = image::RgbaImage::from_fn(117, 63, |x, y| {
                image::Rgba([x as u8, y as u8, 173, 255])
            });
            pixels.get_pixel_mut(8, 6)[3] = alpha;
            let mut bytes = vec![];
            crate::thumbnails::encode_thumbnail(&mut bytes, &pixels).unwrap();
            assert_eq!(bytes[25], if alpha == 255 { 2 } else { 6 });
            assert_eq!(rgba(&bytes).unwrap(), pixels);
        }
    }
    #[test]
    fn move_checked_pairs_only_and_keep_conflicts_and_unrelated_files() {
        let (src, dst) = fixture();
        let old = src.join("thumbnails");
        let new = dst.join("thumbnails");
        let file = old.join(format!("{:064x}.png", 77));
        let side = file.with_extension("json");
        let pixels = image::RgbaImage::from_pixel(180, 91, image::Rgba([12, 34, 45, 255]));
        pixels.save(&file).unwrap();
        fs::write(&side, br#"{"width":180,"height":91,"duration_ms":null}"#).unwrap();
        fs::write(old.join("private.png"), b"keep").unwrap();
        let progress = Progress::default();
        assert_eq!(migrate(&src, &dst, 0, &progress).unwrap().kept, 1);
        assert!(file.exists() && side.exists());
        progress.cancel.store(true, Ordering::Relaxed);
        assert_eq!(migrate(&src, &dst, MIB, &progress).unwrap().moved, 0);
        progress.cancel.store(false, Ordering::Relaxed);
        assert_eq!(migrate(&src, &dst, MIB, &progress).unwrap().moved, 1);
        assert!(!file.exists() && !side.exists());
        let target = new.join(file.file_name().unwrap());
        assert_eq!(image::open(&target).unwrap().into_rgba8(), pixels);
        assert_eq!(usage(&dst).unwrap().png, target.metadata().unwrap().len());
        assert_eq!(usage(&dst).unwrap().count, 1);
        assert!(usage(&dst).unwrap().side > 0);
        fs::copy(target.with_extension("json"), &side).unwrap();
        image::RgbaImage::new(3, 7).save(&file).unwrap();
        assert_eq!(migrate(&src, &dst, MIB, &progress).unwrap().kept, 1);
        assert!(file.exists() && side.exists());
        assert_eq!(fs::read(old.join("private.png")).unwrap(), b"keep");
        assert!(migrate(&dst, &dst, MIB, &progress).is_err());
    }
    #[test]
    fn index_is_additive_and_idempotent() {
        let (src, dst) = fixture();
        for p in [&src, &dst] {
            drop(Repository::open(&p.join("index.sqlite")).unwrap());
        }
        let db = rusqlite::Connection::open(src.join("index.sqlite")).unwrap();
        let dir = src.parent().unwrap().join("samples");
        db.execute(
            "INSERT INTO directories(path,display) VALUES(?1,'generated')",
            [path_blob(&dir)],
        )
        .unwrap();
        db.execute("INSERT INTO media(path,parent,kind,bytes,modified_ns,seen_scan,revision) VALUES(?1,?2,'image',10,1,1,1)",[path_blob(&dir.join("pic.png")),path_blob(&dir)]).unwrap();
        let progress = Progress::default();
        assert_eq!(import_index(&src, &dst, &progress).unwrap(), 1);
        assert_eq!(import_index(&src, &dst, &progress).unwrap(), 0);
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM media", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert!(usage(&dst).unwrap().index > 0);
    }
}

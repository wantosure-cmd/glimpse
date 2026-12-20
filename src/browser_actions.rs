use super::*;
use media_browser::{shortcuts::VideoShortcut, ui_text as tr};
use std::sync::mpsc::{Receiver, TryRecvError};

enum ResultView {
    Copied,
    Message(String),
    Renamed(PathBuf, PathBuf),
    Closed,
}
enum Dialog {
    Rename(MediaFile, String, bool),
    Message(String),
}
pub(super) enum Change {
    Key(VideoShortcut),
    Delay(usize, i32),
}

#[derive(Default)]
pub(super) struct State {
    pub delay: [i32; 2],
    pub pending: Option<Change>,
    dialog: Option<Dialog>,
    notice: Option<Instant>,
    worker: Option<Receiver<Result<ResultView, String>>>,
}
impl State {
    pub fn modal(&self) -> bool {
        self.dialog.is_some() || self.worker.is_some()
    }
    fn start(
        &mut self,
        ctx: &egui::Context,
        task: impl FnOnce() -> Result<ResultView, String> + Send + 'static,
    ) {
        if self.worker.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        self.worker = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(task());
            ctx.request_repaint();
        });
    }
}
fn verify(file: &MediaFile) -> Result<(), String> {
    if Fingerprint::read(&file.path)? != file.fingerprint {
        return Err(tr!(item_changed).into());
    }
    Ok(())
}
fn new_path(path: &Path, stem: &str) -> Result<PathBuf, String> {
    let head = stem
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    if stem.is_empty()
        || stem.ends_with(['.', ' '])
        || stem
            .chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
        || matches!(
            head.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        || ["LPT", "COM"].iter().any(|p| {
            head.strip_prefix(p)
                .is_some_and(|v| v.chars().count() == 1 && "0123456789¹²³".contains(v))
        })
    {
        return Err(tr!(rename_invalid).into());
    }
    let mut name = std::ffi::OsString::from(stem);
    if let Some(ext) = path.extension() {
        name.push(".");
        name.push(ext);
    }
    Ok(path.with_file_name(name))
}
fn rename(file: MediaFile, to: PathBuf) -> Result<ResultView, String> {
    if file.path == to {
        return Ok(ResultView::Closed);
    }
    if to.try_exists().map_err(|e| e.to_string())? {
        return Err(tr!(file_exists).into());
    }
    verify(&file)?;
    // Windows rename() replaces an existing file. MoveFileW fails on collision,
    // including a file created between the check above and this call.
    #[cfg(windows)]
    {
        use windows::{Win32::Storage::FileSystem::MoveFileW, core::HSTRING};
        unsafe {
            MoveFileW(
                &HSTRING::from(file.path.as_os_str()),
                &HSTRING::from(to.as_os_str()),
            )
        }
        .map_err(|e| e.to_string())?;
        Ok(ResultView::Renamed(file.path, to))
    }
    #[cfg(not(windows))]
    {
        Err(tr!(action_failed).into())
    }
}
fn pixels(file: &MediaFile) -> Result<arboard::ImageData<'static>, String> {
    verify(file)?;
    // A deliberate full-resolution copy must not inherit the thumbnail limits.
    let rgba = crate::thumbnails::decode_clipboard_image(&file.path)?;
    verify(file)?;
    Ok(arboard::ImageData {
        width: rgba.width() as usize,
        height: rgba.height() as usize,
        bytes: rgba.into_raw().into(),
    })
}

#[cfg(windows)]
fn shell(file: &MediaFile, open: bool, lines: &mut Vec<String>) -> Result<(), String> {
    use windows::{
        Win32::{Storage::EnhancedStorage::*, System::Com::*, UI::Shell::*},
        core::HSTRING,
    };
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    verify(file)?;
    let path = HSTRING::from(display_path(&file.path));
    // Dedicated STA. The shell item and strings are released before CoUninitialize.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED)
            .ok()
            .map_err(|e| e.to_string())?;
        let _apt = Apartment;
        if open {
            let info = OPENASINFO {
                pcszFile: windows::core::PCWSTR(path.as_ptr()),
                oaifInFlags: OAIF_EXEC,
                ..Default::default()
            };
            return match SHOpenWithDialog(None, &info) {
                Ok(()) => Ok(()),
                Err(e) if e.code().0 as u32 == 0x800704c7 => Ok(()),
                Err(e) => Err(e.to_string()),
            };
        }
        let item: IShellItem2 =
            SHCreateItemFromParsingName(&path, None).map_err(|e| e.to_string())?;
        let mut camera = Vec::new();
        for key in [PKEY_Photo_CameraManufacturer, PKEY_Photo_CameraModel] {
            if let Ok(s) = item.GetString(&key) {
                if let Ok(v) = s.to_string() {
                    if !v.is_empty() {
                        camera.push(v);
                    }
                }
                CoTaskMemFree(Some(s.0.cast()));
            }
        }
        if !camera.is_empty() {
            lines.push(format!("{}    {}", tr!(camera_label), camera.join(" ")));
        }
        for (key, label) in [
            (PKEY_Photo_DateTaken, tr!(taken_at)),
            (PKEY_DateModified, tr!(changed_at)),
        ] {
            if let Ok(t) = item.GetFileTime(&key) {
                let mut local = Default::default();
                let mut st = Default::default();
                if (t.dwHighDateTime != 0 || t.dwLowDateTime != 0)
                    && windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime(&t, &mut local)
                        .is_ok()
                    && windows::Win32::System::Time::FileTimeToSystemTime(&local, &mut st).is_ok()
                {
                    lines.push(format!(
                        "{label}    {:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
                    ));
                }
            }
        }
        if let Ok(iso) = item.GetUInt32(&PKEY_Photo_ISOSpeed) {
            if iso > 0 {
                lines.push(format!("ISO    {iso}"));
            }
        }
    }
    Ok(())
}
#[cfg(not(windows))]
fn shell(_: &MediaFile, _: bool, _: &mut Vec<String>) -> Result<(), String> {
    Err(tr!(action_failed).into())
}

fn details(r: MediaRecord) -> Result<ResultView, String> {
    let file = &r.file;
    verify(file)?;
    let ext = file
        .path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_uppercase();
    let mut data = vec![
        tr!(picture_info).to_owned(),
        format!("{}    {}", tr!(file_path_label), display_path(&file.path)),
        format!("{}    {ext}", tr!(file_type_label)),
        format!(
            "{}    {:.2} MiB ({} B)",
            tr!(file_bytes),
            file.fingerprint.bytes as f64 / 1048576.,
            file.fingerprint.bytes
        ),
    ];
    if let Some((w, h)) = r.width.zip(r.height).or_else(|| {
        crate::thumbnails::probe_still_meta(&file.path)
            .ok()
            .map(|m| (m.width, m.height))
    }) {
        data.push(format!("{}    {w} × {h}", tr!(file_pixels)));
    }
    let _ = shell(file, false, &mut data);
    if !data
        .iter()
        .any(|s| s.starts_with(tr!(camera_label)) || s.starts_with(tr!(taken_at)))
    {
        data.push(tr!(no_exif).into());
    }
    verify(file)?;
    Ok(ResultView::Message(data.join("\n")))
}
impl Browser {
    pub(super) fn rename_current(&mut self) {
        let id = self.detail.as_ref().map(|v| v.id).or_else(|| {
            if self.selection.len() == 1 {
                self.selection.iter().next().copied()
            } else {
                None
            }
        });
        let file = id.and_then(|id| {
            let p = self.prepared.as_ref()?;
            Some(p.snapshot.files[*p.lookup.get(&id)?].file.clone())
        });
        if let Some(file) = file {
            self.rename_dialog(&file)
        } else {
            self.actions.dialog = Some(Dialog::Message(tr!(one_item).into()))
        }
    }
    fn rename_dialog(&mut self, file: &MediaFile) {
        if self.trash_operation.is_some()
            || self.pending_trash.is_some()
            || self.rotation.is_some()
            || self.features.cleanup_blocks_input()
        {
            self.actions.dialog = Some(Dialog::Message(tr!(rename_block).into()));
            return;
        }
        let Some(stem) = file.path.file_stem().and_then(|s| s.to_str()) else {
            self.actions.dialog = Some(Dialog::Message(tr!(rename_invalid).into()));
            return;
        };
        self.actions.dialog = Some(Dialog::Rename(file.clone(), stem.into(), true));
    }
    pub(super) fn rotation_label(&self, cw: bool, single: Option<MediaId>) -> String {
        let label = if cw {
            tr!(msg_bf663a9d7f0c)
        } else {
            tr!(msg_391cbaf3d139)
        };
        if single.is_some() || self.selection.len() < 2 {
            return label.into();
        }
        let n = self.prepared.as_ref().map_or(0, |p| {
            self.selection.iter()
                .filter(|id| {
                    p.position(**id).is_some()
                        && p.lookup
                            .get(id)
                            .is_some_and(|i| p.snapshot.files[*i].file.kind == MediaKind::Image)
                })
                .count()
        });
        format!("{label} · {n} {}", tr!(rotate_count))
    }
    pub(super) fn file_menu(&mut self, ui: &mut egui::Ui, r: &MediaRecord) {
        if r.file.kind == MediaKind::Image {
            if ui.add(modern_ui::MenuAction::new(tr!(copy_pixels)).icon(icons::Glyph::Photo)).clicked() {
                let f = r.file.clone();
                self.actions.start(&self.ctx, move || {
                    let image = pixels(&f)?;
                    arboard::Clipboard::new()
                        .and_then(|mut c| c.set_image(image))
                        .map_err(|e| e.to_string())?;
                    Ok(ResultView::Copied)
                });
                ui.close();
            }
            if ui.add(modern_ui::MenuAction::new(tr!(picture_info)).icon(icons::Glyph::Sidebar)).clicked() {
                let r = r.clone();
                self.actions.start(&self.ctx, move || details(r));
                ui.close();
            }
        }
        ui.menu_button(tr!(file_options), |ui| {
            if ui.add(modern_ui::MenuAction::new(tr!(rename_item)).icon(icons::Glyph::Keyboard).key("F2")).clicked() {
                self.rename_dialog(&r.file);
                ui.close_kind(egui::UiKind::Menu);
            }
            if ui.add(modern_ui::MenuAction::new(tr!(open_using)).icon(icons::Glyph::Restore)).clicked() {
                let f = r.file.clone();
                self.actions.start(&self.ctx, move || {
                    shell(&f, true, &mut Vec::new())?;
                    Ok(ResultView::Closed)
                });
                ui.close_kind(egui::UiKind::Menu);
            }
        });
    }
    pub(super) fn file_dialogs(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.actions.worker {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => {
                    if ctx.input(|i| i.viewport().close_requested()) {
                        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    }
                    egui::Modal::new(egui::Id::unique("working-file")).show(ctx, |ui| {
                        ui.spinner();
                        ui.label(tr!(busy_action));
                    });
                    return;
                }
                result => {
                    self.actions.worker = None;
                    match result.unwrap_or_else(|_| Err(tr!(action_failed).into())) {
                        Ok(ResultView::Closed) => {}
                        Ok(ResultView::Copied) => {
                            self.status = tr!(copied_pixels).into();
                            self.actions.notice = Some(Instant::now());
                        }
                        Ok(ResultView::Message(m)) | Err(m) => {
                            self.actions.dialog = Some(Dialog::Message(m))
                        }
                        Ok(ResultView::Renamed(old, new)) => {
                            if self.features.favorites.paths.contains(&old) {
                                let mut next = (*self.features.favorites).clone();
                                next.paths.remove(&old);
                                next.paths.insert(new);
                                match next.save(&self.data_dir.join("favorites.json")) {
                                    Ok(()) => self.features.favorites = Arc::new(next),
                                    Err(e) => self.actions.dialog = Some(Dialog::Message(e)),
                                }
                            }
                            if self.detail.is_some() {
                                self.close_detail();
                            }
                            self.refresh_in_place();
                        }
                    }
                }
            }
        }
        if let Some(t) = self.actions.notice {
            let life = Duration::from_millis(1400);
            if t.elapsed() < life {
                let painter = ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Tooltip,
                    egui::Id::unique("clipboard-toast"),
                ));
                let origin = ctx.content_rect().center_top() + egui::vec2(0., 66.);
                painter.rect_filled(
                    Rect::from_center_size(origin, egui::vec2(176., 30.)),
                    6.,
                    modern_ui::RAISED,
                );
                painter.text(
                    origin,
                    egui::Align2::CENTER_CENTER,
                    tr!(copied_pixels),
                    egui::FontId::proportional(13.),
                    modern_ui::TEXT,
                );
                ctx.request_repaint_after(life.saturating_sub(t.elapsed()));
            } else {
                self.actions.notice = None;
            }
        }
        let Some(mut dialog) = self.actions.dialog.take() else {
            return;
        };
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("browser-file")).show(ctx, |ui| {
            ui.set_max_width(440_f32.min(ctx.content_rect().width() - 48.).max(100.));
            match &mut dialog {
                Dialog::Message(m) => {
                    egui::ScrollArea::vertical()
                        .max_height(ctx.content_rect().height() * 0.65)
                        .show(ui, |ui| {
                            ui.add(egui::Label::new(m.as_str()).wrap().selectable(true));
                        });
                    close = ui.button(tr!(done_action)).clicked();
                }
                Dialog::Rename(f, s, focus) => {
                    ui.heading(tr!(rename_item));
                    ui.label(f.path.file_name().unwrap_or_default().to_string_lossy());
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let response = ui.text_edit_singleline(s);
                    if *focus {
                        response.request_focus();
                        *focus = false;
                        if let Some(mut state) = egui::TextEdit::load_state(ctx, response.id) {
                            use egui::text::{CCursor, CCursorRange};
                            state.cursor.set_char_range(Some(CCursorRange::two(
                                CCursor::new(0),
                                CCursor::new(s.chars().count()),
                            )));
                            state.store(ctx, response.id);
                        }
                    }
                    let target = new_path(&f.path, s);
                    if let Err(e) = &target {
                        ui.label(e);
                    }
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(target.is_ok(), egui::Button::new(tr!(done_action)))
                            .clicked()
                            || (enter && response.lost_focus())
                        {
                            if let Ok(to) = target {
                                let f = f.clone();
                                self.actions.start(ctx, move || rename(f, to));
                                close = true;
                            }
                        }
                        close |= ui.button(tr!(cancel_action)).clicked();
                    });
                }
            }
        });
        if !close && !modal.should_close() {
            self.actions.dialog = Some(dialog);
        }
    }
    pub(super) fn play_options(&mut self, ui: &mut egui::Ui) {
        ui.menu_button(tr!(play_tools), |ui| self.play_fields(ui));
        self.apply_options();
    }
    pub(super) fn play_fields(&mut self, ui: &mut egui::Ui) {
        ui.set_width(248.);
        ui.style_mut().override_font_id = Some(egui::FontId::proportional(12.));
        ui.spacing_mut().interact_size.y = 22.;
        ui.spacing_mut().item_spacing = egui::vec2(5., 4.);
        ui.spacing_mut().button_padding = egui::vec2(5., 2.);
        ui.spacing_mut().slider_width = 184.;
        ui.horizontal(|ui| {
            ui.label(tr!(speed_label));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.weak("Ctrl+↑/↓   ·   R  1×");
            });
        });
        let mut speed = self.playback_speed;
        if ui
            .add(
                modern_ui::QuietSlider(egui::Slider::new(&mut speed, 0.25..=4.)
                    .step_by(0.25)
                    .suffix("×")) ,
            )
            .changed()
        {
            self.actions.pending = Some(Change::Key(VideoShortcut::Speed(
                speed - self.playback_speed,
            )));
        }
        ui.horizontal_wrapped(|ui| {
            for rate in [0.5, 1., 1.25, 1.5, 2.] {
                if ui
                    .add_sized([44., 22.], egui::Button::selectable(self.playback_speed == rate, format!("{rate}×")))
                    .clicked()
                {
                    self.actions.pending = Some(Change::Key(VideoShortcut::Speed(
                        rate - self.playback_speed,
                    )));
                }
            }
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(media_browser::ui_format!(msg_f1c807b2b743, self.volume));
            if ui.button("100%").clicked() {
                self.actions.pending = Some(Change::Key(VideoShortcut::Volume(100. - self.volume)));
            }
        });
        if ui.add(modern_ui::MenuAction::new(tr!(frame_next)).icon(icons::Glyph::Play).key("F")).clicked() {
            self.actions.pending = Some(Change::Key(VideoShortcut::Frame));
            ui.close();
        }
        ui.separator();
        for (i, label) in [tr!(sub_sync), tr!(audio_sync)].into_iter().enumerate() {
            ui.horizontal(|ui| {
                ui.add_sized([76., 22.], egui::Label::new(label).halign(egui::Align::Min));
                let mut value = self.actions.delay[i];
                let old = value;
                if ui.button("−").clicked() {
                    value -= 50;
                }
                ui.add_sized([68., 22.],
                    egui::DragValue::new(&mut value)
                        .speed(10)
                        .suffix(" ms")
                        .range(-60000..=60000),
                );
                if ui.button("+").clicked() {
                    value += 50;
                }
                if ui.button(tr!(reset_sync)).clicked() {
                    value = 0;
                }
                if value != old {
                    self.actions.pending = Some(Change::Delay(i, value.clamp(-60000, 60000)));
                }
            });
        }
        ui.weak(tr!(sync_hint));
    }
    pub(super) fn apply_options(&mut self) {
        match self.actions.pending.take() {
            Some(Change::Key(key)) => self.video_shortcut(key),
            Some(Change::Delay(i, value)) => {
                if let Some(p) = &self.player {
                    let p = p.lock().unwrap();
                    if p.ready() {
                        match p.set(
                            ["sub-delay", "audio-delay"][i],
                            &format!("{:.3}", value as f64 / 1000.),
                        ) {
                            Ok(()) => self.actions.delay[i] = value,
                            Err(e) => self.status = e,
                        }
                    }
                }
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(name: &str) -> MediaFile {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        let parent = root.join(format!(
            "actions-owned-{}-{}-{}",
            std::process::id(),
            name,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&parent).unwrap();
        assert_eq!(
            parent.canonicalize().unwrap().parent(),
            Some(root.canonicalize().unwrap().as_path())
        );
        let path = parent.join("sample.png");
        image::RgbaImage::from_pixel(20, 10, image::Rgba([32, 64, 96, 128]))
            .save(&path)
            .unwrap();
        MediaFile {
            fingerprint: Fingerprint::read(&path).unwrap(),
            parent,
            path,
            kind: MediaKind::Image,
        }
    }
    #[test]
    fn rename_only_changes_stem() {
        let p = Path::new("images/a.b.PNG");
        for bad in [
            "", "..", "a/hi", r"..\a", "c:foo", "NUL", "com2.jpg", "a.", "a ", "?", "LPT¹",
        ] {
            assert!(new_path(p, bad).is_err(), "{bad}");
        }
        assert_eq!(new_path(p, "a.b").unwrap(), p);
    }
    #[cfg(windows)]
    #[test]
    fn rename_preserves_existing_files_and_rejects_stale_source() {
        let mut f = sample("rename");
        let to = new_path(&f.path, "second").unwrap();
        std::fs::write(&to, b"keep").unwrap();
        assert!(rename(f.clone(), to.clone()).is_err());
        assert_eq!(std::fs::read(to).unwrap(), b"keep");
        let to = new_path(&f.path, "final").unwrap();
        let src = f.path.clone();
        let bytes = std::fs::read(&src).unwrap();
        f.fingerprint.bytes += 1;
        assert!(rename(f.clone(), to.clone()).is_err());
        assert!(!to.exists());
        f.fingerprint.bytes -= 1;
        assert!(matches!(rename(f, to.clone()), Ok(ResultView::Renamed(..))));
        assert!(!src.exists());
        assert_eq!(std::fs::read(to).unwrap(), bytes);
    }
    #[test]
    #[ignore = "Generates full-resolution fixtures and allocates a large clipboard payload"]
    fn full_size_clipboard_large_images() {
        use std::io::Write;
        for (width, height) in [(8000u32, 6000u32), (20000, 3400)] {
            let mut f = sample("large-copy");
            f.path = f.parent.join("large.png");
            let file = std::fs::File::create_new(&f.path).unwrap();
            let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_compression(png::Compression::Balanced);
            encoder.set_filter(png::Filter::NoFilter);
            let mut writer = encoder.write_header().unwrap();
            let mut rows = writer.stream_writer().unwrap();
            let mut line = [37u8, 85, 171, 201].repeat(width as usize);
            for y in 0..height {
                line[0] = (y % 251) as u8;
                rows.write_all(&line).unwrap();
            }
            rows.finish().unwrap();
            writer.finish().unwrap();
            f.fingerprint = Fingerprint::read(&f.path).unwrap();
            let start = Instant::now();
            let payload = pixels(&f).unwrap();
            assert_eq!(
                (payload.width, payload.height),
                (width as usize, height as usize)
            );
            assert_eq!(payload.bytes.len(), width as usize * height as usize * 4);
            for (y, row) in payload.bytes.chunks_exact(line.len()).enumerate() {
                line[0] = (y % 251) as u8;
                assert_eq!(row, line.as_slice(), "row {y}");
            }
            println!(
                "full-resolution {width}x{height}: {} bytes, verified in {:?}",
                payload.bytes.len(),
                start.elapsed()
            );
            if width > 16384 {
                assert!(crate::thumbnails::decode_still(&f.path).is_err());
            }
        }
    }
    #[test]
    fn full_image_clipboard_payload_and_info() {
        let mut file = sample("pixels");
        let data = pixels(&file).unwrap();
        assert_eq!((data.width, data.height), (20, 10));
        assert_eq!(data.bytes.as_ref(), [32, 64, 96, 128].repeat(200));
        let r = MediaRecord {
            id: 1,
            file: file.clone(),
            width: None,
            height: None,
            duration_ms: None,
            revision: 1,
            error: None,
        };
        let ResultView::Message(info) = details(r).unwrap() else {
            panic!()
        };
        assert!(info.contains("20 × 10") && info.contains("sample.png"));
        file.fingerprint.bytes += 1;
        assert!(pixels(&file).is_err());
    }
}

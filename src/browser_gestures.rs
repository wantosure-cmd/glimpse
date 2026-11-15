//! Primary-button gestures. Controls, selection and zoomed-photo panning win.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) enum GestureAction { None, Back, Maximize, Previous, Next, PreviousFolder, NextFolder }
impl GestureAction {
    fn label(self) -> &'static str {
        match self {
            Self::None => media_browser::ui_text!(gesture_60bf0740c202),
            Self::Back => media_browser::ui_text!(gesture_e9d5ca6c1406),
            Self::Maximize => media_browser::ui_text!(gesture_9949b1fb5f67),
            Self::Previous => media_browser::ui_text!(gesture_b88f02974ea0),
            Self::Next => media_browser::ui_text!(gesture_f8baad25a051),
            Self::PreviousFolder => media_browser::ui_text!(gesture_e7b8a9655668),
            Self::NextFolder => media_browser::ui_text!(gesture_8b4863f9a2c6),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct GesturePreferences {
    pub enabled: bool,
    pub distance: f32,
    pub videos_only: bool,
    // Up, down, left, right. Separate contexts prevent ambiguous bindings.
    pub detail: [GestureAction; 4],
    pub list: [GestureAction; 4],
}
impl Default for GesturePreferences {
    fn default() -> Self {
        use GestureAction::*;
        Self { enabled: true, distance: 64., videos_only: false,
            detail: [Maximize, Back, Next, Previous],
            list: [NextFolder, PreviousFolder, None, None] }
    }
}
#[derive(Default)]
pub(super) struct GestureState {
    pub(super) start: Option<(Pos2, Option<MediaId>, u64)>,
    pub hint: Option<(String, Instant)>,
}
fn direction(delta: Vec2, distance: f32) -> Option<usize> {
    let distance = if distance.is_finite() { distance.clamp(32., 160.) } else {64.};
    let x = delta.x.abs(); let y = delta.y.abs();
    if x.max(y) < distance || x.max(y) < x.min(y) * 1.35 { return None; }
    Some(if x > y { if delta.x < 0. {2} else {3} } else if delta.y < 0. {0} else {1})
}
impl Browser {
    pub(super) fn gesture_settings(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.strong(media_browser::ui_text!(gesture_cb4c2831c141));
        ui.checkbox(&mut self.gestures.enabled, media_browser::ui_text!(gesture_3c38994f5fd5));
        ui.add_enabled_ui(self.gestures.enabled, |ui| {
            ui.add(egui::Slider::new(&mut self.gestures.distance, 32. ..=160.)
                .text(media_browser::ui_text!(gesture_2930bc467416)).suffix(" pt"));
            ui.checkbox(&mut self.gestures.videos_only, media_browser::ui_text!(gesture_bcdfea06ecf3));
            for (scope, bindings, choices) in [
                (media_browser::ui_text!(gesture_7c4b19e5f339), &mut self.gestures.detail,
                    &[GestureAction::None, GestureAction::Back, GestureAction::Maximize, GestureAction::Previous, GestureAction::Next][..]),
                (media_browser::ui_text!(gesture_c0fb6bf4415b), &mut self.gestures.list,
                    &[GestureAction::None, GestureAction::PreviousFolder, GestureAction::NextFolder][..]),
            ] {
                ui.label(scope);
                for (i, name) in [media_browser::ui_text!(gesture_5c4cbd59c72b), media_browser::ui_text!(gesture_d03f5f188626), media_browser::ui_text!(gesture_9edadb10295a), media_browser::ui_text!(gesture_6305f3143e6d)].into_iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(name);
                        egui::ComboBox::from_id_salt(("gesture",scope,i)).selected_text(bindings[i].label()).show_ui(ui, |ui| {
                            for &action in choices { ui.selectable_value(&mut bindings[i], action, action.label()); }
                        });
                    });
                }
            }
        });
        ui.weak(media_browser::ui_text!(gesture_cc506a0e1d88));
        if ui.button(media_browser::ui_text!(gesture_b4142b2598c6)).clicked() { self.gestures=Default::default(); }
    }
    pub(super) fn gesture_tick(&mut self, ctx: &egui::Context) {
        let (pressed, released, down, pos, focused, modifiers) = ctx.input(|i| (i.pointer.primary_pressed(),
            i.pointer.button_released(egui::PointerButton::Primary), i.pointer.primary_down(),
            i.pointer.interact_pos(), i.focused, i.modifiers));
        let current = self.detail.as_ref().map(|v|v.id);
        let blocked = !self.gestures.enabled || !focused || self.workspace.is_open()
            || egui::Popup::is_any_open(ctx) || self.features.cleanup_blocks_input()
            || self.rotation.is_some() || self.rotation_message.is_some() || self.permanent_prompt.is_some()
            || !self.trash_failures.is_empty() || self.trash_releasing() || ctx.text_edit_focused()
            || self.features.dragging || (current.is_none() && (!self.selection.is_empty() || !self.selected_folders.is_empty()))
            || self.detail.as_ref().is_some_and(|v| (v.zoom-1.).abs()>0.01)
            || modifiers.ctrl || modifiers.shift || modifiers.alt || modifiers.command;
        if blocked { self.gesture_state.start=None; }
        else {
            if pressed {
                self.gesture_state.hint=None;
                self.gesture_state.start=pos.filter(|p| {
                    let bounds=if current.is_some() {self.detail_layout.canvas} else {self.list_viewport};
                    bounds.is_some_and(|r|r.contains(*p))
                        && !self.control_regions.iter().any(|r|r.contains(*p))
                        && !self.preview_controls_rect.is_some_and(|r|r.contains(*p))
                        && !self.sidebar_overlay_rect.is_some_and(|r|r.contains(*p))
                }).map(|p|(p,current,self.generation));
            }
            if let Some((start, origin, generation)) = self.gesture_state.start {
                if origin!=current || generation!=self.generation || pos.is_none() {
                    self.gesture_state.start=None;
                } else if let Some(pos)=pos {
                    if let Some(dir)=direction(pos-start,self.gestures.distance) {
                        let action=if current.is_some() {self.gestures.detail[dir]} else {self.gestures.list[dir]};
                        let available=self.gesture_available(action);
                        let label=format!("{}  {}{}", ["↑","↓","←","→"][dir],action.label(),if available {""} else {media_browser::ui_text!(gesture_4de03bc73368)});
                        self.gesture_state.hint=Some((label,Instant::now()));
                        if released && available { self.gesture_action(action); }
                    } else if down { self.gesture_state.hint=None; }
                    if released || !down {self.gesture_state.start=None;}
                }
            }
        }
        if self.gesture_state.start.is_none() && down {self.gesture_state.hint=None;}
        if let Some((label, at))=&self.gesture_state.hint {
            if at.elapsed()<Duration::from_millis(650) {
                // Painter-only overlay never steals the release or becomes a control.
                let painter=ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip,egui::Id::unique("gesture-hint")));
                let glyph=if label.starts_with('↑') {icons::Glyph::Up} else if label.starts_with('↓') {icons::Glyph::Down} else if label.starts_with('←') {icons::Glyph::Left} else {icons::Glyph::Right};
                let body=label.trim_start_matches(|c:char|c.is_whitespace() || "↑↓←→".contains(c));
                modern_ui::paint_notice(&painter,ctx.content_rect(),ctx.content_rect().center(),egui::Align2::CENTER_CENTER,body,glyph);
                ctx.request_repaint_after(Duration::from_millis(650).saturating_sub(at.elapsed()));
            }
        }
    }
    fn gesture_available(&self, action: GestureAction) -> bool {
        use GestureAction::*;
        match action {
            None => false,
            Back | Maximize => self.detail.is_some(),
            Previous | Next => self.detail.as_ref().zip(self.prepared.as_ref()).is_some_and(|(v,p)|self.detail_target(p,v.id,if action==Previous {-1} else {1},false,false).is_some()),
            PreviousFolder | NextFolder => self.prepared.as_ref().is_some_and(|p|self.gesture_folder_target(p,action==PreviousFolder,self.gestures.videos_only).is_some()),
        }
    }
    fn gesture_action(&mut self, action: GestureAction) {
        use GestureAction::*;
        match action {
            Back=>self.close_detail(),
            Maximize=> self.toggle_video_fullscreen(),
            Previous | Next=> {
                if let Some(id)=self.detail.as_ref().zip(self.prepared.as_ref()).and_then(|(v,p)|self.detail_target(p,v.id,if action==Previous {-1} else {1},false,false)) {self.open_detail(id);}
            },
            PreviousFolder | NextFolder=> {
                if let Some(path)=self.prepared.as_ref().and_then(|p|self.gesture_folder_target(p,action==PreviousFolder,self.gestures.videos_only)) {self.jump_to_media_folder(&path);}
            },
            None=>{},
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn threshold_diagonal_and_return_cancel() {
        assert_eq!(direction(egui::vec2(0.,-70.),64.),Some(0));
        assert_eq!(direction(egui::vec2(0.,70.),64.),Some(1));
        assert_eq!(direction(egui::vec2(-70.,0.),64.),Some(2));
        assert_eq!(direction(egui::vec2(70.,0.),64.),Some(3));
        for delta in [Vec2::ZERO,egui::vec2(63.,0.),egui::vec2(80.,75.)] {assert_eq!(direction(delta,64.),None);}
        assert_eq!(direction(egui::vec2(0.,-70.),f32::NAN),Some(0));
    }
    #[test] fn defaults_and_settings_roundtrip() {
        let old:Config=serde_json::from_str("{}").unwrap();
        assert!(old.gestures.enabled);
        assert_eq!(old.gestures.detail[1],GestureAction::Back);
        let mut config=old;
        config.gestures.detail[0]=GestureAction::None;
        config.gestures.videos_only=true;
        let restored:Config=serde_json::from_slice(&serde_json::to_vec(&config).unwrap()).unwrap();
        assert_eq!(restored.gestures.detail[0],GestureAction::None);
        assert!(restored.gestures.videos_only);
    }
}

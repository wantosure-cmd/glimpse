//! Shared visual vocabulary. Values are logical points and scale with egui DPI.
use super::*;

pub(super) const PRIMARY: Color32 = Color32::from_rgb(177, 160, 231);
pub(super) const CANVAS: Color32 = Color32::from_rgb(15, 17, 22);
pub(super) const CHROME: Color32 = Color32::from_rgb(21, 24, 31);
pub(super) const SURFACE: Color32 = Color32::from_rgb(24, 27, 34);
pub(super) const RAISED: Color32 = Color32::from_rgb(33, 37, 46);
pub(super) const BORDER: Color32 = Color32::from_rgb(55, 60, 73);
pub(super) const MUTED: Color32 = Color32::from_rgb(161, 168, 184);
pub(super) const TEXT: Color32 = Color32::from_rgb(234, 237, 245);
pub(super) const DANGER: Color32 = Color32::from_rgb(232, 139, 146);
pub(super) const WARNING: Color32 = Color32::from_rgb(211, 183, 122);
pub(super) const OVERLAY: Color32 = Color32::from_rgba_premultiplied(22, 23, 26, 230);
pub(super) const CARD_RADIUS: f32 = 8.;
pub(super) const CONTROL_RADIUS: f32 = 6.;
pub(super) const ICON_BUTTON_SIZE: f32 = 28.;
pub(super) const ICON_SIZE: f32 = 16.;
pub(super) const ICON_HOVER: Color32 = Color32::from_rgba_premultiplied(18, 18, 18, 18);
pub(super) const POPUP_RADIUS: u8 = 10;
pub(super) const STROKE: f32 = 1.;
pub(super) const TYPE_SMALL: f32 = 11.;
pub(super) const TYPE_BODY: f32 = 13.;

// Keep widget geometry and hit testing independent of font fallback metrics.
// Center visible ink, including at fractional DPI, without rounding the row twice.
pub(super) fn ink_center(galley: &egui::Galley) -> f32 {
    if galley.mesh_bounds.is_finite() {
        galley.mesh_bounds.center().y
    } else {
        galley.size().y * 0.5
    }
}

pub(super) fn aligned_label(ui: &mut egui::Ui, label: egui::Label) -> egui::Response {
    let (mut pos, galley, response) = label.layout_in_ui(ui);
    pos.y = response.rect.center().y - ink_center(&galley);
    ui.painter().galley(pos, galley, ui.visuals().text_color());
    response
}

pub(super) fn aligned_atom(ui: &egui::Ui, text: &str, size: f32, color: Color32) -> egui::Atom<'static> {
    let line = ui.painter().layout_no_wrap(text.into(), egui::FontId::proportional(size), color);
    egui::Atom::paint(line.size(), move |ui, args| {
        let pos = egui::pos2(args.rect.left(), args.rect.center().y - ink_center(&line));
        ui.painter().with_clip_rect(args.rect).galley(pos, line.clone(), args.fallback_text_color);
    })
}

pub(super) fn centered_text(p: &egui::Painter, center: Pos2, text: &str, size: f32, color: Color32) {
    row_text(p, center, egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(size), color);
}

pub(super) fn row_text(
    p: &egui::Painter, anchor: Pos2, align: egui::Align2, text: &str,
    font: egui::FontId, color: Color32,
) -> Rect {
    let line = p.layout_no_wrap(text.into(), font, color);
    let mut rect = align.anchor_size(anchor, line.size());
    rect = rect.translate(egui::vec2(0., anchor.y - rect.top() - ink_center(&line)));
    p.galley(rect.min, line, color);
    rect
}

pub(super) fn popup_frame(style: &egui::Style) -> egui::Frame {
    egui::Frame::popup(style)
        .fill(RAISED)
        .stroke(egui::Stroke::new(STROKE, BORDER))
        .corner_radius(POPUP_RADIUS)
        .inner_margin(8.)
}
pub(super) fn dialog_frame(style: &egui::Style) -> egui::Frame {
    popup_frame(style).corner_radius(12).inner_margin(20.)
}
pub(super) fn toast_frame(style: &egui::Style) -> egui::Frame {
    let _=style;
    egui::Frame::new().fill(Color32::from_rgba_unmultiplied(24,25,31,224))
        .stroke(egui::Stroke::new(1.,Color32::from_white_alpha(24)))
        .corner_radius(14).inner_margin(egui::Margin::symmetric(14,10))
        .shadow(egui::epaint::Shadow {offset:[0,4],blur:14,spread:0,color:Color32::from_black_alpha(60)})
}
pub(super) fn overlay_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(OVERLAY)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(8, 4))
}
pub(super) fn toolbar_divider(ui: &mut egui::Ui) {
    ui.add_space(1.);
    let (r, _) = ui.allocate_exact_size(egui::vec2(1., 14.), egui::Sense::hover());
    ui.painter().line_segment(
        [r.center_top(), r.center_bottom()],
        egui::Stroke::new(STROKE, BORDER),
    );
    ui.add_space(1.);
}
pub(super) fn quiet_button(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add(egui::Button::new(text))
}
pub(super) struct QuietSlider<'a>(pub egui::Slider<'a>);
impl egui::Widget for QuietSlider<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let response = ui
            .scope(|ui| {
                let accent = ui.visuals().selection.stroke.color;
                let v = ui.visuals_mut();
                for (visual, color, expansion) in [
                    (&mut v.widgets.inactive, MUTED, -4.),
                    (&mut v.widgets.hovered, TEXT, -3.),
                    (&mut v.widgets.active, accent, -3.),
                ] {
                    visual.bg_fill = color;
                    visual.fg_stroke = egui::Stroke::NONE;
                    visual.expansion = expansion;
                }
                v.selection.bg_fill = accent.gamma_multiply(0.6);
                ui.add(self.0)
            })
            .inner;
        if response.has_focus() {
            ui.painter().rect_stroke(
                response.rect.shrink(1.),
                CONTROL_RADIUS,
                ui.visuals().selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
        response
    }
}
pub(super) fn loading(p: &egui::Painter, rect: Rect, label: &str) {
    // Static, quiet placeholder: no animation-driven repaint for hundreds of tiles.
    centered_text(p, rect.center(), label, TYPE_SMALL, MUTED);
}
pub(super) fn transport_row<R>(
    ui: &mut egui::Ui,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    egui::Frame::new()
        .fill(Color32::TRANSPARENT)
        .inner_margin(egui::Margin::symmetric(10, 0))
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 20.),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_height(20.);
                    body(ui)
                },
            )
            .inner
        })
}
pub(super) fn tracked_transport_icon(
    ui: &mut egui::Ui,
    regions: &mut Vec<Rect>,
    glyph: icons::Glyph,
    label: &str,
) -> egui::Response {
    let response = icons::icon_button_with_size(ui, glyph, label, egui::vec2(20., 20.));
    regions.push(response.rect);
    response
}
pub(super) fn tracked_icon(
    ui: &mut egui::Ui,
    regions: &mut Vec<Rect>,
    glyph: icons::Glyph,
    label: &str,
) -> egui::Response {
    let response = icons::icon_button(ui, glyph, label);
    regions.push(response.rect);
    response
}
pub(super) fn selection_mark(p: &egui::Painter, hit: Rect, selected: bool, accent: Color32) {
    let r = Rect::from_center_size(hit.center(), egui::vec2(16., 16.));
    p.rect_filled(
        Rect::from_center_size(hit.center(), egui::vec2(26., 26.)),
        CONTROL_RADIUS,
        OVERLAY,
    );
    if selected {
        // The official16pt square-check outline spans12pt between its
        // centerlines. Tint only that square, never the surrounding hit pad.
        p.rect_filled(
            Rect::from_center_size(hit.center(), egui::vec2(12., 12.)),
            1.3,
            accent,
        );
    }
    icons::paint(
        p,
        r,
        if selected {
            icons::Glyph::Select
        } else {
            icons::Glyph::Square
        },
        if selected { CANVAS } else { TEXT },
    );
}
pub(super) fn media_badge(ui: &egui::Ui, card: Rect, label: &str) {
    let text =
        ui.painter()
            .layout_no_wrap(label.into(), egui::FontId::proportional(TYPE_SMALL), TEXT);
    let width = (text.size().x + 30.).min((card.width() - 12.).max(30.));
    let r = Rect::from_min_size(
        card.right_bottom() - egui::vec2(width + 7., 25.),
        egui::vec2(width, 19.),
    );
    ui.painter().rect_filled(r, CONTROL_RADIUS, OVERLAY);
    icons::paint(
        ui.painter(),
        Rect::from_center_size(r.left_center() + egui::vec2(11., 0.), egui::vec2(12., 12.)),
        icons::Glyph::Video,
        TEXT,
    );
    ui.painter().galley(
        r.left_center() + egui::vec2(23., -ink_center(&text)),
        text,
        TEXT,
    );
}

/// Shared compact, translucent feedback surface. Painter-only: never captures input.
pub(super) fn playback_loading(ui: &egui::Ui, bounds: Rect) {
    if bounds.width() < 36. || bounds.height() < 36. { return; }
    let painter = ui.painter().with_clip_rect(bounds);
    let label = painter.layout_no_wrap(media_browser::ui_text!(msg_13e5048c59b9).into(),
        egui::FontId::proportional(12.), TEXT);
    let wide = bounds.width() >= (label.size().x + 76.).max(192.) && bounds.height() >= 96.;
    let size = if wide { egui::vec2(label.size().x + 46., 32.) } else { Vec2::splat(28.) };
    let badge = Rect::from_center_size(bounds.center(), size);
    painter.rect_filled(badge, 14., Color32::from_black_alpha(175));
    let center = if wide {
        painter.galley(badge.left_center() + egui::vec2(32., -ink_center(&label)), label, TEXT);
        badge.left_center() + egui::vec2(16., 0.)
    } else { badge.center() };
    egui::Spinner::new().size(14.).color(PRIMARY).paint_at(ui, Rect::from_center_size(center, Vec2::splat(16.)));
}

pub(super) fn paint_notice(painter:&egui::Painter,bounds:Rect,anchor:Pos2,align:egui::Align2,text:&str,glyph:icons::Glyph)->Rect {
    let font=egui::FontId::proportional(14.);
    let width=(bounds.width()-64.).clamp(80.,360.);
    let galley=painter.layout(text.into(),font,TEXT,width-54.);
    let size=egui::vec2(galley.size().x+54.,galley.size().y.max(20.)+20.);
    let rect=align.anchor_size(anchor,size);
    let frame=toast_frame(&egui::Style::default());
    painter.add(frame.shadow.as_shape(rect,egui::CornerRadius::same(14)));
    painter.rect(rect,14.,frame.fill,frame.stroke,egui::StrokeKind::Inside);
    if glyph!=icons::Glyph::Refresh {icons::paint(painter,Rect::from_center_size(egui::pos2(rect.left()+22.,rect.center().y),egui::vec2(18.,18.)),glyph,PRIMARY);}
    painter.galley(egui::pos2(rect.left()+40.,rect.center().y-galley.size().y/2.),galley,TEXT);
    rect
}
pub(super) fn notice_undo(ui:&mut egui::Ui)->egui::Response {
    ui.add(egui::Button::new(egui::RichText::new(media_browser::ui_text!(msg_6b5819895525)).color(PRIMARY).strong())
        .fill(Color32::from_rgba_unmultiplied(177,160,231,25)).stroke(egui::Stroke::NONE).corner_radius(8.))
}

/// Paint above the rail without adding a hit target or shifting playback controls.
pub(super) fn volume_feedback(ui: &egui::Ui, anchor: Rect, volume: f32, changed: Option<Instant>, hover: bool) {
    let remaining = changed.map(|t| Duration::from_millis(1200).saturating_sub(t.elapsed())).unwrap_or_default();
    if !hover && remaining.is_zero() { return; }
    if !remaining.is_zero() { ui.ctx().request_repaint_after(remaining); }
    let screen = ui.ctx().content_rect();
    let center = egui::pos2(anchor.center().x.clamp(screen.left()+32., screen.right().max(screen.left()+64.)-32.),
        (anchor.top() - 19.).max(screen.top()+14.));
    let badge = Rect::from_center_size(center, egui::vec2(56., 24.));
    let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("volume-level")));
    painter.rect_filled(badge, 7., Color32::from_black_alpha(225));
    painter.rect_stroke(badge, 7., egui::Stroke::new(1., BORDER), egui::StrokeKind::Inside);
    centered_text(&painter, center, &format!("{volume:.0}%"), 13., Color32::WHITE);
}

/// Common 0-100% range owns 70% of the rail; gain boost owns the remaining 30%.
pub(super) fn volume_position(volume:f32)->f64 {
    let volume=if volume.is_finite() {volume.clamp(0.,400.) as f64} else {0.};
    if volume<=100. {volume*0.007} else {0.7+(volume-100.)*0.001}
}
pub(super) fn position_volume(position:f64)->f32 {
    let p=if position.is_finite() {position.clamp(0.,1.)} else {0.};
    (if p<=0.7 {p/0.007} else {100.+(p-0.7)*1000.}).clamp(0.,400.) as f32
}
pub(super) fn volume_slider(volume:&mut f32)->egui::Slider<'_> {
    egui::Slider::from_get_set(0. ..=1., move |value| {
        if let Some(position)=value {*volume=position_volume(position);}
        volume_position(*volume)
    }).show_value(false).custom_formatter(|p,_|format!("{:.0}%",position_volume(p)))
}
#[cfg(test)]
mod volume_scale_tests {
    use super::*;
    #[test] fn common_range_owns_seventy_percent_and_roundtrips() {
        for (volume,position) in [(0.,0.),(50.,0.35),(100.,0.7),(200.,0.8),(300.,0.9),(400.,1.)] {
            assert!((volume_position(volume)-position).abs()<0.00001);
            assert!((position_volume(position)-volume).abs()<0.001);
        }
        for i in 0..=400 {let v=i as f32;assert!((position_volume(volume_position(v))-v).abs()<0.001);}
        assert_eq!(position_volume(-1.),0.);assert_eq!(position_volume(2.),400.);
        assert_eq!(volume_position(f32::NAN),0.);
    }
}

#[cfg(test)]
#[test]
fn narrow_playback_overlay_never_stacks_characters() {
    for (size, expected_text) in [([32., 64.], 0), ([128., 228.], 0), ([320., 180.], 1)] {
        let ctx = egui::Context::default();
        let bounds = Rect::from_min_size(Pos2::ZERO, Vec2::from(size));
        let mut output = ctx.run_pass(Default::default(), |ctx| {
            let ui = egui::Ui::new(ctx.clone(), egui::Id::unique("loading-test"),
                egui::UiBuilder::new().max_rect(bounds));
            playback_loading(&ui, bounds);
        });
        output.textures_delta.clear();
        let mut labels = 0;
        for shape in &output.shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                assert_eq!(text.galley.rows.len(), 1);
                labels += 1;
            }
        }
        assert_eq!(labels, expected_text);
        if size[0] == 128. {
            assert!(output.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.rect.size() == Vec2::splat(28.))));
        }
    }
}

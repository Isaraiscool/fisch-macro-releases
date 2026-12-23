// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Small hand-drawn widgets shared by the main window and the explorer. Black, white and grey only.

use super::{icons, theme};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, Layout, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui,
    Vec2,
};

pub const CONTROL_HEIGHT: f32 = 26.0;
pub const BUTTON_HEIGHT: f32 = 30.0;
const ICON_BUTTON: Vec2 = Vec2::new(24.0, 24.0);
const ICON_SIZE: f32 = 14.0;
const PIN_SIZE: f32 = 16.0;
const TAB_GAP: f32 = 18.0;
/// The gap between tabs never shrinks below this when many tabs share the strip.
const MIN_TAB_GAP: f32 = 8.0;
const SWITCH: Vec2 = Vec2::new(28.0, 16.0);

/// Reduce motion: every slide, fade and wipe finishes at once.
static CALM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Turns Reduce motion on or off.
pub fn set_reduce_motion(ctx: &egui::Context, calm: bool) {
    CALM.store(calm, std::sync::atomic::Ordering::Relaxed);
    ctx.all_styles_mut(|style| style.animation_time = if calm { 0.0 } else { 1.0 / 12.0 });
}

pub fn reduce_motion() -> bool {
    CALM.load(std::sync::atomic::Ordering::Relaxed)
}

/// How long an animation of `secs` runs: almost nothing with Reduce motion on.
pub fn motion(secs: f32) -> f32 {
    if reduce_motion() { 0.0001 } else { secs }
}

/// The label of the settings row being drawn, so its control can tell a screen reader what it is.
fn row_label_id() -> egui::Id {
    egui::Id::NULL.with("row-label")
}

pub fn row_label(ui: &Ui) -> String {
    ui.data(|d| d.get_temp::<String>(row_label_id())).unwrap_or_default()
}

/// Names a hand-drawn control for screen readers, and rings it while it has keyboard focus.
pub fn accessible(ui: &Ui, response: &Response, role: egui::Role, label: &str, selected: Option<bool>) {
    let enabled = response.sense.interactive();
    let label = label.to_string();
    response.widget_info(|| match selected {
        Some(on) => egui::WidgetInfo::selected(role, enabled, on, &label),
        None => egui::WidgetInfo::labeled(role, enabled, &label),
    });
    focus_ring(ui, response);
}

/// A clear ring around a control that has keyboard focus.
pub fn focus_ring(ui: &Ui, response: &Response) {
    if response.has_focus() {
        ui.painter().rect_stroke(response.rect.expand(1.5), radius(), Stroke::new(2.0, theme::white()), StrokeKind::Outside);
    }
}
const KNOB: f32 = 10.0;
const CAPTION_TRACKING: f32 = 0.6;
/// Fill of a segment's selected pill, and how far it sits inside the control.
const PILL_INSET: f32 = 3.0;

fn radius() -> CornerRadius {
    CornerRadius::same(theme::CORNER_RADIUS)
}

fn outline(color: Color32) -> Stroke {
    Stroke::new(1.0, color)
}

/// A small upper-case section label.
pub fn caption(ui: &mut Ui, text: &str) {
    let text = RichText::new(text.to_uppercase())
        .font(theme::regular(theme::SMALL))
        .color(theme::dim())
        .extra_letter_spacing(CAPTION_TRACKING);
    ui.label(text);
}

/// One short dim line that says what the chosen option does, under its picker.
pub fn explain(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).font(theme::regular(theme::SMALL + 1.0)).color(theme::dim()));
}

/// A section caption followed by an info icon that shows `hint` on hover.
pub fn caption_hint(ui: &mut Ui, text: &str, hint: &str) {
    ui.horizontal(|ui| {
        caption(ui, text);
        icons::info_icon(ui, hint);
    });
}

/// A title in the medium weight, with slightly tighter letter spacing.
pub fn title(text: impl Into<String>, color: Color32) -> RichText {
    RichText::new(text)
        .font(theme::medium(theme::TITLE))
        .color(color)
        .extra_letter_spacing(theme::TITLE_TRACKING)
}

/// A number or other value in the medium weight.
pub fn value(text: impl Into<String>) -> RichText {
    RichText::new(text).font(theme::medium(theme::BODY)).color(theme::text())
}

pub fn dim(text: impl Into<String>) -> RichText {
    RichText::new(text).font(theme::regular(theme::SMALL)).color(theme::dim())
}

/// A 1 px grey line across the available width.
pub fn hairline(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.center().y, outline(theme::hairline()));
}

/// A problem: a white warning triangle and white text. Never coloured.
pub fn warning(ui: &mut Ui, text: &str) {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(ICON_SIZE), Sense::hover());
        paint_warning(ui, rect.center());
        ui.add(egui::Label::new(RichText::new(text).color(theme::white())).wrap());
    });
}

/// The warning triangle on its own, centred on `center`.
pub fn paint_warning(ui: &Ui, center: Pos2) {
    let stroke = outline(theme::white());
    let (half, up, down) = (5.5, 5.0, 4.5);
    let top = center + Vec2::new(0.0, -up);
    let left = center + Vec2::new(-half, down);
    let right = center + Vec2::new(half, down);
    let painter = ui.painter();
    painter.add(egui::Shape::closed_line(vec![top, right, left], stroke));
    painter.line_segment([center + Vec2::new(0.0, -1.5), center + Vec2::new(0.0, 1.5)], stroke);
    painter.circle_filled(center + Vec2::new(0.0, 3.0), 0.6, theme::white());
}

/// A small dot: white and filled while `lit`, a grey ring otherwise.
pub fn paint_dot(ui: &Ui, center: Pos2, lit: Lit) {
    match lit {
        Lit::On => ui.painter().circle_filled(center, 3.0, theme::white()),
        Lit::Off => ui.painter().circle_stroke(center, 2.5, outline(theme::dim())),
    };
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Lit {
    On,
    Off,
}

/// One choice out of a few, drawn as a single outlined control. True when the choice changed.
pub fn segmented<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, options: &[(T, &str)]) -> bool {
    let size = Vec2::new(ui.available_width(), CONTROL_HEIGHT);
    let (rect, outer) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_stroke(rect, radius(), outline(theme::outline()), StrokeKind::Inside);
    let width = rect.width() / options.len().max(1) as f32;
    let mut changed = false;
    for (index, (choice, label)) in options.iter().enumerate() {
        let cell = Rect::from_min_size(rect.min + Vec2::new(width * index as f32, 0.0), Vec2::new(width, rect.height()));
        let response = ui.interact(cell, outer.id.with(index), Sense::click());
        let selected = *choice == *current;
        accessible(ui, &response, egui::Role::RadioButton, label, Some(selected));
        if selected {
            let pill = CornerRadius::same(theme::CORNER_RADIUS - PILL_INSET as u8);
            ui.painter().rect_filled(cell.shrink(PILL_INSET), pill, theme::active());
        }
        let (font, color) = match (selected, response.hovered()) {
            (true, _) => (theme::medium(theme::BODY), theme::white()),
            (false, true) => (theme::regular(theme::BODY), theme::text()),
            (false, false) => (theme::regular(theme::BODY), theme::dim()),
        };
        ui.painter().text(cell.center(), Align2::CENTER_CENTER, label, font, color);
        if response.clicked() && !selected {
            *current = *choice;
            changed = true;
        }
    }
    changed
}

/// How long a tab switch animates.
pub const TAB_ANIMATION_SECS: f32 = 0.18;

/// Cubic ease-out: fast at first, settling at the end. `t` is clamped to 0..=1.
pub fn ease_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// The underline's slide from one tab to another.
#[derive(Clone, Copy)]
struct Slide {
    from: (f32, f32),
    to: (f32, f32),
    start: f64,
}

impl Slide {
    /// The underline's span `now`, and whether it is still moving.
    fn at(&self, now: f64) -> ((f32, f32), bool) {
        let t = ((now - self.start) as f32 / motion(TAB_ANIMATION_SECS)).clamp(0.0, 1.0);
        let e = ease_out(t);
        let mix = |a: f32, b: f32| a + (b - a) * e;
        ((mix(self.from.0, self.to.0), mix(self.from.1, self.to.1)), t < 1.0)
    }
}

/// A row of text tabs. The selected tab is white with a white line under it; the line slides to a new tab.
/// The gaps between the tabs narrow, down to `MIN_TAB_GAP`, when the tabs would not fit the width there is.
pub fn tabs<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, options: &[(T, &str)]) {
    let galleys: Vec<_> =
        options.iter().map(|(_, label)| ui.painter().layout_no_wrap(label.to_string(), theme::medium(theme::BODY), theme::white())).collect();
    let text: f32 = galleys.iter().map(|galley| galley.size().x).sum();
    let gaps = options.len().saturating_sub(1).max(1) as f32;
    let gap = ((ui.available_width() - text) / gaps).clamp(MIN_TAB_GAP, TAB_GAP);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let mut underline = None;
        for ((choice, label), galley) in options.iter().zip(galleys) {
            let selected = *choice == *current;
            let size = Vec2::new(galley.size().x, ui.available_height());
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            accessible(ui, &response, egui::Role::Tab, label, Some(selected));
            let color = match (selected, response.hovered()) {
                (true, _) => theme::white(),
                (false, true) => theme::text(),
                (false, false) => theme::dim(),
            };
            ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, label, theme::medium(theme::BODY), color);
            if selected {
                underline = Some((rect.left(), rect.right(), rect.bottom() - 0.5));
            }
            if response.clicked() {
                *current = *choice;
            }
        }
        if let Some((left, right, y)) = underline {
            let (span, moving) = slide_underline(ui, (left, right));
            ui.painter().hline(span.0..=span.1, y, outline(theme::white()));
            if moving {
                ui.ctx().request_repaint();
            }
        }
    });
}

/// Where the underline is drawn this frame, easing toward `target`. A new target starts a slide from the
/// current position.
fn slide_underline(ui: &Ui, target: (f32, f32)) -> ((f32, f32), bool) {
    let id = ui.scope_id().with("tab-underline");
    let now = ui.input(|input| input.time);
    let slide = ui.data(|data| data.get_temp::<Slide>(id));
    let slide = match slide {
        None => Slide { from: target, to: target, start: now },
        Some(old) if old.to == target => old,
        Some(old) => Slide { from: old.at(now).0, to: target, start: now },
    };
    ui.data_mut(|data| data.insert_temp(id, slide));
    slide.at(now)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Emphasis {
    /// White fill, black text: the one main action.
    Primary,
    /// White outline and text: the main action while it is on.
    Outline,
    /// Grey outline: a secondary action.
    Quiet,
    /// Cannot be pressed right now.
    Disabled,
    /// See-through: on its own, but can still be pressed. Solid while hovered.
    Faded,
}

pub struct ButtonSpec<'a> {
    pub label: &'a str,
    pub emphasis: Emphasis,
    pub size: Vec2,
}

/// A text button drawn in one of the four emphasis levels.
pub fn button(ui: &mut Ui, spec: &ButtonSpec) -> Response {
    let sense = if spec.emphasis == Emphasis::Disabled { Sense::hover() } else { Sense::click() };
    let (rect, response) = ui.allocate_exact_size(spec.size, sense);
    let hot = response.hovered() && spec.emphasis != Emphasis::Disabled;
    let (fill, line, text) = match (spec.emphasis, hot) {
        (Emphasis::Primary, false) => (theme::white(), theme::white(), theme::black()),
        (Emphasis::Primary, true) => (theme::text(), theme::text(), theme::black()),
        (Emphasis::Outline, false) => (theme::black(), theme::white(), theme::white()),
        (Emphasis::Outline, true) => (theme::active(), theme::white(), theme::white()),
        (Emphasis::Quiet, false) => (theme::black(), theme::outline(), theme::text()),
        (Emphasis::Quiet, true) => (theme::hover(), theme::hover_outline(), theme::white()),
        (Emphasis::Disabled, _) => (theme::black(), theme::outline(), theme::dim()),
        (Emphasis::Faded, false) => (theme::black(), theme::white().gamma_multiply(0.5), theme::white().gamma_multiply(0.65)),
        (Emphasis::Faded, true) => (theme::active(), theme::white(), theme::white()),
    };
    ui.painter().rect(rect, radius(), fill, outline(line), StrokeKind::Inside);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, spec.label, theme::medium(theme::BODY), text);
    accessible(ui, &response, egui::Role::Button, spec.label, None);
    response
}

/// An on/off switch: white when on.
pub fn switch(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut response) = ui.allocate_exact_size(SWITCH, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let (fill, line, knob) = if *on {
        (theme::white(), theme::white(), theme::black())
    } else if response.hovered() {
        (theme::black(), theme::hover_outline(), theme::text())
    } else {
        (theme::black(), theme::outline(), theme::dim())
    };
    ui.painter().rect(rect, radius(), fill, outline(line), StrokeKind::Inside);
    let inset = (SWITCH.y - KNOB) / 2.0;
    let x = if *on { rect.right() - inset - KNOB / 2.0 } else { rect.left() + inset + KNOB / 2.0 };
    let knob_rect = Rect::from_center_size(Pos2::new(x, rect.center().y), Vec2::splat(KNOB));
    ui.painter().rect_filled(knob_rect, CornerRadius::same(theme::CORNER_RADIUS - 2), knob);
    accessible(ui, &response, egui::Role::Switch, &row_label(ui), Some(*on));
    response
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Close,
    /// Sends the window to the taskbar.
    Minimize,
    /// The window stays above other windows.
    Pinned,
    Unpinned,
    /// The light palette is on.
    Sun,
    /// The dark palette is on.
    Moon,
}

/// A 24 px icon button for the title strip.
pub fn icon_button(ui: &mut Ui, icon: Icon) -> Response {
    let (rect, response) = ui.allocate_exact_size(ICON_BUTTON, Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, radius(), theme::active());
    }
    let name = match icon {
        Icon::Close => "Close",
        Icon::Minimize => "Minimize",
        Icon::Pinned => "Always on top: on",
        Icon::Unpinned => "Always on top: off",
        Icon::Sun => "Light mode: on, switch to dark",
        Icon::Moon => "Dark mode: on, switch to light",
    };
    accessible(ui, &response, egui::Role::Button, name, None);
    let resting = if icon == Icon::Pinned { theme::white() } else { theme::dim() };
    let color = if response.hovered() { theme::white() } else { resting };
    match icon {
        Icon::Close => paint_close(ui, rect.center(), color),
        Icon::Minimize => paint_minimize(ui, rect.center(), color),
        Icon::Pinned | Icon::Unpinned => paint_pin(ui, rect.center(), (icon, color)),
        Icon::Sun => paint_sun(ui, rect.center(), color),
        Icon::Moon => {
            let behind = if response.hovered() { theme::active() } else { theme::black() };
            paint_moon(ui, rect.center(), (color, behind));
        }
    }
    response
}

/// A small disc with eight short rays.
fn paint_sun(ui: &Ui, center: Pos2, color: Color32) {
    ui.painter().circle_filled(center, 2.8, color);
    let stroke = Stroke::new(1.2, color);
    for step in 0..8 {
        let angle = step as f32 * std::f32::consts::FRAC_PI_4;
        let direction = Vec2::angled(angle);
        ui.painter().line_segment([center + direction * 4.6, center + direction * 6.4], stroke);
    }
}

/// A crescent: a disc with a disc of the background colour `behind` cut out of its upper right.
fn paint_moon(ui: &Ui, center: Pos2, (color, behind): (Color32, Color32)) {
    ui.painter().circle_filled(center, 5.0, color);
    ui.painter().circle_filled(center + Vec2::new(2.4, -2.0), 4.2, behind);
}

fn paint_close(ui: &Ui, center: Pos2, color: Color32) {
    let reach = 3.5;
    let stroke = Stroke::new(1.2, color);
    ui.painter().line_segment([center + Vec2::new(-reach, -reach), center + Vec2::new(reach, reach)], stroke);
    ui.painter().line_segment([center + Vec2::new(-reach, reach), center + Vec2::new(reach, -reach)], stroke);
}

fn paint_minimize(ui: &Ui, center: Pos2, color: Color32) {
    let reach = 3.5;
    let y = center.y + 0.5;
    ui.painter().line_segment([Pos2::new(center.x - reach, y), Pos2::new(center.x + reach, y)], Stroke::new(1.2, color));
}

/// The Phosphor push pin: filled while pinned, an outline otherwise. White art, tinted to `color`.
fn paint_pin(ui: &Ui, center: Pos2, (icon, color): (Icon, Color32)) {
    let image = if icon == Icon::Pinned { icons::Image::PinOn } else { icons::Image::PinOff };
    if let Some(texture) = icons::texture(ui.ctx(), image) {
        let rect = Rect::from_center_size(center, Vec2::splat(PIN_SIZE));
        ui.painter().image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), color);
    }
}

/// A dim label on the left and whatever `add_value` draws after it.
pub fn labelled(ui: &mut Ui, label: &str, add_value: impl FnOnce(&mut Ui)) {
    const LABEL_WIDTH: f32 = 46.0;
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(LABEL_WIDTH, ui.spacing().interact_size.y), Sense::hover());
        ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, label, theme::regular(theme::BODY), theme::dim());
        add_value(ui);
    });
}

/// A settings row: the name on the left, the control on the right.
pub fn setting(ui: &mut Ui, label: &str, add_control: impl FnOnce(&mut Ui)) {
    setting_hint(ui, label, None, add_control);
}

/// A settings row like `setting`, with an info icon after the name that shows `hint` on hover.
pub fn setting_hint(ui: &mut Ui, label: &str, hint: Option<&str>, add_control: impl FnOnce(&mut Ui)) {
    ui.data_mut(|d| d.insert_temp(row_label_id(), label.to_string()));
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(theme::text()));
        if let Some(hint) = hint {
            icons::info_icon(ui, hint);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), add_control);
    });
}

/// The width a text field gets in a settings row: the rest of the row, up to a small gap before the label.
pub fn row_field_width(ui: &Ui) -> f32 {
    (ui.available_width() - 12.0).max(60.0)
}

/// A dim caption above a value, for the stats grid.
pub fn stat(ui: &mut Ui, label: &str, text: &str) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.label(dim(label));
        ui.add(egui::Label::new(value(text)).truncate());
    });
}

/// How long a status change slides.
pub const STATUS_SLIDE_SECS: f32 = 0.25;

/// The status line's last change: what it said, what it says now, and when it changed.
#[derive(Clone, Default)]
struct StatusSlide {
    key: String,
    shown: String,
    old: String,
    start: f64,
}

/// The part of a status that names what it is doing: "Pulling Cod" of "Pulling Cod · 62%". Only a change here slides,
/// so a counting percent or countdown does not.
pub fn status_key(text: &str) -> &str {
    text.split(" \u{b7} ").next().unwrap_or(text)
}

/// A title line whose new text slides down into place while the old one slides out below, fading as it goes.
pub fn sliding_title(ui: &mut Ui, text: &str, color: Color32, height: f32) {
    let id = ui.scope_id().with("status-slide");
    let now = ui.input(|input| input.time);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let mut slide: StatusSlide = ui.data(|data| data.get_temp(id)).unwrap_or_else(|| StatusSlide {
        key: status_key(text).to_string(),
        shown: text.to_string(),
        old: String::new(),
        start: f64::NEG_INFINITY,
    });
    if slide.key != status_key(text) {
        slide.old = std::mem::take(&mut slide.shown);
        slide.key = status_key(text).to_string();
        slide.start = now;
    }
    slide.shown = text.to_string();
    let t = ((now - slide.start) as f32 / motion(STATUS_SLIDE_SECS)).clamp(0.0, 1.0);
    let eased = ease_out(t);
    if t < 1.0 {
        ui.ctx().request_repaint();
    }
    let mut draw = |text: &str, offset: f32, opacity: f32| {
        let place = rect.translate(Vec2::new(0.0, offset));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(place).layout(Layout::left_to_right(Align::Center)));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        child.set_opacity(opacity);
        child.add(egui::Label::new(title(text, color)).truncate());
    };
    if t < 1.0 && !slide.old.is_empty() {
        draw(&slide.old, height * eased, 1.0 - eased);
    }
    draw(text, -height * (1.0 - eased), if t < 1.0 { eased } else { 1.0 });
    ui.data_mut(|data| data.insert_temp(id, slide));
}

/// How wide the reset icon's slot at the end of a settings row is.
const RESET_SLOT: f32 = 16.0;

/// The slot for a reset icon at the end of a settings row, in a right-to-left row. The icon shows only while
/// `value` is not `normal`; a click puts `normal` back. The slot is kept when empty, so controls line up.
pub fn reset_icon<T: PartialEq>(ui: &mut Ui, value: &mut T, normal: T) {
    let changed = *value != normal;
    let sense = if changed { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(RESET_SLOT, ui.spacing().interact_size.y), sense);
    if !changed {
        return;
    }
    let color = if response.hovered() { theme::white() } else { theme::dim() };
    accessible(ui, &response, egui::Role::Button, &format!("Reset {} to normal", row_label(ui)), None);
    paint_reset(ui, rect.center(), color);
    if response.on_hover_text("Reset to normal").clicked() {
        *value = normal;
    }
}

/// A circular arrow, the reset sign.
pub fn paint_reset(ui: &Ui, center: Pos2, color: Color32) {
    const RADIUS: f32 = 5.0;
    let stroke = Stroke::new(1.4, color);
    let (start, end) = (0.35 * std::f32::consts::PI, 1.95 * std::f32::consts::PI);
    let point = |angle: f32| center + Vec2::new(angle.cos(), -angle.sin()) * RADIUS;
    let points: Vec<Pos2> = (0..=16).map(|step| point(start + (end - start) * step as f32 / 16.0)).collect();
    ui.painter().add(egui::Shape::line(points, stroke));
    // The arrowhead at the start of the arc, pointing along it the other way round.
    let tip = point(start);
    let back = Vec2::new(start.sin(), start.cos());
    let side = Vec2::new(start.cos(), -start.sin());
    ui.painter().line_segment([tip, tip + back * 3.5 + side * 1.5], stroke);
    ui.painter().line_segment([tip, tip + back * 1.0 - side * 3.5], stroke);
}

/// A slider whose track shows: egui draws the track in the inactive fill, which is the panel's own black here,
/// so only the round handle showed. The track gets the outline color and the part up to the handle is filled.
pub fn slider(ui: &mut Ui, slider: egui::Slider<'_>) -> Response {
    ui.scope(|ui| {
        ui.visuals_mut().widgets.inactive.bg_fill = theme::outline();
        ui.visuals_mut().slider_trailing_fill = true;
        ui.add(slider)
    })
    .inner
}

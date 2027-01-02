//! Palette, typography, theme setup and shared UI widgets.
use super::*;

// ---------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------

pub const ACCENT: Color32 = Color32::from_rgb(183, 166, 255);
pub(super) const ON_ACCENT: Color32 = Color32::from_rgb(29, 20, 55);
pub(super) const TEXT: Color32 = Color32::from_rgb(239, 239, 249);
pub(super) const MUTED: Color32 = Color32::from_rgb(176, 179, 201);
pub(super) const SUBTLE: Color32 = Color32::from_rgb(139, 145, 169);
pub(super) const HEADER: Color32 = Color32::from_rgb(15, 16, 24);
pub(super) const PANEL: Color32 = Color32::from_rgb(22, 23, 34);
pub(super) const FIELD: Color32 = Color32::from_rgb(16, 17, 27);
pub(super) const CARD: Color32 = Color32::from_rgb(31, 33, 47);
pub(super) const CARD_HI: Color32 = Color32::from_rgb(43, 46, 64);
pub(super) const BORDER: Color32 = Color32::from_rgb(51, 54, 74);
pub(super) const OVERLAY: Color32 = Color32::from_rgba_premultiplied(20, 21, 33, 242);
pub(super) const SELECTED_ROW: Color32 = Color32::from_rgb(54, 47, 82);
pub(super) const HOVER_ROW: Color32 = Color32::from_rgb(37, 39, 56);
pub(super) const WARN: Color32 = Color32::from_rgb(255, 195, 126);
pub(super) const INFO: Color32 = Color32::from_rgb(139, 192, 255);
pub(super) const READY: Color32 = Color32::from_rgb(104, 222, 193);
pub(super) const DANGER: Color32 = Color32::from_rgb(255, 160, 150);
pub(super) const DANGER_BG: Color32 = Color32::from_rgb(64, 35, 41);


pub(super) fn revision_status(status: RevisionStatus) -> (&'static str, Color32) {
    match status {
        RevisionStatus::InProgress => ("In progress", INFO),
        RevisionStatus::ReadyForReview => ("Ready for review", READY),
        RevisionStatus::Accepted => ("Accepted", SUBTLE),
        RevisionStatus::Reverted => ("Reverted", DANGER),
    }
}

// ---------------------------------------------------------------------------
// Typography & theme
// ---------------------------------------------------------------------------

/// A shortcut as the user's keyboard writes it. These use `Modifiers::command`: Cmd on a Mac,
/// Ctrl elsewhere. (The box selector and the click modifiers are Ctrl on every system.)
pub(super) fn command_key(keys: &str) -> String {
    if !cfg!(target_os = "macos") {
        return format!("Ctrl+{keys}");
    }
    match keys.strip_prefix("Shift+") {
        Some(key) => format!("⇧⌘{key}"),
        None if keys.len() > 1 => format!("⌘ {keys}"),
        None => format!("⌘{keys}"),
    }
}

pub(super) fn medium_font(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("Studio Medium".into()))
}

pub(super) fn semibold(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(
        size,
        egui::FontFamily::Name("Studio Semibold".into()),
    ))
}

pub(super) fn hint(text: &str) -> RichText {
    RichText::new(text).color(SUBTLE)
}

pub(super) fn small_muted(text: impl Into<String>) -> RichText {
    RichText::new(text).small().color(MUTED)
}

pub fn apply_theme(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    let fallbacks = fonts.families[&egui::FontFamily::Proportional].clone();
    for (name, bytes) in [
        (
            "Studio Regular",
            include_bytes!("../../assets/fonts/FiraSans-Regular.ttf").as_slice(),
        ),
        (
            "Studio Medium",
            include_bytes!("../../assets/fonts/FiraSans-Medium.ttf").as_slice(),
        ),
        (
            "Studio Semibold",
            include_bytes!("../../assets/fonts/FiraSans-SemiBold.ttf").as_slice(),
        ),
    ] {
        fonts
            .font_data
            .insert(name.into(), egui::FontData::from_static(bytes).into());
        let mut family = vec![name.into()];
        family.extend(fallbacks.clone());
        fonts
            .families
            .insert(egui::FontFamily::Name(name.into()), family);
    }
    fonts
        .families
        .get_mut(&egui::FontFamily::Proportional)
        .unwrap()
        .insert(0, "Studio Regular".into());
    ctx.set_fonts(fonts);
    let mut style = egui::Style::default();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = PANEL;
    style.visuals.window_fill = CARD;
    style.visuals.extreme_bg_color = FIELD;
    style.visuals.faint_bg_color = CARD;
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
    style.visuals.hyperlink_color = ACCENT;
    style.visuals.selection.bg_fill = Color32::from_rgb(78, 66, 126);
    style.visuals.selection.stroke = egui::Stroke::new(1.0_f32, ACCENT);
    style.visuals.window_shadow = egui::epaint::Shadow {
        offset: [0, 10],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    style.visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: Color32::from_black_alpha(110),
    };
    let radius = egui::CornerRadius::same(7);
    let widgets = &mut style.visuals.widgets;
    widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, BORDER);
    widgets.noninteractive.corner_radius = radius;
    widgets.inactive.bg_fill = CARD_HI;
    widgets.inactive.weak_bg_fill = CARD_HI;
    widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, Color32::from_rgb(58, 61, 83));
    widgets.inactive.corner_radius = radius;
    widgets.hovered.bg_fill = Color32::from_rgb(57, 60, 83);
    widgets.hovered.weak_bg_fill = Color32::from_rgb(54, 57, 79);
    widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, Color32::from_rgb(100, 100, 136));
    widgets.hovered.corner_radius = radius;
    widgets.active.bg_fill = Color32::from_rgb(78, 66, 126);
    widgets.active.weak_bg_fill = Color32::from_rgb(78, 66, 126);
    widgets.active.bg_stroke = egui::Stroke::new(1.0_f32, ACCENT);
    widgets.active.corner_radius = radius;
    widgets.open.corner_radius = radius;
    style.visuals.window_stroke = egui::Stroke::new(1.0_f32, BORDER);
    style.visuals.window_corner_radius = egui::CornerRadius::same(12);
    style.visuals.menu_corner_radius = egui::CornerRadius::same(9);
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(10.0, 6.0);
    style.spacing.interact_size.y = 30.0;
    style.spacing.window_margin = egui::Margin::same(18);
    style.spacing.menu_margin = egui::Margin::same(6);
    style.spacing.slider_rail_height = 4.0;
    style.text_styles.insert(
        egui::TextStyle::Heading,
        FontId::new(20.0, egui::FontFamily::Name("Studio Semibold".into())),
    );
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(14.5));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::proportional(12.5));
    ctx.set_style(style);
}

// ---------------------------------------------------------------------------
// Small widgets
// ---------------------------------------------------------------------------

pub(super) fn eyebrow(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text.to_uppercase())
            .font(medium_font(11.5))
            .extra_letter_spacing(0.6)
            .line_height(Some(18.0))
            .color(SUBTLE),
    );
}

pub(super) fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD)
        .stroke(egui::Stroke::new(1.0_f32, BORDER))
        .corner_radius(12)
        .inner_margin(14)
}

pub(super) fn overlay_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(OVERLAY)
        .stroke(egui::Stroke::new(1.0_f32, Color32::from_white_alpha(25)))
        .shadow(egui::epaint::Shadow {
            offset: [0, 4],
            blur: 12,
            spread: 0,
            color: Color32::from_black_alpha(62),
        })
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(10, 8))
}

/// Square icon button for toolbars. `selected` draws it as the active tool.
pub(super) fn icon_button(
    ui: &mut egui::Ui,
    glyph: &str,
    tip: &str,
    selected: bool,
    enabled: bool,
) -> egui::Response {
    let size = egui::vec2(34.0, 34.0);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let hovered = enabled && resp.hovered();
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, 8, SELECTED_ROW);
    } else if hovered {
        p.rect_filled(rect, 8, Color32::from_rgb(53, 55, 78));
    }
    let color = if !enabled {
        Color32::from_rgb(85, 90, 114)
    } else if selected {
        ACCENT
    } else if hovered {
        TEXT
    } else {
        MUTED
    };
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(19.0),
        color,
    );
    if tip.is_empty() {
        resp
    } else {
        resp.on_hover_text(tip)
    }
}

/// Icon followed by text, for buttons and menu entries.
pub(super) fn icon_text(glyph: &str, text: &str) -> String {
    format!("{glyph}  {text}")
}

/// iOS-style switch with a clickable label.
pub(super) fn toggle(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
    let switch = egui::vec2(30.0, 17.0);
    let galley = ui.painter().layout_no_wrap(
        label.to_owned(),
        FontId::proportional(14.0),
        TEXT,
    );
    let gap = if label.is_empty() { 0.0 } else { 9.0 };
    let size = egui::vec2(
        switch.x + gap + galley.size().x,
        switch.y.max(galley.size().y).max(22.0),
    );
    let (rect, mut resp) = ui.allocate_exact_size(size, egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(resp.id, *on);
    let sw = egui::Rect::from_min_size(
        egui::pos2(rect.left(), rect.center().y - switch.y * 0.5),
        switch,
    );
    let off_bg = Color32::from_rgb(66, 70, 96);
    let on_bg = Color32::from_rgb(161, 139, 247);
    let mix = |a: u8, b: u8| egui::lerp(a as f32..=b as f32, t) as u8;
    let bg = Color32::from_rgb(
        mix(off_bg.r(), on_bg.r()),
        mix(off_bg.g(), on_bg.g()),
        mix(off_bg.b(), on_bg.b()),
    );
    let p = ui.painter();
    p.rect_filled(sw, 8.5, bg);
    let r = switch.y * 0.5 - 2.5;
    let cx = egui::lerp(sw.left() + r + 2.5..=sw.right() - r - 2.5, t);
    p.circle_filled(
        egui::pos2(cx, sw.center().y),
        r,
        if *on { ON_ACCENT } else { MUTED },
    );
    if resp.hovered() {
        p.rect_stroke(
            sw,
            8.5,
            egui::Stroke::new(1.0_f32, Color32::from_white_alpha(28)),
            egui::StrokeKind::Outside,
        );
    }
    if !label.is_empty() {
        p.galley(
            egui::pos2(sw.right() + gap, rect.center().y - galley.size().y * 0.5),
            galley,
            TEXT,
        );
    }
    resp
}

/// Thin vertical divider for toolbars.
pub(super) fn vdivider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(9.0, 22.0), egui::Sense::hover());
    ui.painter().line_segment(
        [rect.center_top(), rect.center_bottom()],
        egui::Stroke::new(1.0_f32, BORDER),
    );
}

/// Horizontal divider for vertical toolbars.
pub(super) fn hdivider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(34.0, 9.0), egui::Sense::hover());
    ui.painter().line_segment(
        [rect.left_center() + egui::vec2(6.0, 0.0), rect.right_center() - egui::vec2(6.0, 0.0)],
        egui::Stroke::new(1.0_f32, BORDER),
    );
}

pub(super) fn action(state: &mut UiState, tool: &str, args: serde_json::Value) {
    state.actions.push(crate::ipc::IpcRequest {
        tool: tool.into(),
        args,
    });
}

pub(super) fn primary_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(
            RichText::new(text)
                .font(medium_font(14.0))
                .color(if enabled {
                    ON_ACCENT
                } else {
                    Color32::from_rgb(215, 207, 251)
                }),
        )
        .stroke(egui::Stroke::NONE)
        .fill(if enabled {
            ACCENT
        } else {
            Color32::from_rgb(78, 68, 124)
        }),
    )
}

pub(super) fn primary(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    primary_button(ui, text, enabled).clicked()
}

/// Secondary button with a tooltip and an explanation when it is disabled.
pub(super) fn tool_button(
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    tip: &str,
    disabled_tip: &str,
) -> bool {
    ui.add_enabled(enabled, egui::Button::new(text))
        .on_hover_text(tip)
        .on_disabled_hover_text(disabled_tip)
        .clicked()
}

pub(super) fn quiet_button(ui: &mut egui::Ui, text: &str, tip: &str) -> bool {
    ui.add(egui::Button::new(RichText::new(text).color(MUTED)).frame(false))
        .on_hover_text(tip)
        .clicked()
}

pub(super) fn pill(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.into(), medium_font(12.0), color);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(galley.size().x + 17.0, 22.0), egui::Sense::hover(),
    );
    ui.painter().rect_filled(rect, 6, color.gamma_multiply(0.13));
    ui.painter().galley(rect.center() - galley.size() * 0.5, galley, color);
    response
}

/// Sidebar navigation shares one baseline. Leave more room for the active label
/// in the four-tab scene browser, where the other tabs collapse to icons.
pub(super) fn panel_tabs(ui: &mut egui::Ui, current: &mut usize, tabs: &[(String, &str)]) {
    let width = ui.available_width();
    let count = tabs.len() as f32;
    let extra = if tabs.len() > 2 { 50.0 } else { 0.0 };
    let active = *current;
    let row = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.spacing_mut().button_padding.x = 2.0;
        for (i, (label, tip)) in tabs.iter().enumerate() {
            let selected = active == i;
            let w = (width - extra) / count + if selected { extra } else { 0.0 };
            let font = if !selected && extra > 0.0 { FontId::proportional(18.0) } else { medium_font(14.0) };
            let text = RichText::new(label).font(font).color(if selected { ACCENT } else { MUTED });
            let r = ui.add_sized([w, 38.0], egui::Button::new(text).frame(false).truncate())
                .on_hover_text(*tip);
            if selected || r.hovered() || r.has_focus() {
                ui.painter().rect_filled(
                    egui::Rect::from_min_max(r.rect.left_bottom() - egui::vec2(0.0, 2.0), r.rect.right_bottom()),
                    1, if selected { ACCENT } else { SUBTLE },
                );
            }
            if r.clicked() {
                *current = i;
            }
        }
    });
    let y = row.response.rect.bottom();
    ui.painter().hline(row.response.rect.x_range(), y, egui::Stroke::new(1.0_f32, BORDER));
}

/// A full-width choice strip for sidebar filters and comment scope.
pub(super) fn choice_strip<T: PartialEq + Copy>(
    ui: &mut egui::Ui, value: &mut T, options: &[(T, String, &str)],
) -> bool {
    let mut changed = false;
    egui::Frame::new().fill(FIELD).inner_margin(3).corner_radius(9).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.spacing_mut().button_padding.x = 1.0;
            let w = (ui.available_width() + 2.0) / options.len() as f32 - 2.0;
            let active = *value;
            for (v, name, tip) in options {
                let selected = *v == active;
                let text = RichText::new(name).font(medium_font(13.0))
                    .color(if selected { TEXT } else { MUTED });
                let mut button = egui::Button::new(text).frame(false).truncate();
                if selected {
                    button = button.fill(SELECTED_ROW).stroke(egui::Stroke::NONE);
                }
                let r = ui.add_sized([w, 29.0], button).on_hover_text(*tip);
                if !selected && (r.hovered() || r.has_focus()) {
                    ui.painter().rect_stroke(r.rect, 7, egui::Stroke::new(1.0_f32, SUBTLE), egui::StrokeKind::Inside);
                }
                if r.clicked() && !selected {
                    *value = *v;
                    changed = true;
                }
            }
        });
    });
    changed
}

/// Segmented control: one frame containing mutually exclusive options.
pub(super) fn segmented<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    value: &mut T,
    options: &[(T, String, &str)],
) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .fill(FIELD)
        .corner_radius(8)
        .inner_margin(3)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for (v, label, tip) in options {
                    let selected = *value == *v;
                    let text = if selected {
                        RichText::new(label).color(TEXT)
                    } else {
                        RichText::new(label).color(MUTED)
                    };
                    let mut r = ui.selectable_label(selected, text);
                    if !tip.is_empty() {
                        r = r.on_hover_text(*tip);
                    }
                    if r.clicked() && !selected {
                        *value = *v;
                        changed = true;
                    }
                }
            });
        });
    changed
}

pub(super) fn text_field(
    ui: &mut egui::Ui,
    value: &mut String,
    placeholder: &str,
    width: f32,
) -> egui::Response {
    ui.add(
        egui::TextEdit::singleline(value)
            .hint_text(hint(placeholder))
            .margin(egui::vec2(8.0, 6.0))
            .desired_width(width),
    )
}

pub(super) fn search_field(ui: &mut egui::Ui, value: &mut String, placeholder: &str) {
    ui.horizontal(|ui| {
        let clear = !value.is_empty();
        let reserve = if clear {
            30.0 + ui.spacing().item_spacing.x
        } else {
            0.0
        };
        let width = (ui.available_width() - reserve).max(60.0);
        let response = text_field(ui, value, &icon_text(icon::MAGNIFYING_GLASS, placeholder), width);
        if response.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            value.clear();
        }
        if clear && quiet_button(ui, "×", "Clear search") {
            value.clear();
        }
    });
}

/// Returns whether the text needs more than the collapsed row limit.
pub(super) fn clamped_text(
    ui: &mut egui::Ui,
    text: &str,
    size: f32,
    line_height: f32,
    color: Color32,
    max_rows: usize,
    expanded: bool,
) -> bool {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(size),
            color,
            line_height: Some(line_height),
            ..Default::default()
        },
    );
    job.wrap.max_width = ui.available_width();
    if !expanded {
        job.wrap.max_rows = max_rows;
        job.wrap.overflow_character = Some('…');
    }
    let galley = ui.fonts(|f| f.layout_job(job));
    let elided = galley.elided || galley.rows.len() > max_rows;
    ui.add(egui::Label::new(galley));
    elided
}

/// Single-line truncated label with the full text as tooltip.
pub(super) fn truncated(ui: &mut egui::Ui, text: RichText, full: &str) {
    ui.add(egui::Label::new(text).truncate())
        .on_hover_text(full);
}

pub(super) fn compact_count(n: usize) -> String {
    if n >= 10_000 {
        format!("{}k", n / 1000)
    } else if n >= 1000 {
        format!("{:.1}k", n as f32 / 1000.0)
    } else {
        n.to_string()
    }
}

pub(super) fn ago(elapsed: std::time::Duration) -> String {
    let s = elapsed.as_secs();
    if s < 5 {
        "just now".into()
    } else if s < 60 {
        format!("{s}s ago")
    } else if s < 3600 {
        format!("{}m ago", s / 60)
    } else if s < 86_400 {
        format!("{}h ago", s / 3600)
    } else {
        format!("{}d ago", s / 86_400)
    }
}

/// How long ago something was said; nothing when an older project does not say.
pub(super) fn when(at: u64) -> String {
    if at == 0 {
        return String::new();
    }
    let s = crate::scene::now_seconds().saturating_sub(at);
    // Counting seconds would need a redraw every second.
    if s < 60 { "just now".into() } else { ago(std::time::Duration::from_secs(s)) }
}

pub(super) fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Short and full descriptions of the parts a comment targets.
pub(super) fn comment_targets(c: &SpatialComment) -> (String, String) {
    if let Some(v) = &c.volume {
        // A 3D box target: name it by its label and what it covers, not by region count.
        let mut names: Vec<&str> = Vec::new();
        for t in &c.targets {
            if !names.contains(&t.object_name.as_str()) {
                names.push(&t.object_name);
            }
        }
        let what = if names.is_empty() { "empty space".to_string() } else { names.join(", ") };
        let size = v.half_extents * 2.0;
        let short = if v.label.is_empty() {
            format!("3D box · {what}")
        } else {
            format!("{} · {what}", v.label)
        };
        let full = format!(
            "3D box {:.2} × {:.2} × {:.2} at [{:.2}, {:.2}, {:.2}]\n{what}",
            size.x, size.y, size.z, v.center.x, v.center.y, v.center.z
        );
        return (short, full);
    }
    if c.targets.is_empty() {
        return (c.object_name.clone(), c.object_name.clone());
    }
    let mut names: Vec<&str> = Vec::new();
    for t in &c.targets {
        if !names.contains(&t.object_name.as_str()) {
            names.push(&t.object_name);
        }
    }
    let full = c
        .targets
        .iter()
        .map(|t| {
            let name = if t.label.is_empty() {
                t.object_name.clone()
            } else {
                format!("{} · {}", t.label, t.object_name)
            };
            if t.selected_faces.is_empty() {
                format!("{name} · whole part")
            } else {
                format!(
                    "{} · {}",
                    name,
                    plural(t.selected_faces.len(), "face", "faces")
                )
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let short = if c.targets.len() == 1 && !c.targets[0].label.is_empty() {
        format!("{} · {}", c.targets[0].label, c.targets[0].object_name)
    } else if c.targets.len() > 1 {
        format!(
            "{} on {}",
            plural(c.targets.len(), "region", "regions"),
            names.join(", ")
        )
    } else {
        names.join(", ")
    };
    (short, full)
}

pub(super) fn selection_summary(scene: &Scene) -> Option<String> {
    let selected: Vec<_> = scene
        .objects
        .iter()
        .filter(|o| !o.mesh.selected_faces.is_empty())
        .collect();
    if selected.is_empty() {
        if let Some(v) = &scene.selection_volume {
            return Some(if v.label.is_empty() {
                "3D box · empty space".to_string()
            } else {
                format!("3D box · {} · empty space", v.label)
            });
        }
        return scene
            .active_object()
            .map(|o| format!("{} · whole part", o.name));
    }
    let faces: usize = selected.iter().map(|o| o.mesh.selected_faces.len()).sum();
    if selected.len() == 1 {
        Some(format!(
            "{} · {}",
            selected[0].name,
            plural(faces, "face", "faces")
        ))
    } else {
        Some(format!(
            "{} on {}",
            plural(faces, "face", "faces"),
            plural(selected.len(), "part", "parts")
        ))
    }
}

pub(super) struct RowResponse {
    pub(super) clicked: bool,
    pub(super) double_clicked: bool,
    pub(super) toggle_visibility: bool,
    pub(super) show_comments: bool,
}

/// A small cube in the colour of a part.
pub(super) fn cube_mark(p: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let pt = |x: f32, y: f32| center + egui::vec2(x, y) * size;
    let (l, r) = (pt(-0.88, -0.48), pt(0.88, -0.48));
    let bottom = pt(0.0, 1.0);
    let face = |points, fill| p.add(egui::Shape::convex_polygon(points, fill, egui::Stroke::NONE));
    face(vec![l, center, bottom, pt(-0.88, 0.50)], color);
    face(vec![center, r, pt(0.88, 0.50), bottom], color.lerp_to_gamma(Color32::BLACK, 0.38));
    face(vec![l, pt(0.0, -1.0), r, center], color.lerp_to_gamma(Color32::WHITE, 0.35));
}

/// Compact outliner row: visibility eye, truncated name, face count and open-feedback badge.
pub(super) fn part_row(
    ui: &mut egui::Ui,
    name: &str,
    faces: usize,
    open_comments: usize,
    visible: bool,
    selected: bool,
    swatch: [f32; 3],
) -> RowResponse {
    let height = 35.0;
    let (rect, row) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::click(),
    );
    let eye_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 17.0, rect.center().y),
        egui::vec2(28.0, 26.0),
    );
    let eye = ui
        .interact(eye_rect, row.id.with("visibility"), egui::Sense::click())
        .on_hover_text(if visible { "Hide part" } else { "Show part" });
    let row = row.on_hover_ui(|ui| {
        ui.label(semibold(name, 14.0));
        ui.label(small_muted(format!(
            "{} faces{}",
            faces,
            if open_comments > 0 {
                format!(" · {} open", plural(open_comments, "comment", "comments"))
            } else {
                String::new()
            }
        )));
        ui.label(small_muted("Click to select · double-click to frame"));
    });

    let painter = ui.painter();
    let bg = if selected {
        SELECTED_ROW
    } else if row.hovered() {
        HOVER_ROW
    } else {
        Color32::TRANSPARENT
    };
    painter.rect_filled(rect, 6, bg);
    if selected {
        painter.rect_filled(
            egui::Rect::from_min_size(
                rect.left_top() + egui::vec2(0.0, 7.0),
                egui::vec2(3.0, height - 14.0),
            ),
            2,
            ACCENT,
        );
    }

    let c = eye_rect.center();
    let eye_color = if eye.hovered() {
        TEXT
    } else if visible {
        SUBTLE
    } else {
        Color32::from_rgb(85, 90, 114)
    };
    painter.text(
        c,
        egui::Align2::CENTER_CENTER,
        if visible { icon::EYE } else { icon::EYE_SLASH },
        FontId::proportional(15.0),
        eye_color,
    );
    // Material colour swatch.
    let sw = egui::pos2(rect.left() + 41.0, rect.center().y);
    let to8 = |v: f32| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8;
    let mut col = Color32::from_rgb(to8(swatch[0]), to8(swatch[1]), to8(swatch[2]));
    if !visible {
        col = col.gamma_multiply(0.35);
    }
    cube_mark(painter, sw, 7.5, col);

    let mut right = rect.right() - 8.0;
    let mut show_comments = false;
    if open_comments > 0 {
        let g = painter.layout_no_wrap(open_comments.to_string(), medium_font(12.0), ACCENT);
        let w = g.size().x + 12.0;
        let badge = egui::Rect::from_min_max(
            egui::pos2(right - w, rect.center().y - 9.0),
            egui::pos2(right, rect.center().y + 9.0),
        );
        let button = ui.interact(badge.expand(4.0), row.id.with("comments"), egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Show open comments on this part");
        show_comments = button.clicked();
        painter.rect_filled(badge, 6, ACCENT.gamma_multiply(if button.hovered() { 0.34 } else { 0.15 }));
        painter.galley(badge.center() - g.size() * 0.5, g, ACCENT);
        right = badge.left() - 8.0;
    }
    let count = painter.layout_no_wrap(compact_count(faces), FontId::proportional(12.0), SUBTLE);
    let count_w = count.size().x;
    painter.galley(
        egui::pos2(right - count_w, rect.center().y - count.size().y * 0.5),
        count,
        SUBTLE,
    );
    right -= count_w + 10.0;

    let name_left = rect.left() + 54.0;
    let mut job = egui::text::LayoutJob::single_section(
        name.to_owned(),
        egui::TextFormat {
            font_id: FontId::proportional(14.0),
            color: if !visible {
                SUBTLE
            } else if selected {
                TEXT
            } else {
                Color32::from_rgb(213, 215, 232)
            },
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - name_left).max(12.0));
    let galley = ui.fonts(|f| f.layout_job(job));
    ui.painter().galley(
        egui::pos2(name_left, rect.center().y - galley.size().y * 0.5),
        galley,
        TEXT,
    );

    RowResponse {
        clicked: row.clicked(),
        double_clicked: row.double_clicked(),
        toggle_visibility: eye.clicked(),
        show_comments,
    }
}

/// Representative display colour: base tint times the average vertex colour.
pub(super) fn swatch_color(obj: &crate::scene::SceneObject) -> [f32; 3] {
    let colors = &obj.mesh.colors;
    if colors.is_empty() {
        return obj.color;
    }
    let step = (colors.len() / 64).max(1);
    let mut sum = [0.0f32; 3];
    let mut n = 0.0;
    for c in colors.iter().step_by(step) {
        for k in 0..3 {
            sum[k] += c[k];
        }
        n += 1.0;
    }
    [
        obj.color[0] * sum[0] / n,
        obj.color[1] * sum[1] / n,
        obj.color[2] * sum[2] / n,
    ]
}


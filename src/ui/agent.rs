//! Shows what the agent is doing: in the header, on a card in the feedback panel, on the
//! comments and pins it works on, in the status bar and in the window title.
use super::feedback::{latest_reply, ready_revision};
use super::*;
use crate::agent_activity::{Presence, Work};
use serde_json::json;
use std::time::Duration;

/// Seconds between two frames of the moving dots. Slow, because each one draws the scene again.
const BEAT: f64 = 0.4;

/// "24s", "3m 05s" or "1h 12m".
pub(super) fn span(d: Duration) -> String {
    match d.as_secs() {
        s @ 0..60 => format!("{s}s"),
        s @ 60..3600 => format!("{}m {:02}s", s / 60, s % 60),
        s => format!("{}h {:02}m", s / 3600, s / 60 % 60),
    }
}

/// Counts 0, 1, 2 while something is going on, and keeps the window drawing.
fn beat(ctx: &egui::Context) -> usize {
    ctx.request_repaint_after(Duration::from_secs_f64(BEAT));
    (ctx.input(|i| i.time) / BEAT) as usize % 3
}

/// Three dots that take turns, so a long wait does not look like a frozen window.
fn dots(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(19.0, 14.0), egui::Sense::hover());
    let on = beat(ui.ctx());
    for i in 0..3 {
        let at = rect.left_center() + egui::vec2(3.0 + 6.5 * i as f32, 0.0);
        ui.painter().circle_filled(at, if i == on { 2.7 } else { 2.0 }, color.gamma_multiply(if i == on { 1.0 } else { 0.4 }));
    }
}

/// What it says it does, or else what its last call did.
fn doing(w: &Work) -> Option<&str> {
    w.note.as_ref().map(|n| n.text.as_str()).or(w.doing.as_deref())
}

/// The agent in one line for the status bar, and the colour that goes with it.
pub(super) fn summary(scene: &Scene, state: &UiState) -> (String, Color32) {
    match state.agent.presence(scene) {
        Presence::Working(w) => {
            let mut text = format!("Agent · {}", w.phase.label());
            text.extend(doing(&w).map(|d| format!(" · {}", d.chars().take(60).collect::<String>())));
            (format!("{text} · {}", span(w.since)), ACCENT)
        }
        Presence::Quiet(quiet, _) => (format!("No sign of the agent for {}", span(quiet)), WARN),
        _ if ready_revision(scene).is_some() => ("Revision ready for your review".into(), READY),
        Presence::Listening => ("Agent listening for feedback".into(), INFO),
        Presence::Idle(t) => (format!("Agent idle · last seen {}", ago(t)), SUBTLE),
        Presence::Absent => ("No agent connected".into(), SUBTLE),
    }
}

/// When `summary` next changes on its own, without any input.
pub fn changes_in(scene: &Scene, state: &UiState) -> Option<Duration> {
    match state.agent.presence(scene) {
        Presence::Absent => None,
        // The dots redraw the window while they are on screen; the status bar counts seconds.
        Presence::Listening | Presence::Working(_) | Presence::Quiet(..) => Some(Duration::from_secs(1)),
        Presence::Idle(t) => Some(Duration::from_secs(if t.as_secs() < 60 { 1 } else { 30 })),
    }
}

/// The button in the header: one or two words, and a click leads to what they are about.
pub(super) fn header_button(ui: &mut egui::Ui, scene: &Scene, state: &mut UiState, comparing: bool) {
    let presence = state.agent.presence(scene);
    let work = presence.work().cloned();
    let ready = if work.is_some() { None } else { ready_revision(scene) };
    // A question waits in a thread the user may not be looking at.
    let replied = if work.is_some() || ready.is_some() { None } else { latest_reply(scene) };
    let waiting = scene.comments.iter().any(|c| feedback::Stage::of(c) == feedback::Stage::Sent);
    let (glyph, word, color) = match &presence {
        Presence::Working(w) => (icon::ROBOT, w.phase.label(), ACCENT),
        Presence::Quiet(..) => (icon::WARNING, "Agent is silent", WARN),
        _ if ready.is_some() => (icon::GIT_DIFF, "Review ready", READY),
        _ if replied.is_some() => (icon::CHAT_CIRCLE_TEXT, "Agent replied", READY),
        Presence::Listening => (icon::ROBOT, "Listening", INFO),
        // Only worth a word when somebody is waiting for it.
        _ if waiting => (icon::PLUGS, "No agent", WARN),
        _ => return,
    };
    let label = if ui.available_width() < 420.0 { glyph.to_string() } else { icon_text(glyph, word) };
    // The header is laid out from right to left, so the dots come first.
    if matches!(presence, Presence::Working(_)) {
        dots(ui, color);
    }
    let button = egui::Button::new(RichText::new(label).font(medium_font(13.0)).color(color))
        .fill(color.gamma_multiply(0.10))
        .stroke(egui::Stroke::NONE);
    let resp = ui.add(button).on_hover_ui(|ui| {
        ui.set_max_width(380.0);
        match replied {
            Some(c) => ui.label(format!("The agent wrote in comment #{:02}", c.id)),
            None if waiting && matches!(presence, Presence::Absent | Presence::Idle(_)) => {
                ui.label("Your comments are saved. An agent gets them as soon as it listens.")
            }
            None => ui.label(summary(scene, state).0),
        };
        recent(ui, state, 6);
    });
    if resp.clicked() {
        match (ready, replied, work.and_then(|w| w.comments.first().copied())) {
            (Some(r), ..) if comparing => state.show_review(r.id),
            (Some(r), ..) => state.start_review(r.id),
            (_, Some(c), _) => state.show_thread(scene, c.id),
            (.., Some(id)) => state.show_thread(scene, id),
            _ => {
                state.review_tab = 0;
                state.feedback.composing = false;
            }
        }
    }
}

/// The latest steps of the agent, newest first.
pub(super) fn recent(ui: &mut egui::Ui, state: &UiState, count: usize) {
    for s in state.agent.steps().take(count) {
        step_line(ui, s, true);
    }
}

fn step_line(ui: &mut egui::Ui, s: &crate::agent_activity::Step, with_time: bool) {
    let (glyph, color) = match (&s.problem, s.said) {
        (Some(_), _) => (icon::WARNING, WARN),
        (None, true) => (icon::CHAT_CIRCLE_TEXT, INFO),
        (None, false) => (icon::CHECK, READY),
    };
    let mut text = s.text.clone();
    if s.times > 1 {
        text += &format!(" ×{}", s.times);
    }
    if s.problem.is_some() {
        text += " · did not work";
    }
    let row = egui::vec2(ui.available_width(), 17.0);
    ui.allocate_ui_with_layout(row, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new(glyph).size(12.0).color(color));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if with_time {
                ui.label(RichText::new(ago(s.at.elapsed())).small().color(SUBTLE));
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                truncated(ui, small_muted(&text), s.problem.as_deref().unwrap_or(&text));
            });
        });
    });
}

/// The card at the top of the feedback panel while the agent is at work.
pub(super) fn card_now(ui: &mut egui::Ui, scene: &Scene, state: &mut UiState) {
    let presence = state.agent.presence(scene);
    let Some(w) = presence.work() else {
        return;
    };
    let quiet = match &presence {
        Presence::Quiet(t, _) => Some(*t),
        _ => None,
    };
    let color = if quiet.is_some() { WARN } else { ACCENT };
    card()
        .stroke(egui::Stroke::new(1.0_f32, color.gamma_multiply(0.5)))
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                let title = match quiet {
                    Some(t) => icon_text(icon::WARNING, &format!("No sign of the agent for {}", span(t))),
                    None => icon_text(icon::ROBOT, w.phase.label()),
                };
                ui.label(semibold(title, 14.0).color(color));
                if quiet.is_none() {
                    dots(ui, color);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(span(w.since)).small().color(MUTED)).on_hover_text("Since the agent picked this up");
                });
            });
            if let Some(text) = doing(w) {
                clamped_text(ui, text, 15.0, 20.0, TEXT, 2, false);
            }
            if let Some((step, steps)) = w.note.as_ref().and_then(|n| n.step) {
                progress(ui, step, steps, color);
            }
            for c in w.comments.iter().take(3).filter_map(|id| scene.comments.iter().find(|c| c.id == *id)) {
                let line = icon_text(icon::CHAT_TEXT, &format!("#{:02}  {}", c.id, c.comment.lines().next().unwrap_or("")));
                let link = egui::Label::new(small_muted(line)).truncate().sense(egui::Sense::click());
                if ui.add(link).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Open this comment").clicked() {
                    state.show_thread(scene, c.id);
                }
            }
            if quiet.is_some() {
                let text = "It may still be thinking. If its session has ended, your comments stay here for the next one.";
                ui.add(egui::Label::new(small_muted(text)).wrap());
            }
            // What the headline already says is not repeated.
            let headline = doing(w);
            let done: Vec<_> = state.agent.steps_now().filter(|s| !s.said && Some(s.text.as_str()) != headline).take(3).cloned().collect();
            for s in done.iter().rev() {
                step_line(ui, s, false);
            }
            if let Some(BusyOperation { started, can_cancel, .. }) = state.busy_operation.clone().filter(|_| state.agent.is_running()) {
                ui.horizontal(|ui| {
                    let step = w.doing.as_deref().unwrap_or("This step");
                    ui.label(small_muted(format!("{step} · {:.0}s", started.elapsed().as_secs_f32())));
                    if can_cancel
                        && ui.button("Cancel operation").on_hover_text("Discard this operation's result; your live scene stays unchanged").clicked()
                    {
                        action(state, "cancel_operation", json!({}));
                    }
                });
            }
        });
    ui.add_space(4.0);
}

fn progress(ui: &mut egui::Ui, step: u64, steps: u64, color: Color32) {
    if steps == 0 {
        return;
    }
    ui.horizontal(|ui| {
        ui.label(small_muted(format!("Step {step} of {steps}")));
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(0.0), 4.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 2, BORDER);
        // The current step counts half: it has begun, but is not done.
        let share = (step as f32 - 0.5) / steps as f32;
        ui.painter().rect_filled(rect.with_max_x(rect.left() + rect.width() * share.clamp(0.0, 1.0)), 2, color);
    });
}

/// How a comment stands, with what the agent did with it since it was sent.
pub(super) fn badge(state: &UiState, c: &SpatialComment) -> (&'static str, Color32) {
    match feedback::Stage::of(c) {
        feedback::Stage::Sent if state.agent.has_read(c) => ("Read by the agent", INFO),
        stage => stage.badge(),
    }
}

/// On the comment the agent is on right now: what it does and for how long.
pub(super) fn live_line(ui: &mut egui::Ui, presence: &Presence, id: u64) {
    let Some(w) = presence.work().filter(|w| w.comments.contains(&id)) else {
        return;
    };
    let row = egui::vec2(ui.available_width(), 18.0);
    ui.allocate_ui_with_layout(row, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        match presence {
            Presence::Quiet(t, _) => {
                ui.label(semibold(icon_text(icon::WARNING, &format!("Silent for {}", span(*t))), 13.0).color(WARN));
            }
            _ => {
                dots(ui, ACCENT);
                ui.label(semibold(w.phase.label(), 13.0).color(ACCENT));
                ui.label(small_muted(span(w.since)));
            }
        }
    });
}

/// The phase to write on a pin, and whether its outline is bold in this beat.
pub(super) fn on_pin(ctx: &egui::Context, presence: &Presence, comments: &[&SpatialComment]) -> Option<(&'static str, bool)> {
    let Presence::Working(w) = presence else {
        return None;
    };
    let here = comments.iter().any(|c| w.comments.contains(&c.id));
    here.then(|| (w.phase.label(), beat(ctx) == 0))
}

/// Whether what was sent has reached the agent, and when it gets to it.
pub(super) fn delivery(ui: &mut egui::Ui, scene: &Scene, state: &mut UiState) {
    let sent = || scene.comments.iter().filter(|c| feedback::Stage::of(c) == feedback::Stage::Sent);
    if sent().next().is_none() {
        return;
    }
    let presence = state.agent.presence(scene);
    let all_read = sent().all(|c| state.agent.has_read(c));
    // The comment in a revision is in the same list, above these.
    let on = presence.work().map(|w| &w.comments[..]).unwrap_or_default();
    let first: Vec<_> = on.iter().filter(|id| sent().all(|c| c.id != **id)).map(|id| format!("#{id:02}")).collect();
    let (glyph, text, color) = match (&presence, ready_revision(scene)) {
        (_, Some(r)) => (icon::HOURGLASS, format!("The agent can start on these once you have reviewed “{}”.", r.label), READY),
        // The card above says it.
        (Presence::Quiet(..), _) => return,
        (Presence::Working(_), _) if !first.is_empty() => {
            (icon::HOURGLASS, format!("Working on {} first, then the others", first.join(", ")), MUTED)
        }
        (Presence::Working(_), _) if !all_read => (icon::HOURGLASS, "The agent is busy. It gets these next.".into(), MUTED),
        (Presence::Listening, _) if !all_read => (icon::ROBOT, "Agent listening".into(), MUTED),
        (Presence::Working(_) | Presence::Listening, _) => (icon::CHECKS, "The agent has read these".into(), MUTED),
        _ if all_read => (icon::PLUGS, "The agent read these and left. The next one gets them again.".into(), WARN),
        _ => (icon::PLUGS, "No agent is listening yet. It gets these as soon as one is.".into(), WARN),
    };
    ui.add(egui::Label::new(RichText::new(icon_text(glyph, &text)).small().color(color)).wrap())
        .on_hover_text("Agents pick up comments with the wait_for_feedback tool.");
    invite(ui, state, &presence);
}

/// When nobody is there: the words that make an agent listen, and keep listening.
pub(super) fn invite(ui: &mut egui::Ui, state: &mut UiState, presence: &Presence) {
    if !matches!(presence, Presence::Absent | Presence::Idle(_)) {
        return;
    }
    let text = RichText::new(icon_text(icon::COPY, "Copy what to tell your agent")).font(medium_font(13.0)).color(ACCENT);
    let resp = ui.add(egui::Button::new(text).frame(false)).on_hover_ui(|ui| {
        ui.set_max_width(320.0);
        ui.label(crate::listen::START);
        ui.label(small_muted("Say it once: the agent then takes every comment you send. In Claude Code you can also type /mcp__rust-modeler__listen."));
    });
    if resp.clicked() {
        ui.ctx().copy_text(crate::listen::START.into());
        let text = "Copied. Paste it into your agent.".to_string();
        state.toast = Some(Toast { text, shown: std::time::Instant::now(), undo_id: None, deleted: None });
    }
}

/// What the task bar shows, for a user who is in another program meanwhile.
pub fn window_title(scene: &Scene, state: &UiState) -> String {
    let now = match state.agent.presence(scene) {
        Presence::Working(w) => match w.comments[..] {
            [id] => Some(format!("Working on #{id:02}")),
            _ => Some("Agent working".into()),
        },
        Presence::Quiet(..) => Some("Agent is silent".into()),
        _ if ready_revision(scene).is_some() => Some("Ready for your review".into()),
        _ => latest_reply(scene).map(|c| format!("The agent wrote in #{:02}", c.id)),
    };
    match now {
        Some(now) => format!("{now} · Spatial Studio"),
        None => "Spatial Studio · AI 3D Review".into(),
    }
}

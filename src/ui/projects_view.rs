//! Full-window Projects switcher screen.
use super::*;

/// How long ago a file changed, from its modification time.
pub(super) fn modified_ago(seconds: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    ago(std::time::Duration::from_secs(now.saturating_sub(seconds)))
}

pub(super) const PROJECT_CARD: egui::Vec2 = egui::vec2(232.0, 236.0);

/// The Projects screen: start a project by name, or click one to switch to it. Projects made
/// here live in the projects folder and the one being left is saved first, so nothing asks
/// for a file path or a confirmation.
pub(super) fn draw_projects_view(ctx: &egui::Context, scene: &Scene, state: &mut UiState, comparing: bool) {
    use serde_json::json;
    if !state.projects.open {
        return;
    }
    let dir = crate::project::projects_dir();
    ctx.request_repaint_after(RESCAN);
    if state.projects.scanned.is_none_or(|t| t.elapsed() >= RESCAN) {
        state.projects.list = std::sync::Arc::new(crate::project::list_projects(&dir));
        state.projects.scanned = Some(std::time::Instant::now());
    }
    let projects = state.projects.list.clone();
    let reviewing = scene.revisions.iter().any(|r| {
        matches!(r.status, RevisionStatus::ReadyForReview | RevisionStatus::InProgress)
    });
    // Switching is blocked while a revision is open, exactly as the commands are.
    let blocked = if comparing {
        Some("Return to the live scene before switching projects.")
    } else if reviewing {
        Some("Accept, revert or cancel the pending revision before switching projects.")
    } else {
        None
    };
    let screen = ctx.screen_rect();
    let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    let mut close = false;
    let mut rescan = false;

    egui::Area::new("projects_view".into())
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, scrim) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
            ui.painter().rect_filled(rect, 0, Color32::from_black_alpha(170));
            let panel = egui::Rect::from_center_size(
                screen.center(),
                egui::vec2((screen.width() - 64.0).min(1060.0), screen.height() - 72.0),
            );
            ui.interact(panel, ui.id().with("projects_panel"), egui::Sense::click());
            ui.painter().rect(panel, 14, PANEL, egui::Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
            close |= scrim.clicked();

            let inner = panel.shrink(18.0);
            let mut top = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(egui::Rect::from_min_size(inner.min, egui::vec2(inner.width(), 34.0)))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            top.label(RichText::new(icon::FOLDERS).size(22.0).color(ACCENT));
            top.heading("Projects");
            top.label(small_muted(plural(projects.len(), "project", "projects")));
            top.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close |= icon_button(ui, icon::X, "Close  ·  Esc", false, true).clicked();
                ui.allocate_ui(egui::vec2(260.0, 32.0), |ui| {
                    search_field(ui, &mut state.projects.search, "Search projects…");
                });
            });
            let body = egui::Rect::from_min_max(egui::pos2(inner.left(), inner.top() + 48.0), inner.max);
            ui.painter().line_segment(
                [egui::pos2(panel.left(), body.top() - 8.0), egui::pos2(panel.right(), body.top() - 8.0)],
                egui::Stroke::new(1.0_f32, BORDER),
            );
            let mut content = ui.new_child(
                egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)),
            );
            egui::ScrollArea::vertical()
                .id_salt("projects_scroll")
                .auto_shrink([false, false])
                .show(&mut content, |ui| {
                    if let Some(reason) = blocked {
                        ui.label(RichText::new(reason).color(WARN));
                        ui.add_space(6.0);
                    }
                    // ---- Start a new project: a name is all it takes.
                    eyebrow(ui, "New project");
                    let mut create = false;
                    ui.horizontal(|ui| {
                        let field = text_field(ui, &mut state.projects.new_name, "Project name, e.g. Castle", 320.0);
                        if std::mem::take(&mut state.projects.focus_new) {
                            field.request_focus();
                        }
                        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let ok = blocked.is_none();
                        create = (primary(ui, &icon_text(icon::PLUS, "Create"), ok) || (enter && ok)) && ok;
                    });
                    let place = ui.scope(|ui| {
                        ui.set_max_width(376.0);
                        let (collection, folder) = (&mut state.projects.collection, &mut state.projects.folder);
                        library_place_fields(ui, &state.library.collections, collection, folder, "Collection in the library (optional)")
                    });
                    if create {
                        action(
                            state,
                            "new_project",
                            json!({
                                "name": state.projects.new_name.trim(),
                                "collection": Some(place.inner).filter(|place| !place.is_empty()),
                                "save": true,
                                "save_current": true,
                                "thumbnail": true,
                            }),
                        );
                        state.projects.new_name.clear();
                        close = true;
                    }
                    ui.label(small_muted(
                        "Starts empty. Your first Save also puts it in the library. The project you are leaving is saved first.",
                    ));
                    ui.add_space(14.0);

                    // ---- Existing projects, most recent first.
                    eyebrow(ui, "Your projects");
                    let search = state.projects.search.trim().to_lowercase();
                    let shown: Vec<&crate::project::ProjectInfo> = projects
                        .iter()
                        .filter(|p| search.is_empty() || p.name.to_lowercase().contains(&search))
                        .collect();
                    if shown.is_empty() {
                        ui.label(small_muted(if projects.is_empty() {
                            "No projects yet. Name one above to start."
                        } else {
                            "No projects match your search."
                        }));
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(12.0, 12.0);
                        for project in shown {
                            let current = scene.project_path.as_deref()
                                .is_some_and(|path| crate::project::same_project(path, &project.path));
                            match project_card(ui, state, project, current, blocked.is_some()) {
                                Some(true) => {
                                    action(
                                        state,
                                        "open_project",
                                        json!({ "path": project.path, "save_current": true, "thumbnail": true }),
                                    );
                                    close = true;
                                }
                                Some(false) => {
                                    match crate::project::delete_project(&dir, project) {
                                        Ok(()) => {
                                            state.status_message = if project.managed {
                                                format!("Moved “{}” to the projects trash", project.name)
                                            } else {
                                                format!("Removed “{}” from the list; the file was not touched", project.name)
                                            };
                                        }
                                        Err(e) => state.last_error = Some(e),
                                    }
                                    rescan = true;
                                }
                                None => {}
                            }
                        }
                    });
                    ui.add_space(16.0);

                    // ---- A project file somewhere else.
                    eyebrow(ui, "Open a project file from somewhere else");
                    ui.horizontal(|ui| {
                        let field = text_field(ui, &mut state.projects.other_path, "~/path/to/project.spatial.json", 420.0);
                        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        let path = expand_home(&state.projects.other_path);
                        let ok = blocked.is_none() && !path.is_empty();
                        if (tool_button(ui, "Open", ok, "Open this file; it then stays in the list above", "Type the file's path") || (enter && ok)) && ok {
                            action(state, "open_project", json!({ "path": path, "save_current": true, "thumbnail": true }));
                            state.projects.other_path.clear();
                            close = true;
                        }
                    });
                    ui.add_space(10.0);
                    let folder = dir.to_string_lossy();
                    truncated(ui, small_muted(format!("Projects are stored in {folder}")), &folder);
                });
        });

    if rescan {
        state.projects.scanned = None;
    }
    if (escape && !state.palette_open) || close {
        state.projects.open = false;
    }
}

/// One project. `Some(true)` = open it, `Some(false)` = delete it (already confirmed).
pub(super) fn project_card(
    ui: &mut egui::Ui,
    state: &mut UiState,
    project: &crate::project::ProjectInfo,
    current: bool,
    blocked: bool,
) -> Option<bool> {
    let armed = state
        .projects
        .confirm_delete
        .as_ref()
        .is_some_and(|(path, at)| *path == project.path && at.elapsed().as_secs_f32() < 4.0);
    let (rect, card) = ui.allocate_exact_size(PROJECT_CARD, egui::Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    let can_open = !current && !blocked;
    ui.painter().rect(
        rect,
        10,
        if hovered && can_open { CARD_HI } else { CARD },
        egui::Stroke::new(
            1.0_f32,
            if current { ACCENT.gamma_multiply(0.7) } else if hovered && can_open { ACCENT.gamma_multiply(0.45) } else { BORDER },
        ),
        egui::StrokeKind::Inside,
    );
    let inner = rect.shrink(8.0);
    let thumb = egui::Rect::from_min_size(inner.min, egui::vec2(inner.width(), inner.width() * 0.75));
    ui.painter().rect_filled(thumb, 6, FIELD);
    // The picture is replaced on every save, so its cache key carries the project's time.
    let texture = project.thumbnail.as_ref().and_then(|path| {
        let key = format!("{path}#{}", project.modified);
        state
            .screenshot_cache
            .entry(key.clone())
            .or_insert_with(|| {
                let image = image::open(path).map_err(|e| e.to_string())?.into_rgba8();
                let pixels = egui::ColorImage::from_rgba_unmultiplied(
                    [image.width() as usize, image.height() as usize],
                    image.as_raw(),
                );
                Ok(ui.ctx().load_texture(key, pixels, egui::TextureOptions::LINEAR))
            })
            .clone()
            .ok()
    });
    match texture {
        Some(texture) => egui::Image::new(&texture).corner_radius(6).paint_at(ui, thumb),
        None => {
            ui.painter().text(thumb.center(), egui::Align2::CENTER_CENTER, icon::CUBE, FontId::proportional(40.0), SUBTLE);
        }
    }
    let delete = if armed {
        (
            icon::TRASH,
            if project.managed { "Click again to move this project to the projects trash" } else { "Click again to remove it from this list" },
            DANGER,
        )
    } else {
        (
            icon::TRASH,
            if project.managed { "Delete this project" } else { "Remove from this list (the file stays where it is)" },
            SUBTLE,
        )
    };
    let strip = egui::Rect::from_min_max(egui::pos2(inner.left(), inner.bottom() - 28.0), inner.max);
    let (pressed, right) = if current { (None, strip.right()) } else { row_buttons(ui, strip, card.id, &[delete]) };
    let p = ui.painter().with_clip_rect(inner);
    p.text(
        egui::pos2(inner.left() + 2.0, thumb.bottom() + 16.0),
        egui::Align2::LEFT_CENTER,
        &project.name,
        medium_font(14.0),
        TEXT,
    );
    let p = ui.painter().with_clip_rect(egui::Rect::from_min_max(strip.min, egui::pos2(right - 4.0, strip.bottom())));
    if current {
        p.text(
            egui::pos2(inner.left() + 2.0, strip.center().y),
            egui::Align2::LEFT_CENTER,
            icon_text(icon::CHECK_CIRCLE, "Open now"),
            medium_font(12.0),
            ACCENT,
        );
    } else {
        p.text(
            egui::pos2(inner.left() + 2.0, strip.center().y),
            egui::Align2::LEFT_CENTER,
            format!("Edited {}", modified_ago(project.modified)),
            FontId::proportional(11.5),
            SUBTLE,
        );
    }
    let card = card.on_hover_ui(|ui| {
        ui.label(semibold(&project.name, 13.5));
        ui.label(small_muted(&project.path));
        ui.label(small_muted(if current {
            "This project is open now."
        } else if blocked {
            "Finish the open revision before switching."
        } else {
            "Click to switch to it. The current project is saved first."
        }));
    });
    if pressed == Some(0) {
        if armed {
            state.projects.confirm_delete = None;
            return Some(false);
        }
        state.projects.confirm_delete = Some((project.path.clone(), std::time::Instant::now()));
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(4));
        return None;
    }
    (card.clicked() && can_open).then_some(true)
}


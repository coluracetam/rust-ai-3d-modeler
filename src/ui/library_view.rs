//! Asset library tab, full-window library view, save/export forms and pickers.
use super::*;

/// Text field with a menu of existing names to pick from.
pub(super) fn name_with_choices(ui: &mut egui::Ui, value: &mut String, placeholder: &str, choices: &[String]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let width = (ui.available_width() - 56.0).max(60.0);
        text_field(ui, value, placeholder, width);
        ui.add_enabled_ui(!choices.is_empty(), |ui| {
            crate::viewport_input::menu_button(ui, icon::CARET_DOWN, |ui| {
                for choice in choices {
                    if ui.button(choice).clicked() {
                        *value = choice.clone();
                        ui.close_menu();
                    }
                }
            })
            .response
            .on_hover_text("Pick an existing one")
            .on_disabled_hover_text("Nothing to pick yet; type a new name");
        });
    });
}

/// Small glyph buttons painted at the right edge of `rect`. Returns the pressed one and the
/// x where the buttons start.
pub(super) fn row_buttons(
    ui: &egui::Ui,
    rect: egui::Rect,
    id: egui::Id,
    buttons: &[(&str, &str, Color32)],
) -> (Option<usize>, f32) {
    let mut pressed = None;
    let mut left = rect.right() - 2.0;
    for (i, (glyph, tip, color)) in buttons.iter().enumerate().rev() {
        let button = egui::Rect::from_min_max(
            egui::pos2(left - 26.0, rect.center().y - 13.0),
            egui::pos2(left, rect.center().y + 13.0),
        );
        left -= 26.0;
        let r = ui
            .interact(button, id.with(("button", i)), egui::Sense::click())
            .on_hover_text(*tip);
        if r.hovered() {
            ui.painter().rect_filled(button, 6, Color32::from_rgb(53, 55, 78));
        }
        ui.painter().text(
            button.center(),
            egui::Align2::CENTER_CENTER,
            *glyph,
            FontId::proportional(15.0),
            if r.hovered() && *color == SUBTLE { TEXT } else { *color },
        );
        if r.clicked() {
            pressed = Some(i);
        }
    }
    (pressed, left)
}

/// Row of a collection or folder. `collapsed` draws a fold caret; `selected` highlights it (the
/// library view's navigation). Returns (row clicked, pressed button).
pub(super) fn folder_row(
    ui: &mut egui::Ui,
    indent: f32,
    collapsed: Option<bool>,
    selected: bool,
    glyph: &str,
    name: &str,
    count: usize,
    buttons: &[(&str, &str, Color32)],
) -> (bool, Option<usize>) {
    let (rect, row) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 6, SELECTED_ROW);
    } else if row.hovered() {
        ui.painter().rect_filled(rect, 6, HOVER_ROW);
    }
    let (pressed, right) = row_buttons(ui, rect, row.id, buttons);
    let p = ui.painter().with_clip_rect(rect);
    let child = glyph == icon::FOLDER_OPEN;
    let mut x = rect.left() + 6.0 + indent;
    if let Some(collapsed) = collapsed {
        p.text(
            egui::pos2(x, rect.center().y),
            egui::Align2::LEFT_CENTER,
            if collapsed { icon::CARET_RIGHT } else { icon::CARET_DOWN },
            FontId::proportional(12.0),
            MUTED,
        );
        x += 18.0;
    }
    p.text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        glyph,
        FontId::proportional(15.0),
        if selected { ACCENT } else if child { SUBTLE } else { MUTED },
    );
    let count_text = p.text(
        egui::pos2(right - 6.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        count.to_string(),
        FontId::proportional(11.5),
        SUBTLE,
    );
    p.with_clip_rect(egui::Rect::from_min_max(rect.min, egui::pos2(count_text.left() - 6.0, rect.bottom())))
        .text(
            egui::pos2(x + 22.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            name,
            if child { FontId::proportional(13.0) } else { medium_font(13.5) },
            TEXT,
        );
    (row.clicked() && pressed.is_none(), pressed)
}

/// Inline "name a new folder" row with a `verb` button. `Some(true)` = do it, `Some(false)` = cancel.
pub(super) fn new_folder_row(ui: &mut egui::Ui, draft: &mut String, placeholder: &str, verb: &str) -> Option<bool> {
    let mut result = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let width = (ui.available_width() - 110.0).max(60.0);
        let field = text_field(ui, draft, placeholder, width);
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let ready = !draft.trim().is_empty();
        if (tool_button(ui, verb, ready, "Or press Enter", "Type a name first") || (enter && ready))
            && ready
        {
            result = Some(true);
        }
        if quiet_button(ui, "×", "Cancel") {
            result = Some(false);
        }
    });
    result
}

pub(super) fn library_thumbnail(
    ctx: &egui::Context,
    state: &mut UiState,
    asset: &crate::library::AssetInfo,
) -> Option<egui::TextureHandle> {
    let path = asset.thumbnail.as_ref()?;
    // Saving an asset again changes `modified`, so a replaced thumbnail is reloaded.
    let key = format!("{path}#{}", asset.modified);
    state
        .screenshot_cache
        .entry(key.clone())
        .or_insert_with(|| {
            let image = image::open(path).map_err(|e| e.to_string())?.into_rgba8();
            let pixels = egui::ColorImage::from_rgba_unmultiplied(
                [image.width() as usize, image.height() as usize],
                image.as_raw(),
            );
            Ok(ctx.load_texture(key, pixels, egui::TextureOptions::LINEAR))
        })
        .clone()
        .ok()
}

/// How often an open library or projects list is read again.
pub(super) const RESCAN: std::time::Duration = std::time::Duration::from_secs(2);

/// Rereads the library folder when it has not been read for a moment: agents and other
/// windows can change it.
pub(super) fn library_refresh(ctx: &egui::Context, state: &mut UiState, root: &std::path::Path) {
    ctx.request_repaint_after(RESCAN);
    library_scan(state, root, RESCAN);
}

/// Rereads the library folder when what is known about it is older than this.
pub(super) fn library_scan(state: &mut UiState, root: &std::path::Path, age: std::time::Duration) {
    if state.library.scanned.is_none_or(|t| t.elapsed() >= age) {
        let sections = crate::library::list(root);
        let collections = crate::library::collections(root, &sections);
        // A chosen collection can be deleted or renamed by an agent.
        if let Some(chosen) = &state.library.collection
            && chosen != NO_COLLECTION
        {
            state.library.collection =
                collections.iter().find(|p| p.name.to_lowercase() == chosen.to_lowercase()).map(|p| p.name.clone());
        }
        state.library.names = std::sync::Arc::new(crate::library::asset_name_set(&sections));
        state.library.sections = std::sync::Arc::new(sections);
        state.library.collections = std::sync::Arc::new(collections);
        state.library.scanned = Some(std::time::Instant::now());
    }
}

/// The library as it is shown: every collection and folder with the assets directly in it, then the
/// assets in no collection as `NO_COLLECTION`, when there are any. An asset in several collections is in
/// each of them.
pub(super) fn library_groups<'a>(
    sections: &'a [crate::library::Section],
    collections: &'a [crate::library::AssetCollection],
) -> Vec<(&'a str, Vec<&'a crate::library::AssetInfo>)> {
    let all = || sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets);
    let mut groups: Vec<(&str, Vec<_>)> =
        collections.iter().map(|p| (p.name.as_str(), all().filter(|a| a.is_at(&p.name)).collect())).collect();
    let rest: Vec<_> = all().filter(|a| a.collections.is_empty()).collect();
    if !rest.is_empty() {
        groups.push((NO_COLLECTION, rest));
    }
    groups
}

/// The name of a collection or folder without the places above it.
pub(super) fn place_name(place: &str) -> &str {
    place.rsplit('/').next().unwrap_or(place)
}

/// The places above a folder, from the collection down.
pub(super) fn places_above(place: &str) -> impl Iterator<Item = &str> {
    place.match_indices('/').map(|(i, _)| &place[..i])
}

/// `Castle game/Props` as people read it.
pub(super) fn place_label(place: &str) -> String {
    place.replace('/', " › ")
}

pub(super) fn has_folders(collections: &[crate::library::AssetCollection], place: &str) -> bool {
    collections.iter().any(|p| places_above(&p.name).any(|above| above == place))
}

pub(super) fn library_matches(asset: &crate::library::AssetInfo, search: &str) -> bool {
    search.is_empty()
        || asset.name.to_lowercase().contains(search)
        || asset.description.to_lowercase().contains(search)
        || asset.tags.iter().any(|t| t.to_lowercase().contains(search))
}

/// Where a new asset lands: the picked surface point, otherwise the centre of the view.
pub(super) fn library_insert_point(scene: &Scene, _camera: &OrbitCamera) -> InsertSpot {
    let picked = match scene.pending_anchor {
        Some((_, world, _, _)) if scene.objects.iter().any(|o| !o.mesh.selected_faces.is_empty()) => Some(world),
        _ => None,
    };
    // Cached per-part bounds, so this stays cheap on dense scenes.
    let bounds = scene
        .objects
        .iter()
        .filter(|o| o.visible && !o.mesh.faces.is_empty())
        .map(|o| {
            let (min, max) = o.mesh.bounds();
            let matrix = o.transform.matrix();
            let corners = (0..8).map(|i| {
                matrix.transform_point3(Vec3::new(
                    if i & 1 == 0 { min.x } else { max.x },
                    if i & 2 == 0 { min.y } else { max.y },
                    if i & 4 == 0 { min.z } else { max.z },
                ))
            });
            corners.fold((Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)), |(lo, hi), p| (lo.min(p), hi.max(p)))
        })
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
    InsertSpot { picked, bounds }
}

/// Where an added asset goes: on the surface point the user picked, otherwise standing
/// beside what is already in the scene (never inside it), or at the origin when it is empty.
#[derive(Clone, Copy)]
pub(super) struct InsertSpot {
    picked: Option<Vec3>,
    bounds: Option<(Vec3, Vec3)>,
}

impl InsertSpot {
    fn position_for(&self, asset: &crate::library::AssetInfo) -> Vec3 {
        match (self.picked, self.bounds) {
            (Some(point), _) => point,
            (None, Some((min, max))) => {
                let width = asset.size[0].max(0.0);
                let gap = (width * 0.25).max(0.3);
                Vec3::new(max.x + gap + width * 0.5, min.y, (min.z + max.z) * 0.5)
            }
            (None, None) => Vec3::ZERO,
        }
    }
}

/// Queues deleting `parts` as one undo step.
pub(super) fn delete_parts(state: &mut UiState, scene: &Scene, parts: &[usize]) {
    let ids: Vec<u64> = parts.iter().filter_map(|&i| scene.objects.get(i)).map(|o| o.id).collect();
    if !ids.is_empty() {
        action(state, "delete_object", serde_json::json!({ "object_ids": ids }));
    }
}

/// The group every listed part shares ("Bookshelf/…"), if there is one.
pub(super) fn shared_group<'a>(scene: &'a Scene, parts: &[usize]) -> Option<&'a str> {
    let group = |i: usize| {
        scene.objects[i].name.split_once('/').map(|(g, _)| g.trim()).filter(|g| !g.is_empty())
    };
    let first = group(*parts.first()?)?;
    parts.iter().all(|&i| group(i) == Some(first)).then_some(first)
}

/// Opens the save form with a suggested name. The whole model is the default: one asset
/// for the bookshelf, not for a shelf board of it.
pub(super) fn library_open_save(scene: &Scene, state: &mut UiState) {
    let whole = crate::library::visible_parts(scene);
    let project = scene.project_name.trim();
    state.library.save_selection = false;
    state.library.asset_name = if !project.is_empty() && !project.to_lowercase().starts_with("untitled") {
        project.to_string()
    } else if let Some(group) = shared_group(scene, &whole) {
        group.to_string()
    } else if whole.len() == 1 {
        scene.objects[whole[0]].name.clone()
    } else {
        String::new()
    };
    let place = state.library.collection.clone().unwrap_or_default();
    let (collection, folder) = place.split_once('/').unwrap_or((&place, ""));
    state.library.save_collection = collection.to_string();
    state.library.save_folder = folder.to_string();
    state.library.save_open = true;
}

/// Ties what the form or an agent just saved to its asset, so that later changes can update it.
pub(super) fn link_saved_parts(scene: &mut Scene, state: &mut UiState) {
    for saved in std::mem::take(&mut state.library.saved) {
        let ids: HashSet<u64> = saved.parts.into_iter().collect();
        let parts: Vec<usize> = (0..scene.objects.len()).filter(|&i| ids.contains(&scene.objects[i].id)).collect();
        // The user can have opened another project while an agent was saving.
        if parts.is_empty() || saved.project != scene.project_generation {
            continue;
        }
        if saved.whole_model {
            crate::library::tie_project(scene, &saved.asset);
        } else {
            crate::library::link_parts(scene, &saved.asset, &parts);
        }
        state.scene_dirty_for_disk = true;
    }
}

/// The fields for a collection and, once there is one, a folder in it. Returns the place they name, which
/// is empty for none.
pub(super) fn library_place_fields(
    ui: &mut egui::Ui,
    collections: &[crate::library::AssetCollection],
    collection: &mut String,
    folder: &mut String,
    placeholder: &str,
) -> String {
    let names: Vec<String> = collections.iter().filter(|p| !p.name.contains('/')).map(|p| p.name.clone()).collect();
    name_with_choices(ui, collection, placeholder, &names);
    let place = collection.trim();
    if place.is_empty() {
        return String::new();
    }
    let folders: Vec<String> = collections
        .iter()
        .filter_map(|p| p.name.split_once('/'))
        .filter(|(collection, _)| collection.to_lowercase() == place.to_lowercase())
        .map(|(_, folder)| folder.to_string())
        .collect();
    name_with_choices(ui, folder, "Folder (optional), e.g. Props/Lighting", &folders);
    match folder.trim() {
        "" => place.to_string(),
        folder => format!("{place}/{folder}"),
    }
}

/// The form that saves the whole model, or the selection, as one asset.
pub(super) fn library_save_form(
    ui: &mut egui::Ui,
    scene: &Scene,
    state: &mut UiState,
    sections: &[crate::library::Section],
    root: &std::path::Path,
) {
    use crate::library;
    let whole = library::visible_parts(scene);
    let selection = library::selected_parts(scene);
    card().show(ui, |ui| {
        eyebrow(ui, "Save as one asset");
        segmented(
            ui,
            &mut state.library.save_selection,
            &[
                (
                    false,
                    format!("Whole model · {}", plural(whole.len(), "part", "parts")),
                    "Everything visible becomes a single asset",
                ),
                (
                    true,
                    format!("Selection · {}", selection.len()),
                    "Only the selected parts become the asset",
                ),
            ],
        );
        let parts = if state.library.save_selection { &selection } else { &whole };
        let width = ui.available_width();
        text_field(ui, &mut state.library.asset_name, "Asset name, e.g. Oak bookshelf", width - 18.0);
        let collections = state.library.collections.clone();
        let (collection, folder) = (&mut state.library.save_collection, &mut state.library.save_folder);
        let place = library_place_fields(ui, &collections, collection, folder, "Collection, e.g. Castle game");

        let name = state.library.asset_name.trim().to_string();
        // A place that cannot be is reported when it is saved.
        let known_place = library::clean_collection_path(&place).unwrap_or_default();
        let (section, subsection, exists) = library::place_for(sections, &name, &known_place);
        let ready = !parts.is_empty() && !name.is_empty();
        if exists {
            ui.label(RichText::new("An asset with this name is already there.").size(12.0).color(WARN));
        }
        ui.horizontal(|ui| {
            let disabled_tip = if !parts.is_empty() {
                "Fill in the name"
            } else if state.library.save_selection {
                "Select the parts to save"
            } else {
                "There is nothing visible to save"
            };
            let save = if exists {
                tool_button(ui, "Replace it", ready, "Overwrite the asset in the library", disabled_tip)
            } else {
                primary(ui, "Save to library", ready)
            };
            if quiet_button(ui, "Cancel", "") {
                state.library.save_open = false;
            }
            if save {
                // The collection comes first, so a name it cannot have saves nothing.
                let collection = match place.as_str() {
                    "" => Ok(None),
                    place => library::create_collection(root, place).map(Some),
                };
                let saved = collection.and_then(|collection| {
                    let info = library::save_asset(
                        root,
                        scene,
                        parts,
                        library::SaveOptions {
                            section: &section,
                            subsection: &subsection,
                            name: &state.library.asset_name,
                            description: "",
                            tags: Vec::new(),
                            overwrite: exists,
                        },
                    )?;
                    if let Some(collection) = &collection {
                        library::set_in_collection(&info, collection, true)?;
                    }
                    Ok((info, collection))
                });
                match saved {
                    Ok((info, collection)) => {
                        // Without a GPU adapter the asset simply has no picture.
                        let _ = library::render_thumbnail(&info);
                        state.library.saved.push(SavedAsset {
                            asset: info.id,
                            parts: parts.iter().map(|&i| scene.objects[i].id).collect(),
                            whole_model: !state.library.save_selection,
                            project: scene.project_generation,
                        });
                        state.status_message = match &collection {
                            Some(place) => format!("Saved '{}' in {}", info.name, place_label(place)),
                            None => format!("Saved '{}' to the library", info.name),
                        };
                        // Show the asset where it went.
                        state.library.collection = Some(collection.unwrap_or_else(|| NO_COLLECTION.into()));
                        state.library.save_open = false;
                        state.library.scanned = None;
                    }
                    Err(e) => state.last_error = Some(e),
                }
            }
        });
    });
}

/// Reads the remembered export choices once, then opens the export form.
pub(super) fn library_open_export(state: &mut UiState, root: &std::path::Path, asset: Option<String>) {
    load_export_choices(&mut state.library.export, root);
    state.library.save_open = false;
    state.library.export_scope = Some(asset);
}

pub(super) fn load_export_choices(export: &mut ExportUi, root: &std::path::Path) {
    if std::mem::replace(&mut export.loaded, true) {
        return;
    }
    if let Some(prefs) = crate::library::load_export_prefs(root) {
        export.directory = prefs.directory;
        export.blender = prefs.target == "blender";
        export.separate = !prefs.merge;
        export.collision = crate::gltf::Collision::from_name(&prefs.collision).unwrap_or_default();
        export.budget = prefs.max_triangles.map(|n| n.to_string()).unwrap_or_default();
        export.bake = prefs.bake_texture.is_some();
        export.texture_size = prefs.bake_texture.unwrap_or(0);
    }
}

/// Merge, collision and triangle-budget controls for a glTF export.
pub(super) fn export_options(ui: &mut egui::Ui, export: &mut ExportUi, godot: bool, id: &str) {
    let mut merge = !export.separate;
    toggle(ui, &mut merge, "Merge parts that share a material")
        .on_hover_text("One mesh with a surface per material: far fewer draw calls in a game. Turn it off to keep every part as its own object.");
    export.separate = !merge;
    if godot {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Collision").color(MUTED));
            egui::ComboBox::from_id_salt(id)
                .selected_text(export.collision.label())
                .show_ui(ui, |ui| {
                    for choice in crate::gltf::Collision::ALL {
                        ui.selectable_value(&mut export.collision, choice, choice.label());
                    }
                })
                .response
                .on_hover_text("Godot turns these into a StaticBody3D when it imports the file. Exact mesh suits static scenery only.");
        });
    }
    ui.horizontal(|ui| {
        ui.label(RichText::new("Triangle budget").color(MUTED));
        let placeholder = if export.bake { "auto" } else { "all triangles" };
        text_field(ui, &mut export.budget, placeholder, 110.0)
            .on_hover_text("Set a triangle budget, for example 20000. With baking enabled, leaving this empty simplifies the mesh while preserving its shape.");
    });
    ui.horizontal(|ui| {
        toggle(ui, &mut export.bake, "Bake colours into a texture")
            .on_hover_text("Keep paint, patterns, text and images in one texture inside the .glb. Baking simplifies the mesh and skips hidden faces. Choose a larger texture for finer detail.");
        if export.bake {
            let size = export.bake_texture().unwrap_or(crate::bake::DEFAULT_SIZE);
            egui::ComboBox::from_id_salt((id, "texture"))
                .selected_text(format!("{size} px"))
                .show_ui(ui, |ui| {
                    for choice in [1024, 2048, 4096] {
                        ui.selectable_value(&mut export.texture_size, choice, format!("{choice} px"));
                    }
                });
        }
    });
}

/// Where a folder sits in a Godot project, as a line under the destination field.
pub(super) fn godot_folder_note(ui: &mut egui::Ui, directory: &str) {
    if directory.trim().is_empty() {
        return;
    }
    match crate::gltf::godot_resource_path(&std::path::Path::new(directory.trim()).join("x")) {
        Some((project, res)) => {
            let name = project.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.label(small_muted(format!("Godot project “{name}” · {}", res.trim_end_matches('x'))));
        }
        None => {
            ui.label(
                RichText::new("This folder is not inside a Godot project (no project.godot above it). The files are still written.")
                    .size(12.0)
                    .color(WARN),
            );
        }
    }
}

/// Exports one asset, or every asset the view is showing, for Godot or Blender.
pub(super) fn library_export_form(
    ui: &mut egui::Ui,
    state: &mut UiState,
    sections: &[crate::library::Section],
    root: &std::path::Path,
    search: &str,
) {
    use crate::library;
    let Some(scope) = state.library.export_scope.clone() else {
        return;
    };
    let assets: Vec<&library::AssetInfo> = sections
        .iter()
        .flat_map(|section| section.subsections.iter().flat_map(|sub| sub.assets.iter()))
        .filter(|asset| match &scope {
            Some(reference) => asset.reference() == *reference,
            None => state.library.shows(asset, search),
        })
        .collect();
    let collection = match &scope {
        Some(_) => state.library.export_collection.clone(),
        None => state.library.collection.clone(),
    };
    let collection = collection.filter(|p| p != NO_COLLECTION);
    card().show(ui, |ui| {
        let title = match (&scope, assets.as_slice()) {
            (Some(_), [asset]) => format!("Export “{}”", asset.name),
            _ if collection.is_some() => format!(
                "Export “{}” · {}",
                place_label(collection.as_deref().unwrap_or_default()),
                plural(assets.len(), "asset", "assets")
            ),
            _ => format!("Export {}", plural(assets.len(), "asset", "assets")),
        };
        eyebrow(ui, &title);
        let export = &mut state.library.export;
        segmented(
            ui,
            &mut export.blender,
            &[
                (false, "Godot".into(), "snake_case .glb files ready for a Godot project"),
                (true, "Blender".into(), ".glb files with the original names; File > Import > glTF 2.0"),
            ],
        );
        let godot = !export.blender;
        let width = ui.available_width();
        text_field(
            ui,
            &mut export.directory,
            if godot { "Folder in your Godot project, e.g. ~/game/assets/library" } else { "Destination folder" },
            width - 18.0,
        );
        let directory = expand_home(&export.directory);
        if godot {
            godot_folder_note(ui, &directory);
        }
        export_options(ui, export, godot, "library_export_collision");
        ui.label(small_muted(if collection.is_some() {
            "One .glb per asset, in the same folders as in the collection."
        } else {
            "One .glb per asset, in folders named after where the library stores it. Choose a collection first to export it with its own folders."
        }));
        if godot {
            ui.label(small_muted("Godot imports them when its window gets focus, and re-imports after every export."));
        }
        let ready = !assets.is_empty() && !directory.is_empty() && state.busy_operation.is_none();
        let mut run = false;
        let mut cancel = false;
        ui.horizontal(|ui| {
            run = primary(ui, "Export", ready);
            cancel = quiet_button(ui, "Cancel", "");
        });
        if cancel {
            state.library.export_scope = None;
        }
        if run {
            let export = state.library.export.clone();
            let options = library::ExportOptions {
                target: if export.blender { library::ExportTarget::Blender } else { library::ExportTarget::Godot },
                collision: export.collision,
                merge: Some(!export.separate),
                scale: 1.0,
                max_triangles: export.max_triangles(),
                bake_texture: export.bake_texture(),
                collection: collection.clone(),
            };
            let path = std::path::Path::new(&directory);
            if let Err(e) = library::check_export_paths(assets.iter().copied(), path, options.target, collection.as_deref()) {
                state.last_error = Some(e);
                return;
            }
            library::save_export_prefs(
                root,
                &library::ExportPrefs {
                    directory: export.directory.trim().to_string(),
                    target: options.target.name().into(),
                    collision: options.collision.name().into(),
                    merge: !export.separate,
                    max_triangles: options.max_triangles,
                    bake_texture: options.bake_texture,
                },
            );
            let references: Vec<String> = assets.iter().map(|asset| asset.reference()).collect();
            action(state, "library_export", serde_json::json!({
                "assets": references,
                "collection": collection,
                "directory": directory,
                "target": options.target.name(),
                "collision": options.collision.name(),
                "merge": options.merge,
                "max_triangles": options.max_triangles,
                "bake_texture": options.bake_texture.is_some(),
                "texture_size": options.bake_texture,
            }));
            state.library.export_scope = None;
        }
    });
}

/// `~/game` -> `/home/me/game` (or `C:\Users\me\game` on Windows).
pub(super) fn expand_home(path: &str) -> String {
    crate::project::expand_home(path)
}

pub(super) fn library_asset_tip(ui: &mut egui::Ui, asset: &crate::library::AssetInfo) {
    ui.label(semibold(&asset.name, 13.5));
    if !asset.description.is_empty() {
        ui.label(&asset.description);
    }
    ui.label(small_muted(format!(
        "{} · {:.2} × {:.2} × {:.2}",
        plural(asset.parts, "part", "parts"),
        asset.size[0],
        asset.size[1],
        asset.size[2]
    )));
    if !asset.tags.is_empty() {
        ui.label(small_muted(asset.tags.join(", ")));
    }
    ui.label(small_muted(library_places(asset)));
    ui.label(small_muted("Add puts a copy in the current scene. Open starts a new project with it."));
}

/// The collections and folders an asset is in, as people read them.
pub(super) fn library_places(asset: &crate::library::AssetInfo) -> String {
    if asset.collections.is_empty() {
        UNSORTED.into()
    } else {
        format!("In {}", place_label(&asset.collections.join(", ")))
    }
}

/// The delete button of an asset: (glyph, tooltip, colour) and whether it is armed.
pub(super) fn library_delete_button(state: &UiState, reference: &str) -> ((&'static str, &'static str, Color32), bool) {
    let armed = state
        .library
        .confirm_delete
        .as_ref()
        .is_some_and(|(r, at)| r == reference && at.elapsed().as_secs_f32() < 4.0);
    if armed {
        ((icon::TRASH, "Click again to move this asset to the library trash", DANGER), true)
    } else {
        ((icon::TRASH, "Delete from the library", SUBTLE), false)
    }
}

/// Applies an asset's add / delete press. Returns true when the library changed.
#[allow(clippy::too_many_arguments)]
pub(super) fn library_asset_actions(
    ui: &egui::Ui,
    state: &mut UiState,
    root: &std::path::Path,
    asset: &crate::library::AssetInfo,
    insert_at: InsertSpot,
    comparing: bool,
    add: bool,
    delete: bool,
    armed: bool,
) -> bool {
    if add && !comparing {
        action(
            state,
            "library_insert_asset",
            serde_json::json!({ "asset": asset.reference(), "position": insert_at.position_for(asset).to_array() }),
        );
        // Show the model where the asset just landed.
        state.library.open = false;
    }
    if delete {
        if armed {
            state.library.confirm_delete = None;
            match crate::library::delete_asset(root, asset) {
                Ok(()) => state.status_message = format!("Moved '{}' to the library trash", asset.name),
                Err(e) => state.last_error = Some(e),
            }
            return true;
        }
        state.library.confirm_delete = Some((asset.reference(), std::time::Instant::now()));
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(4));
    }
    false
}

pub(super) fn paint_thumbnail(ui: &egui::Ui, state: &mut UiState, asset: &crate::library::AssetInfo, rect: egui::Rect, glyph_size: f32) {
    ui.painter().rect_filled(rect, 6, FIELD);
    match library_thumbnail(ui.ctx(), state, asset) {
        Some(texture) => egui::Image::new(&texture).corner_radius(6).paint_at(ui, rect),
        None => {
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                icon::CUBE,
                FontId::proportional(glyph_size),
                SUBTLE,
            );
        }
    }
}

/// Heading of a list in the library view's navigation, with a button that adds to the list.
/// Returns true when it was pressed.
pub(super) fn nav_heading(ui: &mut egui::Ui, text: &str, glyph: &str, tip: &str) -> bool {
    let (rect, row) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::hover());
    let heading = egui::Rect::from_min_max(egui::pos2(rect.left() + 6.0, rect.top() + 5.0), rect.max);
    eyebrow(&mut ui.new_child(egui::UiBuilder::new().max_rect(heading)), text);
    row_buttons(ui, rect, row.id, &[(glyph, tip, SUBTLE)]).0.is_some()
}

/// The field that names a new collection. Returns true when it was made.
pub(super) fn library_new_collection(ui: &mut egui::Ui, state: &mut UiState, root: &std::path::Path) -> bool {
    let Some(draft) = &mut state.library.new_collection else {
        return false;
    };
    match new_folder_row(ui, draft, "Collection name", "Create") {
        Some(true) => match crate::library::create_collection(root, draft) {
            Ok(name) => {
                state.library.new_collection = None;
                state.library.collection = Some(name);
                return true;
            }
            Err(e) => state.last_error = Some(e),
        },
        Some(false) => state.library.new_collection = None,
        None => {}
    }
    false
}

/// Takes the asset that is dropped on `rect`, which is outlined while one hangs over it.
pub(super) fn library_drop(ui: &egui::Ui, rect: egui::Rect, place: &str) -> Option<std::sync::Arc<AssetDrag>> {
    let drag = egui::DragAndDrop::payload::<AssetDrag>(ui.ctx())?;
    let over = ui.input(|i| i.pointer.latest_pos()).is_some_and(|pos| rect.intersect(ui.clip_rect()).contains(pos));
    if !over || drag.from == place {
        return None;
    }
    ui.painter().rect_stroke(rect, 8, egui::Stroke::new(1.5_f32, ACCENT), egui::StrokeKind::Inside);
    ui.input(|i| i.pointer.any_released()).then_some(drag)
}

/// Puts a dropped asset in `place`. Within a collection it moves; another collection is added to the
/// ones it is in. On `NO_COLLECTION` it leaves the collection it was picked up in.
pub(super) fn library_drop_asset(state: &mut UiState, drag: &AssetDrag, place: &str) -> bool {
    let sections = state.library.sections.clone();
    let mut assets = sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets);
    let Some(asset) = assets.find(|a| a.reference() == drag.asset) else {
        return false;
    };
    let (place, member) = if place == NO_COLLECTION {
        (crate::library::collection_of(&drag.from), false)
    } else {
        (place, true)
    };
    library_switch(state, asset, place, member)
}

/// Puts an asset in a collection or folder, or takes it out, and says so. Returns true.
pub(super) fn library_switch(state: &mut UiState, asset: &crate::library::AssetInfo, place: &str, member: bool) -> bool {
    match crate::library::set_in_collection(asset, place, member) {
        Ok(()) if member => state.status_message = format!("Put '{}' in {}", asset.name, place_label(place)),
        Ok(()) => state.status_message = format!("Took '{}' out of {}", asset.name, place_label(place)),
        Err(e) => state.last_error = Some(e),
    }
    true
}

/// The collections and their folders in the library view's navigation. Assets can be dropped
/// on them. Returns true when the library changed.
pub(super) fn library_collection_list(ui: &mut egui::Ui, scene: &Scene, state: &mut UiState, root: &std::path::Path) -> bool {
    let collections = state.library.collections.clone();
    if nav_heading(ui, "Collections", icon::PLUS, "New collection") {
        state.library.new_collection = Some(String::new());
    }
    let mut changed = library_new_collection(ui, state, root);
    if collections.is_empty() && state.library.new_collection.is_none() {
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(small_muted("Make one to group your assets."));
        });
    }
    let row_rect = |ui: &egui::Ui| {
        egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), 28.0))
    };
    let mut dropped = None;
    let any_folders = collections.iter().any(|p| p.name.contains('/'));
    // Rows without a caret line up with the ones that have it.
    let caret = if any_folders { 18.0 } else { 0.0 };
    for collection in collections.iter() {
        let place = collection.name.as_str();
        if places_above(place).any(|above| state.library.nav_folded.contains(above)) {
            continue;
        }
        let depth = places_above(place).count();
        let folded = has_folders(&collections, place).then(|| state.library.nav_folded.contains(place));
        let indent = 16.0 * depth as f32 + if folded.is_some() { 0.0 } else { caret };
        let selected = state.library.collection.as_deref() == Some(place);
        let glyph = if depth == 0 { icon::STACK } else { icon::FOLDER_OPEN };
        let rect = row_rect(ui);
        // Folders hidden below it count too.
        let hidden = folded == Some(true);
        let notes = library_notes_on(scene, |p| match p {
            LibraryPlace::Collection(path) if hidden => crate::library::is_within(path, place),
            LibraryPlace::Collection(path) => path.to_lowercase() == place.to_lowercase(),
            LibraryPlace::Asset(_) => false,
        });
        let tip = plural(notes, "open comment", "open comments");
        let mark = [(icon::CHAT_CIRCLE_TEXT, tip.as_str(), ACCENT)];
        let mark = if notes > 0 { &mark[..] } else { &[] };
        let (clicked, marked) = folder_row(ui, indent, folded, selected, glyph, place_name(place), collection.assets, mark);
        if marked.is_some() {
            state.library.collection = Some(place.to_string());
            state.library.notes.open = true;
        }
        let on_caret = folded.is_some()
            && ui.input(|i| i.pointer.interact_pos()).is_some_and(|pos| pos.x < rect.left() + indent + 22.0);
        if clicked && on_caret {
            if !state.library.nav_folded.remove(place) {
                state.library.nav_folded.insert(place.to_string());
            }
        } else if clicked {
            state.library.collection = Some(place.to_string());
        }
        if let Some(drag) = library_drop(ui, rect, place) {
            dropped = Some((drag, place));
        }
    }
    let rest = state.library.sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets);
    let rest = rest.filter(|a| a.collections.is_empty()).count();
    let selected = state.library.collection.as_deref() == Some(NO_COLLECTION);
    if rest > 0 || selected || egui::DragAndDrop::has_payload_of_type::<AssetDrag>(ui.ctx()) {
        let rect = row_rect(ui);
        if folder_row(ui, caret, None, selected, icon::FOLDER, UNSORTED, rest, &[]).0 {
            state.library.collection = Some(NO_COLLECTION.into());
        }
        if let Some(drag) = library_drop(ui, rect, NO_COLLECTION) {
            dropped = Some((drag, NO_COLLECTION));
        }
    }
    if let Some((drag, place)) = dropped {
        changed |= library_drop_asset(state, &drag, place);
    }
    changed
}

/// The heading of a collection or folder above its assets, with what can be done with it. Returns
/// true when the library changed.
pub(super) fn library_group_heading(
    ui: &mut egui::Ui,
    scene: &Scene,
    state: &mut UiState,
    root: &std::path::Path,
    place: &str,
    count: usize,
) -> bool {
    use crate::library;
    let mut changed = false;
    if place == NO_COLLECTION {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(RichText::new(icon::FOLDER).size(16.0).color(SUBTLE));
            ui.label(semibold(UNSORTED, 15.0));
            ui.label(small_muted(plural(count, "asset", "assets")));
        });
        return false;
    }
    let is_folder = place.contains('/');
    let form = |ui: &mut egui::Ui, draft: &mut String, placeholder: &str, verb: &str| {
        ui.scope(|ui| {
            ui.set_max_width(380.0);
            new_folder_row(ui, draft, placeholder, verb)
        })
        .inner
    };
    if let Some((of, draft)) = &mut state.library.rename_collection
        && of == place
    {
        match form(ui, draft, "New name", "Rename") {
            Some(true) => match library::rename_collection(root, place, draft) {
                Ok(renamed) => {
                    state.library.rename_collection = None;
                    state.library.collection = Some(renamed);
                    changed = true;
                }
                Err(e) => state.last_error = Some(e),
            },
            Some(false) => state.library.rename_collection = None,
            None => {}
        }
        return changed;
    }
    // Beside the feedback there is little room, so the buttons show only their icons there.
    let brief = ui.available_width() < 720.0;
    let label = |glyph: &str, text: &str| if brief { glyph.to_string() } else { icon_text(glyph, text) };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(
            RichText::new(if is_folder { icon::FOLDER_OPEN } else { icon::STACK }).size(16.0).color(ACCENT),
        );
        for above in places_above(place) {
            ui.label(RichText::new(place_name(above)).size(15.0).color(MUTED));
            ui.label(RichText::new(icon::CARET_RIGHT).size(11.0).color(SUBTLE));
        }
        ui.label(semibold(place_name(place), 15.0));
        // The list on the left also counts what is in the folders.
        match (count, has_folders(&state.library.collections, place)) {
            (0, true) => {}
            (_, true) => _ = ui.label(small_muted(plural(count, "asset", "assets") + " here")),
            _ => _ = ui.label(small_muted(plural(count, "asset", "assets"))),
        }
        let add = ui
            .button(label(icon::PLUS, "Add assets"))
            .on_hover_text(if is_folder { "Choose which assets are in this folder" } else { "Choose which assets are in this collection" });
        if add.clicked() {
            toggle_library_picker(ui, state, PickerFor::Collection(place.into()), add.rect);
        }
        if ui
            .button(label(icon::FOLDER_PLUS, "New folder"))
            .on_hover_text("Make a folder in here")
            .clicked()
        {
            state.library.new_subfolder = Some((place.to_string(), String::new()));
        }
        if ui
            .button(label(icon::FILE_PLUS, "New project"))
            .on_hover_text("Start a project that goes in here when you save it")
            .clicked()
        {
            open_projects(state, true);
            state.projects.choose_place(place);
        }
        let here = |p: &LibraryPlace| matches!(p, LibraryPlace::Collection(path) if path.to_lowercase() == place.to_lowercase());
        let mut comment = label(icon::CHAT_CIRCLE_TEXT, "Comment");
        match library_notes_on(scene, here) {
            0 => {}
            n if brief => comment += &format!("  {n}"),
            n => comment += &format!(" · {n}"),
        }
        if ui
            .button(comment)
            .on_hover_text(if is_folder { "Tell your agent what to change in this folder" } else { "Tell your agent what to change in this collection" })
            .clicked()
        {
            state.library.notes.write(LibraryPlace::Collection(place.to_string()));
        }
        // Only for the chosen one, so a list of many stays calm.
        if state.library.collection.as_deref() != Some(place) {
            return;
        }
        let (rename, delete) = if is_folder {
            ("Rename this folder", "Delete this folder. Its assets move up one level")
        } else {
            ("Rename this collection", "Delete this collection. Its assets stay in the library")
        };
        if icon_button(ui, icon::PENCIL_LINE, rename, false, true).clicked() {
            state.library.rename_collection = Some((place.to_string(), place_name(place).to_string()));
        }
        let armed = state
            .library
            .confirm_delete_collection
            .as_ref()
            .is_some_and(|(name, at)| name == place && at.elapsed().as_secs_f32() < 4.0);
        if armed {
            if ui.button(RichText::new("Click again to delete").color(DANGER)).on_hover_text(delete).clicked() {
                state.library.confirm_delete_collection = None;
                match library::delete_collection(root, place) {
                    Ok(_) => {
                        state.status_message = format!("Deleted {}", place_label(place));
                        state.library.collection = place.rsplit_once('/').map(|(above, _)| above.to_string());
                    }
                    Err(e) => state.last_error = Some(e),
                }
                changed = true;
            }
        } else if icon_button(ui, icon::TRASH, delete, false, true).clicked() {
            state.library.confirm_delete_collection = Some((place.to_string(), std::time::Instant::now()));
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(4));
        }
    });
    if let Some((of, draft)) = &mut state.library.new_subfolder
        && of == place
    {
        match form(ui, draft, "Folder name", "Create") {
            Some(true) => match library::create_collection(root, &format!("{place}/{draft}")) {
                Ok(_) => {
                    state.library.new_subfolder = None;
                    state.library.nav_folded.remove(place);
                    changed = true;
                }
                Err(e) => state.last_error = Some(e),
            },
            Some(false) => state.library.new_subfolder = None,
            None => {}
        }
    }
    changed
}

/// How many unfinished comments are about a place in the library.
pub(super) fn library_notes_on(scene: &Scene, here: impl Fn(&LibraryPlace) -> bool) -> usize {
    scene.library.comments.iter().filter(|c| !c.resolved && c.library.as_ref().is_some_and(&here)).count()
}

/// Opens the list for `of` below `anchor`, or closes it when it is the open one.
pub(super) fn toggle_library_picker(ui: &egui::Ui, state: &mut UiState, of: PickerFor, anchor: egui::Rect) {
    let open = state.library.picker.take().is_some_and(|p| p.of == of);
    state.library.picker = (!open).then(|| LibraryPicker {
        of,
        anchor,
        opened: ui.ctx().cumulative_pass_nr(),
        draft: String::new(),
    });
}

/// The open list of switches: the collections of one asset with a field for a new one, or the assets
/// of one collection with a search field. Returns true when the library changed.
pub(super) fn library_picker(ctx: &egui::Context, state: &mut UiState, root: &std::path::Path) -> bool {
    use crate::library;
    let Some(mut picker) = state.library.picker.take() else {
        return false;
    };
    let sections = state.library.sections.clone();
    let collections = state.library.collections.clone();
    let assets: Vec<&library::AssetInfo> =
        sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets).collect();
    // What it belongs to can be moved or deleted while it is open.
    let asset = match &picker.of {
        PickerFor::Asset(reference) | PickerFor::Versions(reference) => {
            assets.iter().copied().find(|a| a.reference() == *reference)
        }
        PickerFor::Collection(_) => None,
    };
    let there = match &picker.of {
        PickerFor::Asset(_) | PickerFor::Versions(_) => asset.is_some(),
        PickerFor::Collection(name) => collections.iter().any(|p| p.name == *name),
    };
    if !there {
        return false;
    }
    let mut change: Option<(&library::AssetInfo, String, bool)> = None;
    let mut restore = None;
    let mut close = false;
    let area = egui::Area::new("library_picker".into())
        .order(egui::Order::Foreground)
        .fixed_pos(picker.anchor.left_bottom() + egui::vec2(0.0, 6.0))
        .constrain_to(ctx.screen_rect().shrink(8.0))
        .show(ctx, |ui| {
            // Opaque: it lies over the names and pictures of other cards.
            overlay_frame().fill(CARD_HI).show(ui, |ui| {
                ui.set_width(250.0);
                let list = egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]);
                match (&picker.of, asset) {
                    (PickerFor::Collection(collection), _) => {
                        truncated(ui, semibold(format!("Assets in “{}”", place_label(collection)), 13.5), collection);
                        search_field(ui, &mut picker.draft, "Search assets…");
                        let search = picker.draft.trim().to_lowercase();
                        let found: Vec<_> = assets.iter().filter(|a| library_matches(a, &search)).collect();
                        if found.is_empty() {
                            ui.label(small_muted(if assets.is_empty() {
                                "Your library is empty"
                            } else {
                                "No assets match your search."
                            }));
                        }
                        list.show(ui, |ui| {
                            for asset in found {
                                // A folder has its own; a collection also the ones in its folders.
                                let mut member =
                                    if collection.contains('/') { asset.is_at(collection) } else { asset.in_collection(collection) };
                                if toggle(ui, &mut member, &asset.name).on_hover_text(library_places(asset)).changed() {
                                    change = Some((asset, collection.clone(), member));
                                }
                            }
                        });
                    }
                    (PickerFor::Asset(_), Some(asset)) => {
                        let unsorted = asset.collections.is_empty();
                        let title = if unsorted { "Move" } else { "Add" };
                        truncated(ui, semibold(format!("{title} “{}” to", asset.name), 13.5), &asset.name);
                        list.show(ui, |ui| {
                            for collection in collections.iter() {
                                let place = collection.name.as_str();
                                let depth = places_above(place).count();
                                // The folders of a collection follow once the asset is in it. One that is
                                // nowhere yet can go straight to any of them.
                                if depth > 0 && !unsorted && !asset.in_collection(library::collection_of(place)) {
                                    continue;
                                }
                                let mut member = if depth > 0 { asset.is_at(place) } else { asset.in_collection(place) };
                                ui.horizontal(|ui| {
                                    ui.add_space(20.0 * depth as f32);
                                    if toggle(ui, &mut member, place_name(place)).changed() {
                                        change = Some((asset, place.to_string(), member));
                                    }
                                });
                            }
                        });
                        match new_folder_row(ui, &mut picker.draft, "New collection", "Create") {
                            Some(true) => match library::create_collection(root, &picker.draft) {
                                Ok(name) => {
                                    picker.draft.clear();
                                    change = Some((asset, name, true));
                                }
                                Err(e) => state.last_error = Some(e),
                            },
                            Some(false) => close = true,
                            None => {}
                        }
                    }
                    (PickerFor::Versions(_), Some(asset)) => {
                        truncated(ui, semibold(format!("Earlier versions of “{}”", asset.name), 13.5), &asset.name);
                        // One line: the list takes the height that is left by what the first frame measured.
                        ui.label(small_muted("Click one to bring it back."))
                            .on_hover_text("The asset as it is now is kept here too, so you can go back to it");
                        list.show(ui, |ui| {
                            for version in library::versions(root, asset) {
                                let (rect, row) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 58.0), egui::Sense::click());
                                if row.hovered() {
                                    ui.painter().rect_filled(rect, 6, HOVER_ROW);
                                }
                                let thumb = egui::Rect::from_min_size(rect.min + egui::vec2(6.0, 5.0), egui::vec2(64.0, 48.0));
                                ui.painter().rect_filled(thumb, 6, FIELD);
                                if let Ok(picture) = load_screenshot(ui.ctx(), state, &version.thumbnail.to_string_lossy()) {
                                    egui::Image::new(&picture).corner_radius(6).paint_at(ui, thumb);
                                }
                                let text = format!("Saved {}", modified_ago(version.saved / 1000));
                                let at = egui::pos2(thumb.right() + 10.0, rect.center().y);
                                ui.painter().text(at, egui::Align2::LEFT_CENTER, text, medium_font(13.0), TEXT);
                                if row.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Bring this version back").clicked() {
                                    restore = Some((asset, version));
                                }
                            }
                        });
                    }
                    (PickerFor::Asset(_) | PickerFor::Versions(_), None) => {}
                }
            });
        });
    // Its button scrolls away from above it.
    let scrolled = ctx.input(|i| {
        i.raw_scroll_delta != egui::Vec2::ZERO
            && i.pointer.hover_pos().is_some_and(|pos| !area.response.rect.contains(pos))
    });
    if picker.opened != ctx.cumulative_pass_nr() && (scrolled || area.response.clicked_elsewhere()) {
        close = true;
    }
    if !close && restore.is_none() {
        state.library.picker = Some(picker);
    }
    if let Some((asset, version)) = restore {
        match library::restore_version(root, asset, &version) {
            Ok(info) => {
                if let Ok(picture) = library::render_thumbnail(&info) {
                    state.forget_picture(&picture);
                }
                state.status_message = format!("Brought back '{}' as it was {}", info.name, modified_ago(version.saved / 1000));
            }
            Err(e) => state.last_error = Some(e),
        }
        return true;
    }
    let Some((asset, collection, member)) = change else {
        return false;
    };
    library_switch(state, asset, &collection, member)
}

/// Saves the selected copy of a library asset over that asset. It stands beside Save, which updates the
/// project itself, and is only there for what Save leaves alone. A copy that only has the name of an
/// asset asks which it is, once.
pub(super) fn library_update_button(ui: &mut egui::Ui, scene: &mut Scene, state: &mut UiState, comparing: bool) {
    use crate::library::{self, Update};
    let root = library::root();
    let assets = library::tied_assets(scene);
    let missing = |state: &UiState| -> Vec<String> {
        let unknown = assets.iter().filter(|id| library::find_by_id(&state.library.sections, id).is_none());
        unknown.map(|id| id.to_string()).collect()
    };
    // One that was not missing before can be new, or have its id only since it was added.
    if missing(state) != state.library.missing {
        library_scan(state, &root, std::time::Duration::ZERO);
        state.library.missing = missing(state);
    }
    let sections = state.library.sections.clone();
    let missing = state.library.missing.clone();
    let updates = library::updates(scene, &state.library.names, &missing);
    let Some(&update) = updates.first() else { return };
    let several = updates.len() > 1;
    let info = update.asset().and_then(|id| library::find_by_id(&sections, id));

    let enabled = !several && !comparing;
    // The search field beside it gives way, so only a crowded bar leaves out the words.
    let text = match (ui.available_width(), info) {
        (..440.0, _) => icon::ARROWS_CLOCKWISE.to_string(),
        (600.0.., Some(info)) if !several => {
            let short: String = info.name.chars().take(24).collect();
            let more = if short.len() < info.name.len() { "…" } else { "" };
            icon_text(icon::ARROWS_CLOCKWISE, &format!("Update “{}{more}” in library", short.trim_end()))
        }
        _ => icon_text(icon::ARROWS_CLOCKWISE, "Update in library"),
    };
    let color = if enabled { ACCENT } else { SUBTLE };
    let button = egui::Button::new(RichText::new(text).font(medium_font(14.0)).color(color))
        .min_size(egui::vec2(32.0, 32.0))
        .stroke(egui::Stroke::new(1.0_f32, color.gamma_multiply(0.5)))
        .fill(color.gamma_multiply(0.14));
    let response = ui.add_enabled(enabled, button).on_disabled_hover_text(if comparing {
        "Return to the live scene first"
    } else {
        "Several models from the library are selected. Select only the one you changed."
    });
    let clicked = response.clicked();
    let popup = egui::Id::new("library_update_choice");
    let open = ui.memory(|m| m.is_popup_open(popup));
    if !open {
        response.clone().on_hover_ui(|ui| {
            let parts = plural(update.parts(scene, &missing).len(), "part", "parts");
            ui.label(match (info, update) {
                (Some(info), _) => format!("Replace “{}” in the library with this copy of it · {parts}", info.name),
                (None, Update::NamedGroup(name)) => format!("Replace an asset in the library with “{name}” · {parts}"),
                _ => String::new(),
            });
            ui.label(small_muted("Copies already in your projects stay as they are."));
        });
    }

    let result = if info.is_some() {
        if !clicked {
            return;
        }
        library::update_asset(&root, scene, update)
    } else {
        if clicked {
            ui.memory_mut(|m| m.toggle_popup(popup));
        } else if !open {
            return;
        }
        let candidates = library::candidates(&sections, scene, update, &missing);
        let parts = update.parts(scene, &missing);
        let deleted = parts.iter().any(|&i| scene.objects[i].library.is_some());
        let about = if deleted { "The asset it belonged to is no longer in the library. " } else { "" };
        let Some(Some(chosen)) = library_choice(ui, state, popup, &response, about, &candidates, parts.len(), false) else {
            return;
        };
        library::adopt(&root, scene, &parts, &chosen).and_then(|()| {
            state.scene_dirty_for_disk = true;
            let tied = parts.first().and_then(|&i| scene.objects[i].library.clone());
            let link = tied.as_ref().ok_or("There is nothing visible to save")?;
            library::update_asset(&root, scene, Update::Copy(link))
        })
    };
    match result {
        Ok(info) => {
            // Without a GPU adapter the asset simply has no picture.
            if info.thumbnail.is_none()
                && let Ok(picture) = library::render_thumbnail(&info)
            {
                state.forget_picture(&picture);
            }
            state.status_message = format!("Updated '{}' in the library", info.name);
            state.toast = Some(Toast {
                text: format!("Updated “{}” in the library", info.name),
                shown: std::time::Instant::now(),
                undo_id: None,
                deleted: None,
            });
        }
        Err(e) => state.last_error = Some(e),
    }
    state.library.scanned = None;
}

/// Asks under Save which asset to update, either on a name conflict or when switching the destination.
pub(super) fn library_which_project(ui: &egui::Ui, scene: &Scene, state: &mut UiState, save: &egui::Response) {
    let popup = egui::Id::new("library_which_project");
    if let Some(candidates) = state.library.ask.take() {
        state.library.asking = Some((scene.project_generation, candidates));
        ui.memory_mut(|m| m.open_popup(popup));
    }
    let Some((project, names)) = &state.library.asking else { return };
    if *project != scene.project_generation || !ui.memory(|m| m.is_popup_open(popup)) {
        state.library.asking = None;
        return;
    }
    let assets = state.library.sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets);
    let assets: Vec<_> = assets.map(|a| (a.reference(), a)).collect();
    let candidates: Vec<crate::library::AssetInfo> =
        names.iter().filter_map(|name| Some(assets.iter().find(|(reference, _)| reference == name)?.1.clone())).collect();
    let current = candidates.iter().find(|a| Some(&a.id) == scene.library_asset.as_ref());
    let about = match current {
        Some(asset) => format!("Save currently updates {}. Choose the asset to replace now and on future saves. ", asset.destination()),
        None if scene.library_asset.is_some() => "The project is saved. The asset it belonged to is no longer in the library. ".into(),
        None => "The project is saved. The library already has this name. ".into(),
    };
    let parts = crate::library::visible_parts(scene).len();
    if let Some(chosen) = library_choice(ui, state, popup, save, &about, &candidates, parts, current.is_none()) {
        state.library.asking = None;
        let asset = chosen.map_or("new".into(), |asset| asset.reference());
        action(state, "save_project", serde_json::json!({ "library_asset": asset }));
    }
}

/// The list under a button of the assets that a model can be. Returns the one to replace, or `Some(None)`
/// to add it as a new one, which is only offered when it `can_be_new`. `about` says why it is asked.
#[allow(clippy::too_many_arguments)]
pub(super) fn library_choice(
    ui: &egui::Ui,
    state: &mut UiState,
    popup: egui::Id,
    button: &egui::Response,
    about: &str,
    candidates: &[crate::library::AssetInfo],
    parts: usize,
    can_be_new: bool,
) -> Option<Option<crate::library::AssetInfo>> {
    const WIDTH: f32 = 340.0;
    let mut chosen = None;
    let close = egui::PopupCloseBehavior::CloseOnClickOutside;
    egui::popup_below_widget(ui, popup, button, close, |ui| {
        ui.set_width(WIDTH);
        ui.label(semibold(if candidates.len() > 1 { "Which asset is this?" } else { "Replace this asset?" }, 14.0));
        ui.add(egui::Label::new(small_muted(format!(
            "{about}Your model has {}. The app remembers your answer and does not ask again.",
            plural(parts, "part", "parts")
        ))).wrap());
        ui.add_space(4.0);
        for asset in candidates {
            let (rect, row) = ui.allocate_exact_size(egui::vec2(WIDTH, 58.0), egui::Sense::click());
            if row.hovered() {
                ui.painter().rect_filled(rect, 6, HOVER_ROW);
            }
            let thumb = egui::Rect::from_min_size(rect.left_top() + egui::vec2(6.0, 5.0), egui::vec2(64.0, 48.0));
            paint_thumbnail(ui, state, asset, thumb, 20.0);
            let place = match asset.collections.as_slice() {
                [] => UNSORTED.to_string(),
                places => places.iter().map(|p| place_label(p)).collect::<Vec<_>>().join(", "),
            };
            let details = format!("{} · saved {}", plural(asset.parts, "part", "parts"), modified_ago(asset.modified));
            let left = thumb.right() + 10.0;
            let p = ui.painter().with_clip_rect(egui::Rect::from_min_max(egui::pos2(left, rect.top()), rect.max));
            for (text, y, font, color) in [
                (asset.name.as_str(), -17.0, medium_font(13.5), TEXT),
                (place.as_str(), 1.0, FontId::proportional(12.0), MUTED),
                (details.as_str(), 17.0, FontId::proportional(11.5), SUBTLE),
            ] {
                p.text(egui::pos2(left, rect.center().y + y), egui::Align2::LEFT_CENTER, text, font, color);
            }
            if row.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("Replace it  ·  {place}")).clicked() {
                chosen = Some(Some(asset.clone()));
            }
        }
        if can_be_new {
            ui.add_space(4.0);
            let tip = "Leave these as they are and add your model beside them";
            if ui.button(icon_text(icon::PLUS, "Add as a new asset")).on_hover_text(tip).clicked() {
                chosen = Some(None);
            }
        }
    });
    if chosen.is_some() {
        ui.memory_mut(|m| m.close_popup());
    }
    chosen
}

/// The Library tab: every collection with its assets, to add them to the scene.
pub(super) fn scene_library_tab(
    ui: &mut egui::Ui,
    scene: &Scene,
    camera: &OrbitCamera,
    state: &mut UiState,
    comparing: bool,
) {
    use crate::library;
    let root = library::root();
    library_refresh(ui.ctx(), state, &root);
    let sections = state.library.sections.clone();

    let full = egui::vec2(ui.available_width(), 0.0);
    if ui
        .add(egui::Button::new(icon_text(icon::SQUARES_FOUR, "Open library")).min_size(full))
        .on_hover_text(format!("Browse every asset with large previews  ·  {}", command_key("L")))
        .clicked()
    {
        open_library(state);
    }
    if state.library.save_open && !state.library.open {
        library_save_form(ui, scene, state, &sections, &root);
    } else if ui
        .add_enabled(
            !scene.objects.is_empty(),
            egui::Button::new(icon_text(icon::PLUS, "Save model to library")).min_size(full),
        )
        .on_hover_text("Keep this model, or the selected parts, as one reusable asset")
        .on_disabled_hover_text("The scene is empty")
        .clicked()
    {
        library_open_save(scene, state);
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let w = (ui.available_width() - 36.0).max(60.0);
        ui.allocate_ui(egui::vec2(w, 32.0), |ui| {
            search_field(ui, &mut state.library.search, "Search assets…");
        });
        if icon_button(ui, icon::PLUS, "New collection", false, true).clicked() {
            state.library.new_collection = Some(String::new());
        }
    });
    let mut rescan = library_new_collection(ui, state, &root);
    let collections = state.library.collections.clone();
    let search = state.library.search.trim().to_lowercase();
    let insert_at = library_insert_point(scene, camera);
    let mut shown = 0;
    egui::ScrollArea::vertical()
        .id_salt("library_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (collection, mut assets) in library_groups(&sections, &collections) {
                assets.retain(|a| library_matches(a, &search));
                if !search.is_empty() && assets.is_empty() {
                    continue;
                }
                // A search leaves places out, so the ones it shows say where they are.
                let searching = !search.is_empty();
                if !searching && places_above(collection).any(|above| state.library.collapsed.contains(above)) {
                    continue;
                }
                let folded = !searching && state.library.collapsed.contains(collection);
                let depth = if searching { 0 } else { places_above(collection).count() };
                let glyph = match collection {
                    NO_COLLECTION => icon::FOLDER,
                    _ if collection.contains('/') => icon::FOLDER_OPEN,
                    _ => icon::STACK,
                };
                let name = match collection {
                    NO_COLLECTION => UNSORTED.to_string(),
                    _ if searching => place_label(collection),
                    _ => place_name(collection).to_string(),
                };
                let below = collections.iter().find(|p| p.name == collection).map_or(assets.len(), |p| p.assets);
                let count = if searching { assets.len() } else { below };
                let here = |p: &LibraryPlace| matches!(p, LibraryPlace::Collection(path) if path.to_lowercase() == collection.to_lowercase());
                let notes = library_notes_on(scene, here);
                let tip = match notes {
                    0 => "Tell your agent what to change here".to_string(),
                    n => plural(n, "open comment", "open comments"),
                };
                let button = [(icon::CHAT_CIRCLE_TEXT, tip.as_str(), if notes > 0 { ACCENT } else { SUBTLE })];
                let button = if collection == NO_COLLECTION { &[] } else { &button[..] };
                let (clicked, comment) =
                    folder_row(ui, 16.0 * depth as f32, Some(folded), false, glyph, &name, count, button);
                if comment.is_some() {
                    open_library(state);
                    state.library.collection = Some(collection.to_string());
                    state.library.notes.open = true;
                    if notes == 0 {
                        state.library.notes.write(LibraryPlace::Collection(collection.to_string()));
                    }
                }
                if clicked && !state.library.collapsed.remove(collection) {
                    state.library.collapsed.insert(collection.to_string());
                }
                if folded {
                    continue;
                }
                if assets.is_empty() && !has_folders(&collections, collection) {
                    ui.horizontal(|ui| {
                        ui.add_space(30.0);
                        ui.label(small_muted("No assets here yet."));
                    });
                }
                for asset in assets {
                    shown += 1;
                    rescan |= library_asset_row(ui, state, &root, asset, insert_at, comparing);
                }
            }
            if shown == 0 && !search.is_empty() {
                ui.add_space(12.0);
                ui.label(small_muted("No assets match your search."));
            } else if shown == 0 && collections.is_empty() {
                ui.add_space(12.0);
                ui.label(small_muted(
                    "Your library is empty. Save this model as an asset, or ask your agent to build some. Assets stay available in every scene.",
                ));
            }
        });
    if rescan {
        state.library.scanned = None;
        ui.ctx().request_repaint();
    }
}

/// One asset in the tab's list: thumbnail, name, counts, and add / delete buttons. Returns
/// true when the library changed.
pub(super) fn library_asset_row(
    ui: &mut egui::Ui,
    state: &mut UiState,
    root: &std::path::Path,
    asset: &crate::library::AssetInfo,
    insert_at: InsertSpot,
    comparing: bool,
) -> bool {
    let (delete, armed) = library_delete_button(state, &asset.reference());
    let (rect, row) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 58.0), egui::Sense::click());
    if row.hovered() {
        ui.painter().rect_filled(rect, 6, HOVER_ROW);
    }
    let add_tip = if comparing { "Return to the live scene to add assets" } else { "Add to the scene" };
    let (pressed, right) = row_buttons(
        ui,
        rect,
        row.id,
        &[(icon::PLUS, add_tip, if comparing { SUBTLE } else { ACCENT }), delete],
    );
    let thumb = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 28.0, rect.center().y - 24.0),
        egui::vec2(64.0, 48.0),
    );
    paint_thumbnail(ui, state, asset, thumb, 20.0);
    let text_left = thumb.right() + 10.0;
    let p = ui.painter().with_clip_rect(egui::Rect::from_min_max(
        egui::pos2(text_left, rect.top()),
        egui::pos2(right - 4.0, rect.bottom()),
    ));
    p.text(
        egui::pos2(text_left, rect.center().y - 9.0),
        egui::Align2::LEFT_CENTER,
        &asset.name,
        medium_font(13.5),
        TEXT,
    );
    p.text(
        egui::pos2(text_left, rect.center().y + 10.0),
        egui::Align2::LEFT_CENTER,
        format!("{} · {} faces", plural(asset.parts, "part", "parts"), compact_count(asset.faces)),
        FontId::proportional(11.5),
        SUBTLE,
    );
    let row = row.on_hover_ui(|ui| library_asset_tip(ui, asset));
    let add = pressed == Some(0) || (row.double_clicked() && pressed.is_none());
    library_asset_actions(ui, state, root, asset, insert_at, comparing, add, pressed == Some(1), armed)
}

pub(super) const LIBRARY_CARD: egui::Vec2 = egui::vec2(216.0, 244.0);

/// One asset in the library view: a large preview with its name, counts and actions. It can be
/// dragged from the collection or folder it is shown in, `place`, to another one.
/// Returns true when the library changed.
#[allow(clippy::too_many_arguments)]
pub(super) fn library_asset_card(
    ui: &mut egui::Ui,
    scene: &Scene,
    state: &mut UiState,
    root: &std::path::Path,
    asset: &crate::library::AssetInfo,
    place: &str,
    insert_at: InsertSpot,
    comparing: bool,
) -> bool {
    let (delete, armed) = library_delete_button(state, &asset.reference());
    let (rect, card) = ui.allocate_exact_size(LIBRARY_CARD, egui::Sense::click_and_drag());
    if card.drag_started() {
        card.dnd_set_drag_payload(AssetDrag {
            asset: asset.reference(),
            name: asset.name.clone(),
            from: place.to_string(),
        });
        state.library.picker = None;
    }
    let hovered = ui.rect_contains_pointer(rect);
    ui.painter().rect(
        rect,
        10,
        if hovered { CARD_HI } else { CARD },
        egui::Stroke::new(1.0_f32, if hovered { ACCENT.gamma_multiply(0.45) } else { BORDER }),
        egui::StrokeKind::Inside,
    );
    let inner = rect.shrink(8.0);
    let thumb = egui::Rect::from_min_size(inner.min, egui::vec2(inner.width(), inner.width() * 0.75));
    paint_thumbnail(ui, state, asset, thumb, 40.0);
    let on_launch = state.library.on_launch;
    let mut overlay_clicked = false;
    let reference = asset.reference();
    let notes = library_notes_on(scene, |p| matches!(p, LibraryPlace::Asset(path) if path.to_lowercase() == reference.to_lowercase()));
    if hovered || notes > 0 {
        let button = egui::Rect::from_min_size(egui::pos2(thumb.right() - 32.0, thumb.top() + 4.0), egui::vec2(28.0, 28.0));
        let comment = ui
            .interact(button, card.id.with("comment"), egui::Sense::click())
            .on_hover_text(if notes > 0 { plural(notes, "open comment", "open comments") } else { "Tell your agent what to change about this asset".into() });
        ui.painter().rect_filled(button, 7, PANEL.gamma_multiply(if comment.hovered() { 1.0 } else { 0.85 }));
        let color = if notes > 0 || comment.hovered() { ACCENT } else { TEXT };
        ui.painter().text(button.center(), egui::Align2::CENTER_CENTER, icon::CHAT_CIRCLE_TEXT, FontId::proportional(17.0), color);
        if comment.clicked() {
            overlay_clicked = true;
            state.library.notes.write(LibraryPlace::Asset(reference));
        }
    }
    let on_picture = |ui: &egui::Ui, rect: egui::Rect, id: &str, text: String, tip: &str| {
        let button = ui.interact(rect, card.id.with(id), egui::Sense::click()).on_hover_text(tip);
        ui.painter().rect_filled(rect, 7, PANEL.gamma_multiply(if button.hovered() { 1.0 } else { 0.85 }));
        let color = if button.hovered() { ACCENT } else { TEXT };
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, medium_font(12.5), color);
        button.clicked()
    };
    if hovered && asset.versions > 0 {
        let rect = egui::Rect::from_min_size(egui::pos2(thumb.right() - 64.0, thumb.top() + 4.0), egui::vec2(28.0, 28.0));
        if on_picture(ui, rect, "versions", icon::CLOCK_COUNTER_CLOCKWISE.into(), "Earlier versions") {
            overlay_clicked = true;
            toggle_library_picker(ui, state, PickerFor::Versions(asset.reference()), rect);
        }
    }
    // What is saved without a place waits here to be sorted.
    if place == NO_COLLECTION {
        let rect = egui::Rect::from_min_size(egui::pos2(thumb.left() + 4.0, thumb.bottom() - 30.0), egui::vec2(94.0, 26.0));
        if on_picture(ui, rect, "move", icon_text(icon::STACK, "Move to…"), "Move it to a collection or folder") {
            overlay_clicked = true;
            toggle_library_picker(ui, state, PickerFor::Asset(asset.reference()), rect);
        }
    }
    let p = ui.painter().with_clip_rect(inner);
    p.text(
        egui::pos2(inner.left() + 2.0, thumb.bottom() + 16.0),
        egui::Align2::LEFT_CENTER,
        &asset.name,
        medium_font(14.0),
        TEXT,
    );
    p.text(
        egui::pos2(inner.left() + 2.0, thumb.bottom() + 35.0),
        egui::Align2::LEFT_CENTER,
        format!("{} · {} faces", plural(asset.parts, "part", "parts"), compact_count(asset.faces)),
        FontId::proportional(11.5),
        SUBTLE,
    );
    let strip = egui::Rect::from_min_max(egui::pos2(inner.left(), inner.bottom() - 28.0), inner.max);
    let tint = if comparing { SUBTLE } else { ACCENT };
    let add_clicked = if on_launch {
        false
    } else {
        let add_rect = egui::Rect::from_min_size(strip.min, egui::vec2(62.0, 28.0));
        let add = ui
            .interact(add_rect, card.id.with("add"), if comparing { egui::Sense::hover() } else { egui::Sense::click() })
            .on_hover_text(if comparing {
                "Return to the live scene to add assets"
            } else {
                "Add a copy to the current scene, beside what is already there"
            });
        ui.painter().rect(
            add_rect,
            7,
            tint.gamma_multiply(if add.hovered() { 0.26 } else { 0.14 }),
            egui::Stroke::new(1.0_f32, tint.gamma_multiply(0.5)),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            add_rect.center(),
            egui::Align2::CENTER_CENTER,
            icon_text(icon::PLUS, "Add"),
            medium_font(12.5),
            tint,
        );
        add.clicked()
    };
    // "Open" starts a new project holding just this asset; the current project is saved first.
    let open_rect = if on_launch {
        egui::Rect::from_min_size(strip.min, egui::vec2(72.0, 28.0))
    } else {
        egui::Rect::from_min_size(egui::pos2(strip.min.x + 66.0, strip.top()), egui::vec2(52.0, 28.0))
    };
    let open = ui
        .interact(open_rect, card.id.with("open"), if comparing { egui::Sense::hover() } else { egui::Sense::click() })
        .on_hover_text(if comparing {
            "Return to the live scene first"
        } else {
            "Open in a new project of its own. The current project is saved first."
        });
    if on_launch {
        ui.painter().rect(
            open_rect,
            7,
            tint.gamma_multiply(if open.hovered() { 0.26 } else { 0.14 }),
            egui::Stroke::new(1.0_f32, tint.gamma_multiply(0.5)),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            open_rect.center(),
            egui::Align2::CENTER_CENTER,
            "Open",
            medium_font(12.5),
            tint,
        );
    } else {
        ui.painter().rect(
            open_rect,
            7,
            if open.hovered() && !comparing { Color32::from_rgb(53, 55, 78) } else { Color32::TRANSPARENT },
            egui::Stroke::new(1.0_f32, BORDER),
            egui::StrokeKind::Inside,
        );
        ui.painter().text(
            open_rect.center(),
            egui::Align2::CENTER_CENTER,
            "Open",
            medium_font(12.5),
            if comparing { SUBTLE } else { TEXT },
        );
    }
    let in_collections = if asset.collections.is_empty() { SUBTLE } else { ACCENT };
    let (pressed, buttons_left) = row_buttons(
        ui,
        strip,
        card.id,
        &[
            (icon::STACK, "Add to a collection", in_collections),
            (icon::EXPORT, "Export for Godot or Blender", SUBTLE),
            delete,
        ],
    );
    let card = if on_launch && !comparing {
        card.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        card
    };
    let card_clicked = card.clicked();
    card.on_hover_ui(|ui| library_asset_tip(ui, asset));
    if open.clicked() || (on_launch && !comparing && card_clicked && !overlay_clicked && pressed.is_none()) {
        open_library_asset(state, asset);
    }
    if pressed == Some(0) {
        let anchor = egui::Rect::from_min_size(egui::pos2(buttons_left, strip.top()), egui::vec2(26.0, 28.0));
        toggle_library_picker(ui, state, PickerFor::Asset(asset.reference()), anchor);
    }
    if pressed == Some(1) {
        library_open_export(state, root, Some(asset.reference()));
        state.library.export_collection = Some(crate::library::collection_of(place).to_string());
    }
    library_asset_actions(ui, state, root, asset, insert_at, comparing, add_clicked, pressed == Some(2), armed)
}

/// The full-window library: collections and their folders on the left, a grid of asset previews on the right.
pub(super) fn draw_library_view(
    ctx: &egui::Context,
    scene: &mut Scene,
    camera: &OrbitCamera,
    state: &mut UiState,
    comparing: bool,
) {
    if !state.library.open {
        return;
    }
    use crate::library;
    let root = library::root();
    library_refresh(ctx, state, &root);
    state.library.notes.follow(&scene.library);
    let sections = state.library.sections.clone();
    let total: usize = sections.iter().flat_map(|s| &s.subsections).map(|s| s.assets.len()).sum();
    let insert_at = library_insert_point(scene, camera);
    let screen = ctx.screen_rect();
    let mut close = false;
    let mut rescan = false;

    egui::Area::new("library_view".into())
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, scrim) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
            let panel = if state.library.on_launch {
                screen
            } else {
                ui.painter().rect_filled(rect, 0, Color32::from_black_alpha(170));
                egui::Rect::from_center_size(
                    screen.center(),
                    egui::vec2((screen.width() - 64.0).min(1280.0), screen.height() - 72.0),
                )
            };
            // Clicks on the panel's own background must not fall through to the scrim.
            ui.interact(panel, ui.id().with("library_panel"), egui::Sense::click());
            if state.library.on_launch {
                ui.painter().rect_filled(panel, 0, PANEL);
            } else {
                ui.painter().rect(
                    panel,
                    14,
                    PANEL,
                    egui::Stroke::new(1.0_f32, BORDER),
                    egui::StrokeKind::Inside,
                );
            }
            // With an asset's collections open, a click beside them closes only that list.
            close |= !state.library.on_launch && scrim.clicked() && state.library.picker.is_none();

            let inner = panel.shrink(18.0);
            let mut top = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(egui::Rect::from_min_size(inner.min, egui::vec2(inner.width(), 34.0)))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            top.label(RichText::new(icon::BOOKS).size(22.0).color(ACCENT));
            top.heading("Asset library");
            top.label(small_muted(format!(
                "{} · {}",
                plural(state.library.collections.iter().filter(|p| !p.name.contains('/')).count(), "collection", "collections"),
                plural(total, "asset", "assets")
            )));
            top.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !state.library.on_launch {
                    close |= icon_button(ui, icon::X, "Close  ·  Esc", false, true).clicked();
                }
                if state.library.on_launch {
                    let empty_tip = match state.library.collection.as_deref().filter(|p| *p != NO_COLLECTION) {
                        Some(place) => format!("Start a new empty project in {}", place_label(place)),
                        None => "Start a new empty project".into(),
                    };
                    if primary_button(ui, &icon_text(icon::FILE_PLUS, "New empty project"), !comparing)
                        .on_hover_text(empty_tip)
                        .clicked()
                    {
                        start_empty_project(state);
                    }
                    continue_button(ui, scene, state);
                } else if primary(ui, &icon_text(icon::PLUS, "Save current model"), !scene.objects.is_empty())
                {
                    state.library.export_scope = None;
                    library_open_save(scene, state);
                }
                if tool_button(
                    ui,
                    &icon_text(icon::EXPORT, "Export"),
                    total > 0,
                    "Export the assets shown here for Godot or Blender",
                    "There is nothing to export yet",
                ) {
                    state.library.save_open = false;
                    library_open_export(state, &root, None);
                }
                let open = library_notes_on(scene, |_| true);
                let mut label = if screen.width() < 1240.0 { icon::CHATS_CIRCLE.to_string() } else { icon_text(icon::CHATS_CIRCLE, "Feedback") };
                if open > 0 {
                    label += &format!("  {open}");
                }
                let shown = state.library.notes.open;
                if ui.selectable_label(shown, label).on_hover_text("Your comments on collections, folders and assets").clicked() {
                    state.library.notes.open = !shown;
                }
                ui.allocate_ui_with_layout(egui::vec2(280.0, 32.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    search_field(ui, &mut state.library.search, "Search assets…");
                });
            });
            let search = state.library.search.trim().to_lowercase();

            let body = egui::Rect::from_min_max(egui::pos2(inner.left(), inner.top() + 48.0), inner.max);
            ui.painter().line_segment(
                [egui::pos2(panel.left(), body.top() - 8.0), egui::pos2(panel.right(), body.top() - 8.0)],
                egui::Stroke::new(1.0_f32, BORDER),
            );
            let nav_rect = egui::Rect::from_min_max(body.min, egui::pos2(body.left() + 230.0, body.bottom()));
            let mut grid_rect = egui::Rect::from_min_max(egui::pos2(nav_rect.right() + 18.0, body.top()), body.max);
            if state.library.notes.open {
                let notes_rect = egui::Rect::from_min_max(egui::pos2(body.right() - 312.0, body.top()), body.max);
                grid_rect.max.x = notes_rect.left() - 18.0;
                let line = notes_rect.left() - 9.0;
                ui.painter().line_segment(
                    [egui::pos2(line, body.top() - 8.0), egui::pos2(line, panel.bottom())],
                    egui::Stroke::new(1.0_f32, BORDER),
                );
                let mut notes = ui.new_child(
                    egui::UiBuilder::new().max_rect(notes_rect).layout(egui::Layout::top_down(egui::Align::Min)),
                );
                feedback::library_column(&mut notes, scene, state);
            }
            ui.painter().line_segment(
                [
                    egui::pos2(nav_rect.right() + 9.0, body.top() - 8.0),
                    egui::pos2(nav_rect.right() + 9.0, panel.bottom()),
                ],
                egui::Stroke::new(1.0_f32, BORDER),
            );

            // ---- Collections
            let mut nav = ui.new_child(
                egui::UiBuilder::new().max_rect(nav_rect).layout(egui::Layout::top_down(egui::Align::Min)),
            );
            egui::ScrollArea::vertical()
                .id_salt("library_nav")
                .auto_shrink([false, false])
                .show(&mut nav, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let (clicked, _) = folder_row(
                        ui,
                        0.0,
                        None,
                        state.library.collection.is_none(),
                        icon::SQUARES_FOUR,
                        "All assets",
                        total,
                        &[],
                    );
                    if clicked {
                        state.library.collection = None;
                    }
                    ui.add_space(8.0);
                    rescan |= library_collection_list(ui, scene, state, &root);
                    ui.add_space(12.0);
                    let path = root.to_string_lossy();
                    truncated(ui, small_muted(format!("Stored in {path}")), &path);
                });

            // ---- Previews
            let mut grid = ui.new_child(
                egui::UiBuilder::new().max_rect(grid_rect).layout(egui::Layout::top_down(egui::Align::Min)),
            );
            egui::ScrollArea::vertical()
                .id_salt("library_grid")
                .auto_shrink([false, false])
                .show(&mut grid, |ui| {
                    if state.library.save_open {
                        ui.scope(|ui| {
                            ui.set_max_width(420.0);
                            library_save_form(ui, scene, state, &sections, &root);
                        });
                        ui.add_space(10.0);
                    } else if state.library.export_scope.is_some() {
                        ui.scope(|ui| {
                            ui.set_max_width(460.0);
                            library_export_form(ui, state, &sections, &root, &search);
                        });
                        ui.add_space(10.0);
                    }
                    let mut shown = 0;
                    let collections = state.library.collections.clone();
                    let mut groups = library_groups(&sections, &collections);
                    if let Some(chosen) = &state.library.collection {
                        groups.retain(|(place, _)| {
                            place == chosen || (chosen != NO_COLLECTION && library::is_within(place, chosen))
                        });
                    }
                    for (collection, mut assets) in groups {
                        assets.retain(|a| library_matches(a, &search));
                        if assets.is_empty() && !search.is_empty() {
                            continue;
                        }
                        let top = ui.cursor().min;
                        rescan |= library_group_heading(ui, scene, state, &root, collection, assets.len());
                        if assets.is_empty() {
                            if !has_folders(&collections, collection) {
                                ui.label(small_muted("No assets here yet. Drag some here, or use Add assets."));
                            }
                            shown += 1;
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(12.0, 12.0);
                            for asset in assets {
                                shown += 1;
                                rescan |= library_asset_card(ui, scene, state, &root, asset, collection, insert_at, comparing);
                            }
                        });
                        // The whole group takes what is dropped on it.
                        let bottom = egui::pos2(ui.max_rect().right() - 12.0, ui.cursor().min.y);
                        if let Some(drag) = library_drop(ui, egui::Rect::from_min_max(top, bottom).expand(4.0), collection) {
                            rescan |= library_drop_asset(state, &drag, collection);
                        }
                        ui.add_space(14.0);
                    }
                    if shown == 0 && !state.library.save_open {
                        ui.add_space(40.0);
                        ui.vertical_centered(|ui| {
                            ui.label(RichText::new(icon::BOOKS).size(40.0).color(SUBTLE));
                            ui.label(semibold(
                                if total == 0 { "Your library is empty" } else { "Nothing to show here" },
                                16.0,
                            ));
                            ui.label(small_muted(if total == 0 && state.library.on_launch {
                                "Start with an empty project, or ask your agent to build assets for your library."
                            } else if total == 0 {
                                "Save the current model as an asset, or ask your agent to build some.\nAssets stay available in every project."
                            } else if !search.is_empty() {
                                "No assets match your search."
                            } else {
                                "Every asset is in a collection."
                            }));
                            if total == 0 && state.library.on_launch {
                                ui.add_space(10.0);
                                if primary(ui, &icon_text(icon::FILE_PLUS, "Start empty project"), !comparing) {
                                    start_empty_project(state);
                                }
                            }
                        });
                    }
                });
        });
    // Escape first closes whatever is open inside the view. An editor has taken it by now.
    let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    rescan |= library_picker(ctx, state, &root);
    if let Some(drag) = egui::DragAndDrop::payload::<AssetDrag>(ctx)
        && let Some(pos) = ctx.input(|i| i.pointer.latest_pos())
    {
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        egui::Area::new("library_drag".into())
            .order(egui::Order::Tooltip)
            .interactable(false)
            .fixed_pos(pos + egui::vec2(14.0, 10.0))
            .show(ctx, |ui| {
                // The area is as wide as the last name that was dragged.
                overlay_frame().show(ui, |ui| ui.add(egui::Label::new(semibold(&drag.name, 13.5)).extend()))
            });
    }

    if rescan {
        state.library.scanned = None;
        ctx.request_repaint();
    }
    if escape {
        // The palette draws above this view and takes Escape itself.
        if state.palette_open {
        } else if state.library.picker.take().is_some() {
        } else if state.library.new_collection.take().is_some() {
        } else if state.library.new_subfolder.take().is_some() {
        } else if state.library.rename_collection.take().is_some() {
        } else if state.library.save_open {
            state.library.save_open = false;
        } else if state.library.export_scope.take().is_some() {
        } else if state.library.notes.on.take().is_some() {
        } else if !state.library.on_launch {
            close = true;
        }
    }
    if close {
        state.library.open = false;
    }
    if !state.library.open {
        state.library.picker = None;
        state.library.on_launch = false;
    }
}

#[cfg(test)]
mod library_view_tests {
    use super::*;
    use crate::mesh::Mesh;

    /// Saves a model with the form, changes it and updates the asset from the top bar.
    #[test]
    fn the_top_bar_updates_an_asset_in_one_click() {
        let root = std::env::temp_dir().join(format!("rust_modeler_library_update_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        let mut scene = Scene::empty();
        scene.add_mesh_object("Lamp", Mesh::cube(1.0), [0.6, 0.4, 0.2]);
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let mut time = 0.0;
        let mut frame = |scene: &mut Scene, state: &mut UiState, comparing: bool, events: Vec<egui::Event>| {
            time += 0.5;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                draw_header(ctx, scene, &UndoHistory::default(), state, comparing, false);
                egui::SidePanel::left("scene_panel").exact_width(300.0).show(ctx, |ui| {
                    scene_library_tab(ui, scene, &OrbitCamera::default(), state, comparing);
                });
            });
            link_saved_parts(scene, state);
            let texts = output.shapes.iter().filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect().center())),
                _ => None,
            });
            texts.collect::<Vec<_>>()
        };
        let mut press = |scene: &mut Scene, state: &mut UiState, comparing: bool, text: &str| {
            let texts = frame(scene, state, comparing, vec![]);
            let pos = texts.iter().find(|(t, _)| t.contains(text)).map(|t| t.1)?;
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(scene, state, comparing, vec![egui::Event::PointerMoved(pos), button(true)]);
            frame(scene, state, comparing, vec![button(false)]);
            Some(())
        };
        let colors = || -> Vec<[f32; 3]> {
            let info = crate::library::find_asset(&root, "Lamp").unwrap();
            crate::library::load_asset(&info).unwrap().objects.iter().map(|o| o.color).collect()
        };

        let mut state = UiState::default();
        assert!(press(&mut scene, &mut state, false, "Update").is_none(), "nothing to update yet");
        library_open_save(&scene, &mut state);
        press(&mut scene, &mut state, false, "Save to library").unwrap();
        assert_eq!((state.last_error.take(), colors()), (None, vec![[0.6, 0.4, 0.2]]));
        assert!(state.scene_dirty_for_disk);

        // The model is the asset now, and saving the project updates that.
        scene.selected_object = Some(0);
        assert!(scene.library_asset.is_some());
        assert!(press(&mut scene, &mut state, false, "Update").is_none());

        // Two copies: the button is about the selected one, and waits when both are.
        // The asset is from before there were ids and gets one now, which the last look at the library
        // does not know.
        scene.library_asset = None;
        let meta = root.join("General/General/Lamp.meta.json");
        let mut old: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta).unwrap()).unwrap();
        assert!(old.as_object_mut().unwrap().remove("id").is_some());
        std::fs::write(&meta, old.to_string()).unwrap();
        state.library.scanned = None;
        press(&mut scene, &mut state, false, "Open library").unwrap();
        state.library.open = false;
        for _ in 0..2 {
            let (_, asset) = crate::library::open_asset(&root, "Lamp").unwrap();
            crate::library::insert_asset(&mut scene, &asset, Vec3::X, 0.0, 1.0);
        }
        scene.objects.remove(0);
        scene.selected_object = None;
        assert!(press(&mut scene, &mut state, false, "Update").is_none());
        scene.objects[1].color = [0.9; 3];
        scene.selected_object = Some(1);
        scene.objects[0].mesh.selected_faces.insert(0);
        press(&mut scene, &mut state, false, "Update in library").unwrap();
        scene.objects[0].mesh.clear_selection();
        press(&mut scene, &mut state, true, "Update “Lamp” in library").unwrap();
        assert_eq!(colors(), [[0.6, 0.4, 0.2]], "not for both, and not while an older version is shown");
        press(&mut scene, &mut state, false, "Update “Lamp” in library").unwrap();
        assert_eq!((state.last_error.take(), colors()), (None, vec![[0.9; 3]]));
        assert_eq!(state.toast.as_ref().unwrap().text, "Updated “Lamp” in the library");

        // A model an agent saved is tied to its asset by the window.
        scene = Scene::empty();
        scene.add_mesh_object("Stool", Mesh::cube(1.0), [0.4; 3]);
        let save = crate::ipc::IpcRequest {
            tool: "library_save_asset".into(),
            args: serde_json::json!({ "name": "Bar stool", "all": true, "thumbnail": false }),
        };
        let mut history = UndoHistory::default();
        assert!(crate::library::dispatch(&save, &mut scene, &mut history, &mut state).unwrap().ok);
        assert!(scene.library_asset.is_none());
        press(&mut scene, &mut state, false, "Open library").unwrap();
        state.library.open = false;
        assert_eq!(scene.library_asset, Some(crate::library::find_asset(&root, "Bar stool").unwrap().id));
        scene.objects[0].color = [0.7; 3];

        // Saved for a project that is no longer open: parts with the same ids are not that model.
        let mut other = scene.new_project("Other");
        other.objects = scene.objects.clone();
        other.objects.iter_mut().for_each(|o| o.library = None);
        let saved = SavedAsset {
            asset: scene.library_asset.clone().unwrap(),
            parts: vec![scene.objects[0].id],
            whole_model: true,
            project: scene.project_generation,
        };
        state.library.saved.push(saved);
        link_saved_parts(&mut other, &mut state);
        assert!(other.library_asset.is_none() && other.objects[0].library.is_none());

        // A copy from before there were ties, with the name of two assets: it asks once.
        for (place, section) in [("Game/Props", "One"), ("Game", "Two")] {
            let options = crate::library::SaveOptions {
                section,
                subsection: "General",
                name: "Ember",
                description: "",
                tags: Vec::new(),
                overwrite: false,
            };
            let info = crate::library::save_asset(&root, &scene, &[0], options).unwrap();
            crate::library::set_in_collection(&info, place, true).unwrap();
        }
        let ember = |section: &str| {
            let info = crate::library::find_asset(&root, &format!("{section}/General/Ember")).unwrap();
            crate::library::load_asset(&info).unwrap().objects[0].color
        };
        // A project already tied to the other Ember can switch without first overwriting it.
        let projects = root.join(".projects");
        crate::project::set_test_folder("RUST_MODELER_PROJECTS", &projects);
        let mut editor = crate::comment_loop_tests::Editor::new();
        let original = crate::library::find_asset(&root, "Two/General/Ember").unwrap();
        crate::library::tie_project(&mut editor.scene, &original.id);
        editor.scene.project_name = "Ember".into();
        let path = projects.join("Ember.spatial.json");
        editor.scene.project_path = Some(path.to_string_lossy().into_owned());
        editor.scene.objects[0].color = [0.2; 3];
        press(&mut editor.scene, &mut editor.ui, false, "Save to…").unwrap();
        assert!(editor.ui.actions.is_empty());
        press(&mut editor.scene, &mut editor.ui, false, "Nothing");
        press(&mut editor.scene, &mut editor.ui, false, "Save currently updates").unwrap();
        press(&mut editor.scene, &mut editor.ui, false, "Game › Props").unwrap();
        let request = editor.ui.actions.pop().unwrap();
        assert_eq!(request.tool, "save_project");
        assert_eq!(request.args["library_asset"], "One/General/Ember");
        let result = editor.call(&request.tool, request.args.clone());
        assert!(result.ok, "{}", result.message);
        after_action(&mut editor.ui, &request, &result, &mut OrbitCamera::default(), None);
        assert!(editor.ui.toast.as_ref().unwrap().text.contains("“Ember” · Game › Props"));
        assert_eq!((ember("One"), ember("Two")), ([0.2; 3], [0.7; 3]));
        editor.scene = crate::project::load(&path).unwrap().scene;
        editor.scene.objects[0].color = [0.7; 3];
        press(&mut editor.scene, &mut editor.ui, false, " Save").unwrap();
        let request = editor.ui.actions.pop().unwrap();
        assert_eq!(request.tool, "save_project");
        assert!(request.args["library_asset"].is_null());
        let result = editor.call(&request.tool, request.args);
        assert!(result.ok && result.message.contains("Game › Props"), "{}", result.message);
        assert_eq!((ember("One"), ember("Two")), ([0.7; 3], [0.7; 3]));
        let _ = std::fs::remove_dir_all(&projects);

        scene = Scene::empty();
        scene.add_mesh_object("Floor", Mesh::cube(1.0), [0.5; 3]);
        state.library.scanned = None;
        assert!(press(&mut scene, &mut state, false, "Update").is_none(), "the floor is no asset");
        scene.selected_object = Some(scene.add_mesh_object("Ember/Fur", Mesh::cube(1.0), [0.9, 0.5, 0.1]));
        assert!(press(&mut scene, &mut state, false, "Game › Props").is_none());
        press(&mut scene, &mut state, false, "Update in library").unwrap();
        assert_eq!((ember("One"), ember("Two")), ([0.7; 3], [0.7; 3]), "not before the answer");
        assert!(press(&mut scene, &mut state, false, "Add as a new asset").is_none(), "that is for projects");
        press(&mut scene, &mut state, false, "Game › Props").unwrap();
        assert_eq!((state.last_error.take(), ember("One"), ember("Two")), (None, [0.9, 0.5, 0.1], [0.7; 3]));
        scene.objects[1].color = [0.1; 3];
        press(&mut scene, &mut state, false, "Update “Ember” in library").unwrap();
        assert_eq!((ember("One"), ember("Two")), ([0.1; 3], [0.7; 3]), "one click from then on");

        // Deleted by an agent a moment ago: a click says so, and then the other one of that name is left.
        let info = crate::library::find_asset(&root, "One/General/Ember").unwrap();
        crate::library::delete_asset(&root, &info).unwrap();
        press(&mut scene, &mut state, false, "Update “Ember” in library").unwrap();
        assert_eq!(state.last_error.take().as_deref(), Some("This asset is no longer in the library"));
        press(&mut scene, &mut state, false, "Update in library").unwrap();
        assert!(press(&mut scene, &mut state, false, "Game › Props").is_none(), "the deleted one is not offered");
        assert_eq!(ember("Two"), [0.7; 3], "not before the answer");
        // By its details, because the Library tab shows "Game" too.
        press(&mut scene, &mut state, false, "1 part · saved").unwrap();
        assert_eq!((state.last_error.take(), ember("Two")), (None, [0.1; 3]));
        let info = crate::library::find_asset(&root, "Two/General/Ember").unwrap();
        crate::library::delete_asset(&root, &info).unwrap();
        state.library.scanned = None;
        assert!(press(&mut scene, &mut state, false, "Update").is_none(), "no asset of that name is left");

        // A saved project has the name of an asset. The list under Save asks about the project, also with a
        // copy of something else selected, and saves it once more with the answer.
        let (_, lamp) = crate::library::open_asset(&root, "Lamp").unwrap();
        scene.selected_object = crate::library::insert_asset(&mut scene, &lamp, Vec3::X, 0.0, 1.0).first().copied();
        let ask = |state: &mut UiState| {
            let request = crate::ipc::IpcRequest { tool: "save_project".into(), args: serde_json::json!({}) };
            let library = serde_json::json!({ "status": "which asset", "candidates": ["General/General/Bar stool"] });
            let response = crate::ipc::IpcResponse::success("Saved", serde_json::json!({ "library": library }));
            after_action(state, &request, &response, &mut OrbitCamera::default(), None);
        };
        for (answer, asset) in [("Add as a new asset", "new"), ("1 part · saved", "General/General/Bar stool")] {
            ask(&mut state);
            // The first frame of a list only measures it.
            press(&mut scene, &mut state, false, "Nothing");
            press(&mut scene, &mut state, false, "The project is saved").unwrap();
            assert!(state.actions.is_empty() && state.library.asking.is_some());
            press(&mut scene, &mut state, false, answer).unwrap();
            let request = state.actions.pop().unwrap();
            assert_eq!((request.tool.as_str(), &request.args["library_asset"]), ("save_project", &asset.into()));
            assert!(press(&mut scene, &mut state, false, answer).is_none() && state.library.asking.is_none(), "it is answered");
        }
        // An agent opens another project before the answer, which would be about that one.
        ask(&mut state);
        press(&mut scene, &mut state, false, "The project is saved").unwrap();
        scene.project_generation += 1;
        assert!(press(&mut scene, &mut state, false, "Add as a new asset").is_none() && state.actions.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Puts an asset in a new collection with the mouse and keyboard, as a user does.
    #[test]
    fn an_asset_is_added_to_a_collection_from_its_card() {
        let root = std::env::temp_dir().join(format!("rust_modeler_library_clicks_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        let mut scene = Scene::empty();
        scene.add_mesh_object("Lamp", Mesh::cube(1.0), [0.6, 0.4, 0.2]);
        library_open_save(&scene, &mut UiState::default());
        for name in ["Lamp", "Stool"] {
            crate::library::save_asset(&root, &scene, &[0], crate::library::SaveOptions {
                section: "Furniture",
                subsection: "Small",
                name,
                description: "",
                tags: Vec::new(),
                overwrite: false,
            }).unwrap();
        }
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let camera = OrbitCamera::default();
        let time = std::cell::Cell::new(0.0);
        // Runs one frame and returns every text on screen with its place.
        let frame = |state: &mut UiState, events: Vec<egui::Event>| -> Vec<(String, egui::Pos2)> {
            time.set(time.get() + 0.5);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))),
                time: Some(time.get()),
                events,
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| draw_library_view(ctx, &mut scene.clone(), &camera, state, false));
            output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect().center())),
                    _ => None,
                })
                .collect()
        };
        let press = |state: &mut UiState, pos: egui::Pos2| {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(state, vec![egui::Event::PointerMoved(pos)]);
            frame(state, vec![button(true)]);
            frame(state, vec![button(false)]);
            frame(state, vec![])
        };
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let place = |texts: &[(String, egui::Pos2)], text: &str| -> Vec<egui::Pos2> {
            texts.iter().filter(|(t, _)| t == text).map(|(_, pos)| *pos).collect()
        };
        let in_collection = |asset: &str| crate::library::find_asset(&root, asset).unwrap().collections;
        // The collections buttons of the cards: the stacks in line with an export button.
        let card_buttons = |texts: &[(String, egui::Pos2)]| -> Vec<egui::Pos2> {
            let exports = place(texts, icon::EXPORT);
            let mut stacks = place(texts, icon::STACK);
            stacks.retain(|s| exports.iter().any(|e| (e.y - s.y).abs() < 3.0 && (e.x - s.x - 26.0).abs() < 3.0));
            stacks
        };

        let mut state = UiState::default();
        state.library.open = true;
        frame(&mut state, vec![]);
        let texts = frame(&mut state, vec![]);
        // With no collection yet, the only stacks are on the two cards.
        let cards = card_buttons(&texts);
        assert_eq!((cards.len(), place(&texts, icon::STACK).len()), (2, 2));

        let texts = press(&mut state, cards[0]);
        press(&mut state, place(&texts, "New collection")[0]);
        frame(&mut state, vec![egui::Event::Text("Castle game".into())]);
        frame(&mut state, vec![key(egui::Key::Enter)]);
        let texts = frame(&mut state, vec![]);
        assert_eq!(state.last_error, None);
        assert_eq!(in_collection("Lamp"), ["Castle game"]);
        assert!(in_collection("Stool").is_empty());
        assert_eq!(state.library.collections[0].assets, 1, "the list on the left is up to date at once");

        // The name is in the list on the left, above its assets and, drawn last, on the switch.
        let names = place(&texts, "Castle game");
        assert_eq!(names.len(), 3);
        press(&mut state, names[2]);
        assert!(in_collection("Lamp").is_empty());
        press(&mut state, names[2]);
        assert_eq!(in_collection("Lamp"), ["Castle game"]);
        frame(&mut state, vec![key(egui::Key::Escape)]);
        assert!(state.library.picker.is_none() && state.library.open, "Escape closes only the list");

        // The lamp is now with its collection, above the stool that is in none.
        let texts = frame(&mut state, vec![]);
        let cards = card_buttons(&texts);
        assert_eq!(cards.len(), 2);
        let heading = |text: &str| place(&texts, text).last().unwrap().y;
        assert!(heading("Castle game") < cards[0].y && cards[0].y < heading(UNSORTED));
        // A click beside the list closes only the list, and another card's button moves it there.
        for beside in [egui::pos2(5.0, 5.0), cards[0]] {
            press(&mut state, cards[0]);
            assert!(state.library.picker.is_some());
            press(&mut state, beside);
            assert!(state.library.picker.is_none() && state.library.open, "{beside:?}");
        }
        press(&mut state, cards[0]);
        press(&mut state, cards[1]);
        assert_eq!(state.library.picker.as_ref().unwrap().of, PickerFor::Asset("Furniture/Small/Stool".into()));
        frame(&mut state, vec![key(egui::Key::Escape)]);

        // Choosing the collection shows its assets only; from there it takes others.
        let texts = press(&mut state, names[0]);
        assert_eq!(state.library.collection.as_deref(), Some("Castle game"));
        assert!(!place(&texts, "Lamp").is_empty() && place(&texts, "Stool").is_empty());
        let add = |texts: &[(String, egui::Pos2)]| texts.iter().find(|(t, _)| t.contains("Add assets")).unwrap().1;
        let texts = press(&mut state, add(&texts));
        press(&mut state, *place(&texts, "Stool").last().unwrap());
        assert_eq!(in_collection("Stool"), ["Castle game"]);
        press(&mut state, *place(&texts, "Stool").last().unwrap());
        assert!(in_collection("Stool").is_empty());
        frame(&mut state, vec![key(egui::Key::Escape)]);

        // A new asset goes into the collection that is shown, without a section to think of.
        library_open_save(&scene, &mut state);
        assert_eq!(state.library.save_collection, "Castle game");
        state.library.asset_name = "Torch".into();
        let texts = frame(&mut state, vec![]);
        press(&mut state, place(&texts, "Save to library")[0]);
        assert_eq!(state.last_error, None);
        assert_eq!(in_collection("Castle game/General/Torch"), ["Castle game"]);
        assert_eq!(state.library.collection.as_deref(), Some("Castle game"));

        // A folder is made inside the collection, and an asset is dragged into it and back.
        let button = |texts: &[(String, egui::Pos2)], name: &str| texts.iter().find(|(t, _)| t.contains(name)).unwrap().1;
        let texts = frame(&mut state, vec![]);
        press(&mut state, button(&texts, "New folder"));
        let texts = frame(&mut state, vec![]);
        press(&mut state, place(&texts, "Folder name")[0]);
        frame(&mut state, vec![egui::Event::Text("Props".into())]);
        frame(&mut state, vec![key(egui::Key::Enter)]);
        assert_eq!(state.last_error, None);
        let texts = frame(&mut state, vec![]);
        let drag = |state: &mut UiState, from: egui::Pos2, to: egui::Pos2| {
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(state, vec![egui::Event::PointerMoved(from)]);
            frame(state, vec![button(from, true)]);
            frame(state, vec![egui::Event::PointerMoved(from + egui::vec2(12.0, 12.0))]);
            let texts = frame(state, vec![egui::Event::PointerMoved(to)]);
            frame(state, vec![button(to, false)]);
            frame(state, vec![]);
            texts
        };
        let picture = |texts: &[(String, egui::Pos2)]| place(texts, "Lamp")[0] - egui::vec2(0.0, 60.0);
        let (row, lamp) = (place(&texts, "Props")[0], picture(&texts));
        let hanging = drag(&mut state, lamp, row);
        assert_eq!(place(&hanging, "Lamp").len(), 2, "its name follows the mouse");
        assert_eq!(in_collection("Lamp"), ["Castle game/Props"]);
        // On the group itself, beside its cards.
        let texts = frame(&mut state, vec![]);
        let heading = *place(&texts, "Castle game").iter().find(|p| p.x > 340.0).unwrap();
        drag(&mut state, picture(&texts), heading + egui::vec2(600.0, 60.0));
        assert_eq!(in_collection("Lamp"), ["Castle game"]);
        // A heading counts only its own assets, and says so when there are folders below it.
        let texts = frame(&mut state, vec![]);
        assert_eq!(place(&texts, "2 assets here").len(), 1, "the lamp and the torch");
        assert_eq!(place(&texts, "0 assets").len(), 1, "the empty folder");
        // Dropped nowhere, it stays.
        let texts = frame(&mut state, vec![]);
        drag(&mut state, picture(&texts), egui::pos2(5.0, 5.0));
        assert_eq!(in_collection("Lamp"), ["Castle game"]);
        assert!(state.library.open);

        // Two clicks delete the collection and keep the assets.
        let texts = frame(&mut state, vec![]);
        let row = heading.y;
        let bin = *place(&texts, icon::TRASH).iter().find(|p| (p.y - row).abs() < 8.0).unwrap();
        let texts = press(&mut state, bin);
        assert_eq!(state.library.collections.len(), 2);
        press(&mut state, button(&texts, "Click again to delete"));
        assert!(state.library.collections.is_empty() && state.library.collection.is_none());
        assert!(in_collection("Lamp").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Lays out the library view and the Library tab for a few frames: empty, with assets,
    /// with the save form open, filtered and searched.
    #[test]
    fn library_view_lays_out() {
        let root = std::env::temp_dir().join(format!("rust_modeler_library_view_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);

        let mut scene = Scene::empty();
        scene.project_name = "Oak bookshelf".into();
        scene.add_mesh_object("Bookshelf/Frame", Mesh::cube(1.0), [0.6, 0.4, 0.2]);
        scene.add_mesh_object("Bookshelf/Shelf", Mesh::cube(0.5), [0.6, 0.4, 0.2]);
        let camera = OrbitCamera::default();
        let mut state = UiState::default();
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let frame = |scene: &Scene, state: &mut UiState| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::SidePanel::left("scene_panel").show(ctx, |ui| {
                    scene_library_tab(ui, scene, &camera, state, false);
                });
                draw_library_view(ctx, &mut scene.clone(), &camera, state, false);
            });
        };

        state.library.open = true;
        frame(&scene, &mut state);
        assert!(state.library.sections.is_empty());

        // The whole model is the default: one asset named after the project.
        library_open_save(&scene, &mut state);
        assert_eq!(state.library.asset_name, "Oak bookshelf");
        assert!(!state.library.save_selection);
        frame(&scene, &mut state);

        let whole = crate::library::visible_parts(&scene);
        for (sub, name) in [("Bookshelves", "Oak bookshelf"), ("Bookshelves", "Pine bookshelf"), ("Chairs", "Stool")] {
            crate::library::save_asset(
                &root,
                &scene,
                &whole,
                crate::library::SaveOptions {
                    section: "Furniture",
                    subsection: sub,
                    name,
                    description: "A test asset",
                    tags: vec!["wood".into()],
                    overwrite: false,
                },
            )
            .unwrap();
        }
        crate::library::create_collection(&root, "Props/Empty").unwrap();
        state.library.scanned = None;
        state.library.save_open = false;
        frame(&scene, &mut state);
        assert_eq!((state.library.sections.len(), state.library.collections.len()), (1, 2));
        assert_eq!(state.library.sections[0].subsections[0].assets[0].parts, 2);

        state.library.collection = Some(NO_COLLECTION.into());
        state.library.search = "stool".into();
        frame(&scene, &mut state);
        state.library.collection = Some("Props".into());
        state.library.new_subfolder = Some(("Props".into(), "Lamps".into()));
        frame(&scene, &mut state);
        // The export form, for everything shown and for one asset.
        state.library.new_subfolder = None;
        state.library.collection = None;
        state.library.search.clear();
        library_open_export(&mut state, &root, None);
        state.library.export.directory = "~/game/assets".into();
        frame(&scene, &mut state);
        state.library.export.blender = true;
        state.library.export_scope = Some(Some("Furniture/Chairs/Stool".into()));
        frame(&scene, &mut state);
        assert_eq!(state.library.export.max_triangles(), None);
        state.library.export.budget = "20,000".into();
        assert_eq!(state.library.export.max_triangles(), Some(20_000));
        state.library.export_scope = None;

        // The Projects screen and the action toast lay out with and without projects.
        let projects = root.join("projects");
        crate::project::set_test_folder("RUST_MODELER_PROJECTS", &projects);
        let frame_projects = |scene: &Scene, state: &mut UiState| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                draw_projects_view(ctx, scene, state, false);
                draw_toast(ctx, &mut scene.clone(), state, Some(1));
            });
        };
        state.library.open = false;
        open_projects(&mut state, true);
        frame_projects(&scene, &mut state);
        assert!(state.projects.list.is_empty());
        std::fs::create_dir_all(&projects).unwrap();
        for name in ["Castle", "Bookshelf"] {
            crate::project::create_project(&projects, name, &scene, &camera).unwrap();
        }
        state.projects.scanned = None;
        state.projects.search = "cast".into();
        frame_projects(&scene, &mut state);
        assert_eq!(state.projects.list.len(), 2);
        state.projects.open = false;

        // Adding an asset reports it with Undo, frames it, and shows the Parts list.
        let request = crate::ipc::IpcRequest {
            tool: "library_insert_asset".into(),
            args: serde_json::json!({ "asset": "Furniture/Chairs/Stool" }),
        };
        let response = crate::ipc::IpcResponse::success(
            "Inserted",
            serde_json::json!({ "world_bounds_min": [10.0, 0.0, 0.0], "world_bounds_max": [12.0, 2.0, 2.0] }),
        );
        let mut view = OrbitCamera::default();
        state.scene_tab = 3;
        after_action(&mut state, &request, &response, &mut view, Some(1));
        assert_eq!(view.target, Vec3::new(11.0, 1.0, 1.0));
        assert_eq!(state.scene_tab, 0);
        let toast = state.toast.clone().unwrap();
        assert!(toast.undo_id == Some(1) && toast.text.contains("Stool"));
        frame_projects(&scene, &mut state);
        // A new asset stands beside the scene, on its floor, never inside it.
        let spot = library_insert_point(&scene, &camera);
        let stool = state.library.sections[0].subsections[1].assets[0].clone();
        let at = spot.position_for(&stool);
        let (_, max) = spot.bounds.unwrap();
        assert!(at.x - stool.size[0] * 0.5 > max.x && spot.picked.is_none());
        state.library.open = true;

        // A chosen collection that is gone falls back to everything.
        state.library.collection = Some("Gone".into());
        state.library.scanned = None;
        frame(&scene, &mut state);
        assert!(state.library.collection.is_none());
        assert!(state.library.open);

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The button in the top bar and Ctrl+L open the library whatever tab is shown.
    #[test]
    fn the_library_is_one_click_or_key_away() {
        let root = std::env::temp_dir().join(format!("rust_modeler_library_key_{}", std::process::id()));
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let mut scene = Scene::empty();
        let history = UndoHistory::default();
        let mut state = UiState::default();
        let mut frame = |state: &mut UiState, width: f32, events: Vec<egui::Event>| -> Vec<(String, egui::Rect)> {
            let command = events.iter().any(|e| matches!(e, egui::Event::Key { .. }));
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0))),
                modifiers: if command { egui::Modifiers::COMMAND } else { Default::default() },
                events,
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                draw_header(ctx, &mut scene, &history, state, false, false);
                library_shortcut(ctx, state);
            });
            let text = |s: &egui::epaint::ClippedShape| match &s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect())),
                _ => None,
            };
            output.shapes.iter().filter_map(text).collect()
        };
        let key = || egui::Event::Key {
            key: egui::Key::L,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        for width in [1000.0, 1100.0, 1280.0, 1600.0] {
            frame(&mut state, width, vec![]);
            let texts = frame(&mut state, width, vec![]);
            let (_, button) = texts.iter().find(|(t, _)| t.contains(icon::BOOKS)).unwrap();
            for (text, rect) in texts.iter().filter(|(t, _)| !t.contains(icon::BOOKS)) {
                assert!(!rect.intersects(*button), "“{text}” is over the button at {width}");
            }
            let press = |pressed| egui::Event::PointerButton {
                pos: button.center(),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(&mut state, width, vec![egui::Event::PointerMoved(button.center())]);
            frame(&mut state, width, vec![press(true)]);
            frame(&mut state, width, vec![press(false)]);
            assert!(state.library.open, "the button at {width}");
            frame(&mut state, width, vec![key()]);
            assert!(!state.library.open, "the key closes it");
        }
        // It takes the place of the projects and the command list, but not of a dialog.
        state.projects.open = true;
        frame(&mut state, 1280.0, vec![key()]);
        assert!(state.library.open && !state.projects.open);
        state.palette_open = true;
        frame(&mut state, 1280.0, vec![key()]);
        assert!(state.library.open && !state.palette_open);
        state.library.open = false;
        state.show_io_modal = true;
        frame(&mut state, 1280.0, vec![key()]);
        assert!(!state.library.open);
    }

    #[test]
    fn launch_starts_in_library_to_pick_asset_or_empty_project() {
        let root = std::env::temp_dir().join(format!("rust_modeler_library_launch_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let mut scene = Scene::empty();
        scene.add_mesh_object("Seat", Mesh::cube(1.0), [0.6; 3]);
        let camera = OrbitCamera::default();
        let mut state = UiState::default();
        state.library.open = true;
        state.library.on_launch = true;

        let render = |scene: &mut Scene, state: &mut UiState, events: Vec<egui::Event>| -> Vec<(String, egui::Rect)> {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0))),
                events,
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| draw_library_view(ctx, scene, &camera, state, false));
            output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect())),
                    _ => None,
                })
                .collect()
        };
        let click = |scene: &mut Scene, state: &mut UiState, label: &str| {
            let _ = render(scene, state, vec![]);
            let texts = render(scene, state, vec![]);
            let pos = texts
                .iter()
                .find(|(t, _)| t.contains(label))
                .unwrap_or_else(|| panic!("no '{label}' in {:?}", texts.iter().map(|(t, _)| t).collect::<Vec<_>>()))
                .1
                .center();
            let btn = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            render(scene, state, vec![egui::Event::PointerMoved(pos)]);
            render(scene, state, vec![btn(true)]);
            render(scene, state, vec![btn(false)]);
        };

        // 1. Empty library on launch cannot be dismissed with X, Escape, scrim, or Ctrl+L;
        //    only choosing an asset or starting a new empty project leaves it.
        let _ = render(&mut scene, &mut state, vec![]);
        let texts = render(&mut scene, &mut state, vec![]);
        assert!(
            texts.iter().any(|(t, _)| t.contains("Start empty project")),
            "texts: {:?}",
            texts.iter().map(|(t, _)| t).collect::<Vec<_>>()
        );
        assert!(!texts.iter().any(|(t, _)| t.contains("Save current model")));
        assert!(!texts.iter().any(|(t, _)| t == icon::X), "no close button on launch");
        // Scrim click and Escape must keep the launch library open.
        let corner = egui::pos2(6.0, 6.0);
        render(&mut scene, &mut state, vec![egui::Event::PointerMoved(corner)]);
        render(&mut scene, &mut state, vec![egui::Event::PointerButton {
            pos: corner,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        }]);
        render(&mut scene, &mut state, vec![egui::Event::PointerButton {
            pos: corner,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }]);
        render(&mut scene, &mut state, vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }]);
        assert!(state.library.open && state.library.on_launch);
        click(&mut scene, &mut state, "Start empty project");
        assert!(!state.library.open && !state.library.on_launch);
        let req = state.actions.pop().unwrap();
        assert_eq!(req.tool, "new_project");
        assert_eq!(req.args["save"], false);
        assert!(req.args["asset"].is_null());

        // 2. With an asset in a collection, clicking the card opens it, and New empty project inherits the collection.
        let info = crate::library::save_asset(
            &root,
            &scene,
            &[0],
            crate::library::SaveOptions {
                section: "Props",
                subsection: "Seats",
                name: "Oak stool",
                description: "",
                tags: vec![],
                overwrite: false,
            },
        )
        .unwrap();
        crate::library::set_in_collection(&info, "Castle/Props", true).unwrap();

        state.library.open = true;
        state.library.on_launch = true;
        state.library.scanned = None;
        state.library.collection = Some("Castle/Props".into());
        let texts = render(&mut scene, &mut state, vec![]);
        let card_add = icon_text(icon::PLUS, "Add");
        assert!(texts.iter().any(|(t, _)| t == "Open"));
        assert!(!texts.iter().any(|(t, _)| t == &card_add));
        click(&mut scene, &mut state, "Oak stool");
        assert!(!state.library.open && !state.library.on_launch);
        let req = state.actions.pop().unwrap();
        assert_eq!(req.tool, "new_project");
        assert_eq!(req.args["asset"], "Props/Seats/Oak stool");
        assert_eq!(req.args["save"], true);

        // 3. New empty project from a selected collection passes that collection along.
        state.library.open = true;
        state.library.on_launch = true;
        state.library.collection = Some("Castle/Props".into());
        click(&mut scene, &mut state, "New empty project");
        let req = state.actions.pop().unwrap();
        assert_eq!(req.tool, "new_project");
        assert_eq!(req.args["collection"], "Castle/Props");
        assert_eq!(req.args["save"], false);

        // 4. The scene of the last session is one click away, also while a revision is compared, which
        //    turns off everything else that leaves the library. A blank scene has nothing to go back to.
        scene.project_name = "Reading corner".into();
        state.library.open = true;
        state.library.on_launch = true;
        scene.preview_revision = Some((1, true));
        click(&mut scene, &mut state, "Continue Reading corner");
        assert!(!state.library.open && !state.library.on_launch && state.actions.is_empty());
        assert_eq!(scene.objects.len(), 1);
        state.library.open = true;
        state.library.on_launch = true;
        let texts = render(&mut Scene::empty(), &mut state, vec![]);
        assert!(!texts.iter().any(|(t, _)| t.contains("Continue")));

        // 5. Reopening the library mid-session shows Save current model and Add again.
        open_library(&mut state);
        let texts = render(&mut scene, &mut state, vec![]);
        assert!(!state.library.on_launch);
        assert!(texts.iter().any(|(t, _)| t.contains("Save current model")));
        assert!(texts.iter().any(|(t, _)| t == &card_add));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_clicked_picture_is_shown_large() {
        let path = std::env::temp_dir().join(format!("rust_modeler_lightbox_{}.png", std::process::id()));
        image::RgbaImage::from_pixel(8, 6, image::Rgba([180, 160, 255, 255])).save(&path).unwrap();
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let scene = Scene::empty();
        let mut state = UiState { lightbox: Some(path.to_string_lossy().into_owned()), ..Default::default() };
        let mut pictures = 0;
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 800.0))),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| draw_dialogs(ctx, &scene, &mut state));
            let texture = load_screenshot(&ctx, &mut state, &path.to_string_lossy()).unwrap().id();
            pictures = output.shapes.iter().filter(|s| s.shape.texture_id() == texture).count();
        }
        let _ = std::fs::remove_file(&path);
        assert_eq!(pictures, 1, "the lightbox must draw the picture, not only darken the window");
        assert!(state.lightbox.is_some());
    }
}

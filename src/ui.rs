use crate::camera::OrbitCamera;
use crate::library_feedback::{LibraryPlace, tag};
use crate::gizmo::GizmoState;
use crate::history::UndoHistory;
use crate::renderer::{Renderer3D, ViewportShading};
use crate::review::RevisionStatus;
use crate::scene::{CommentStatus, Scene, SpatialComment};
use crate::voxel::{SculptSettings, VoxelBrushOp};
use egui::{Color32, FontId, RichText};
use glam::{Vec2, Vec3};
use std::collections::{HashMap, HashSet};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SmartSelectMode {
    /// 1-click selects the entire connected 3D sub-part / component (e.g. a single tree, gear, column, crystal, or airship).
    SubPart,
    /// 1-click flood-fills a contiguous surface patch bounded by sharp edges (`crease_angle_deg`).
    SmartSurface,
    /// 1-click selects all faces of the clicked object layer.
    WholeLayer,
    /// Drag a screen-space rectangle; every visible face inside it is selected.
    Box,
    /// Click single polygons; with Path on, a click fills the run of faces from the last pick.
    Face,
    /// A world-space 3D box with handles; everything inside it is selected from any angle.
    Volume,
}

impl SmartSelectMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::SubPart => "Part",
            Self::SmartSurface => "Surface",
            Self::WholeLayer => "Layer",
            Self::Box => "Box",
            Self::Face => "Face",
            Self::Volume => "3D box",
        }
    }

    /// Modes driven by dragging rather than by a hover-previewed click.
    pub fn is_drag(self) -> bool {
        matches!(self, Self::Box)
    }
}

mod agent;
mod feedback;
#[cfg(test)]
mod preview;
pub use agent::{changes_in as agent_changes_in, window_title};

#[derive(Clone)]
pub struct BusyOperation {
    pub name: String,
    pub started: std::time::Instant,
    pub can_cancel: bool,
}

#[derive(Clone)]
pub struct UiState {
    pub busy_operation: Option<BusyOperation>,
    pub actions: Vec<crate::ipc::IpcRequest>,
    pub last_error: Option<String>,
    pub agent: crate::agent_activity::AgentActivity,
    pub project_dialog: Option<String>,
    pub project_file: String,
    pub outliner_search: String,
    pub(crate) feedback: feedback::Feedback,
    pub review_tab: usize,
    pub scene_tab: usize,
    pub selection_name: String,
    pub view_name: String,
    pub clip_enabled: bool,
    pub clip_axis: usize,
    pub clip_flip: bool,
    pub clip_offset: f32,
    pub measure_active: bool,
    pub measure_points: Vec<Vec3>,
    pub viewport_rect: egui::Rect,
    pub focus_comment: Option<u64>,
    pub show_shortcuts: bool,
    /// Revision screenshot currently shown at full size.
    pub lightbox: Option<String>,
    pub constraint_draft: String,
    pub screenshot_cache: std::collections::HashMap<String, Result<egui::TextureHandle, String>>,
    pub extrude_distance: f32,
    pub inset_factor: f32,
    pub inset_depth: f32,
    pub sculpt: SculptSettings,
    pub voxel_op: VoxelBrushOp,
    pub voxel_brush_radius: f32,
    pub voxel_paint_color: [f32; 3],
    pub voxel_symmetry_x: bool,
    pub io_file_path: String,
    pub status_message: String,
    pub show_io_modal: bool,
    pub select_mode: SmartSelectMode,
    pub multi_select: bool,
    pub crease_angle_deg: f32,
    pub selection_radius: f32,
    pub hover_preview_obj_id: Option<u64>,
    pub hover_preview_seed_face: Option<usize>,
    pub hover_preview_faces: HashSet<usize>,
    pub comment_draft: String,
    pub scene_dirty_for_disk: bool,
    /// Mode to return to when Ctrl+C toggles the box selector off.
    pub prev_select_mode: SmartSelectMode,
    /// Box selection also picks faces hidden behind others.
    pub box_through: bool,
    /// Rectangle being dragged by the box selector, in egui points.
    pub box_rect: Option<egui::Rect>,
    /// The 3D box is being dragged (a handle or a size field) this frame.
    pub volume_dragging: bool,
    /// Box edits waiting for the drag to end before scheduling a save.
    pub volume_drag_changed: bool,
    /// Comment targets for the current selection, keyed by `selection_stamp`. Collecting them
    /// walks every selected face, so it only happens when the selection actually changes.
    pub target_sections: Option<(u64, std::sync::Arc<Vec<crate::scene::CommentTargetSection>>)>,
    /// Face mode: a click fills the shortest run of faces from the previous pick.
    pub face_path: bool,
    /// Outliner groups ("Group/Part" names) the user has folded.
    pub collapsed_groups: HashSet<String>,
    /// World point the camera should centre on next frame.
    pub frame_point: Option<Vec3>,
    /// Show what a revision changed on the next frame: all of it, or one part.
    pub frame_changes: Option<(u64, Option<u64>)>,
    /// Last face picked in Face mode: (object id, face index).
    pub last_face_pick: Option<(u64, usize)>,
    /// Free-flight navigation is active (cursor captured, WASD moves).
    pub fly_active: bool,
    /// Requests the app to enter/leave fly mode (needs the window to capture the cursor).
    pub fly_toggle_requested: bool,
    /// Free-flight speed in scene units per second.
    pub fly_speed: f32,
    /// Command palette (Ctrl+K).
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_index: usize,
    /// New comments go to the agent immediately instead of waiting as drafts.
    pub auto_send: bool,
    /// Reference images attached to the comment being written.
    pub draft_attachments: Vec<String>,
    /// Revision whose "Request changes" note is being written.
    pub request_changes_for: Option<u64>,
    pub request_notes: String,
    /// Before/after wipe position while comparing (None = single side).
    pub compare_split: Option<f32>,
    /// Focus the comment composer on the next frame.
    pub focus_composer: bool,
    /// Path being typed to attach an image (None = field hidden).
    pub attach_path: Option<String>,
    /// Asset library tab.
    pub library: LibraryUi,
    /// The Projects screen.
    pub projects: ProjectsUi,
    /// Short confirmation of the last action, with an Undo button.
    pub toast: Option<Toast>,
}

/// State of the Projects screen. The listing is shared so cloning `UiState` stays cheap.
#[derive(Clone, Default)]
pub struct ProjectsUi {
    pub open: bool,
    pub list: std::sync::Arc<Vec<crate::project::ProjectInfo>>,
    /// When the projects folder was last read; `None` forces a rescan.
    pub scanned: Option<std::time::Instant>,
    pub search: String,
    pub new_name: String,
    /// Where in the library a project goes that is not there yet.
    pub collection: String,
    pub folder: String,
    /// Put the cursor in the new-project name field on the next frame.
    pub focus_new: bool,
    /// Path typed into "Open another file".
    pub other_path: String,
    /// Project whose delete button was pressed once; a second press within a few seconds deletes.
    pub confirm_delete: Option<(String, std::time::Instant)>,
}

#[derive(Clone)]
pub struct Toast {
    pub text: String,
    pub shown: std::time::Instant,
    /// History entry that the Undo button can restore.
    pub undo_id: Option<u64>,
    /// A deleted comment that the Undo button puts back. Comments are not part of the history.
    pub deleted: Option<Box<SpatialComment>>,
}

/// Follow-up for a command the user ran from the GUI: confirm what happened where it can be
/// seen and undone, and bring a newly added asset into view.
pub fn after_action(
    state: &mut UiState,
    request: &crate::ipc::IpcRequest,
    response: &crate::ipc::IpcResponse,
    camera: &mut OrbitCamera,
    undo_id: Option<u64>,
) {
    if !response.ok {
        return;
    }
    let toast = |text: &str| {
        Some(Toast {
            text: text.to_string(),
            shown: std::time::Instant::now(),
            undo_id,
            deleted: None,
        })
    };
    match request.tool.as_str() {
        "library_insert_asset" => {
            let corner = |key: &str| {
                let v = response.data[key].as_array()?;
                Some(Vec3::new(v.first()?.as_f64()? as f32, v.get(1)?.as_f64()? as f32, v.get(2)?.as_f64()? as f32))
            };
            if let (Some(min), Some(max)) = (corner("world_bounds_min"), corner("world_bounds_max")) {
                crate::agent_tools::frame_camera(camera, (min, max), 1.8);
            }
            let name = request.args["asset"].as_str().and_then(|a| a.rsplit('/').next()).unwrap_or("asset");
            state.toast = toast(&format!("Added “{name}” to the scene"));
            state.scene_tab = 0;
        }
        "delete_object" => state.toast = toast(&response.message),
        "delete_comment" => {
            state.toast = toast(&response.message).map(|t| Toast { deleted: state.feedback.deleted.take(), ..t });
        }
        // The verdict is in: go back to the comments, where the next thing to do is on top.
        "accept_revision" | "revert_revision" | "request_changes" => {
            state.toast = toast(if request.tool == "request_changes" { "Sent your notes to the agent" } else { &response.message });
            state.review_tab = 0;
            state.feedback.composing = false;
        }
        "update_comment" => {
            let id = request.args["comment_id"].as_u64().unwrap_or(0);
            let text = if request.args["reply"].is_string() {
                "Sent your reply to the agent".to_string()
            } else if request.args["status"] == "accepted" {
                format!("Comment {} is done", tag(id))
            } else {
                format!("Sent comment {} to the agent again", tag(id))
            };
            state.toast = toast(&text);
        }
        "new_project" => {
            state.scene_tab = 0;
        }
        "undo" => state.toast = None,
        "save_project" => match response.data["library"]["status"].as_str() {
            Some("which asset") => {
                let candidates = response.data["library"]["candidates"].as_array().into_iter().flatten();
                state.library.ask = Some(candidates.filter_map(|c| c.as_str().map(String::from)).collect());
            }
            Some("added" | "updated" | "unchanged") => state.toast = toast(&response.message),
            _ => {}
        },
        _ => {}
    }
}

/// Ask for a project file, starting with the one that is open. A project without a file is
/// offered a free name among the others; there is nothing to recover for it yet.
fn ask_project_file(state: &mut UiState, scene: &Scene, mode: &str) {
    state.project_file = match &scene.project_path {
        Some(path) => path.clone(),
        None if mode == "save" => crate::project::suggested_path(&scene.project_name).to_string_lossy().into_owned(),
        None => String::new(),
    };
    state.projects.choose_place(scene.library_place.as_deref().unwrap_or_default());
    state.project_dialog = Some(mode.into());
}

impl ProjectsUi {
    /// Fills in the collection and folder of `place`, or empties them.
    fn choose_place(&mut self, place: &str) {
        let (collection, folder) = place.split_once('/').unwrap_or((place, ""));
        (self.collection, self.folder) = (collection.into(), folder.into());
    }
}

fn open_projects(state: &mut UiState, focus_new: bool) {
    state.projects.open = true;
    state.projects.scanned = None;
    state.projects.focus_new = focus_new;
    state.projects.choose_place("");
    state.library.open = false;
    state.library.on_launch = false;
}

fn open_library(state: &mut UiState) {
    state.library.open = true;
    state.library.on_launch = false;
    state.library.scanned = None;
    state.projects.open = false;
    state.palette_open = false;
}

/// Starts a blank project from the library, inheriting the selected collection if one is active.
fn start_empty_project(state: &mut UiState) {
    let place = state
        .library
        .collection
        .as_deref()
        .filter(|place| *place != NO_COLLECTION);
    action(
        state,
        "new_project",
        serde_json::json!({
            "collection": place,
            "save": false,
            "save_current": true,
            "thumbnail": true,
        }),
    );
    state.library.leave_launch();
}

/// Opens a library asset in its own project and closes the library.
fn open_library_asset(state: &mut UiState, asset: &crate::library::AssetInfo) {
    action(
        state,
        "new_project",
        serde_json::json!({
            "asset": asset.reference(),
            "save": true,
            "save_current": true,
            "thumbnail": true,
        }),
    );
    state.library.leave_launch();
}

/// Goes back to the scene of the last session, from the library the app opens in.
fn continue_button(ui: &mut egui::Ui, scene: &Scene, state: &mut UiState) {
    if scene.is_blank() {
        return;
    }
    let untitled = crate::library::is_untitled(&scene.project_name);
    let label = if untitled || ui.ctx().screen_rect().width() < 1240.0 {
        "Continue".to_string()
    } else {
        let short: String = scene.project_name.chars().take(24).collect();
        let ellipsis = if short.len() < scene.project_name.len() { "…" } else { "" };
        format!("Continue {short}{ellipsis}")
    };
    let what = if untitled { "your last scene".into() } else { format!("“{}”", scene.project_name) };
    // Always enabled: it is also the way out while a revision waits for review.
    if tool_button(ui, &icon_text(icon::ARROW_RIGHT, &label), true, &format!("Go back to {what}, as you left it"), "") {
        state.library.leave_launch();
    }
}

/// Ctrl+L opens the library from anywhere but a dialog, and closes it again.
fn library_shortcut(ctx: &egui::Context, state: &mut UiState) {
    if !ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::L)) {
        return;
    }
    if state.library.open && !state.palette_open {
        if !state.library.on_launch {
            state.library.open = false;
            state.library.picker = None;
        }
    } else if !state.show_io_modal && state.project_dialog.is_none() && state.lightbox.is_none() {
        open_library(state);
    }
}

/// State of the asset library tab. The listing is shared so cloning `UiState` stays cheap.
#[derive(Clone, Default)]
pub struct LibraryUi {
    pub sections: std::sync::Arc<Vec<crate::library::Section>>,
    pub collections: std::sync::Arc<Vec<crate::library::AssetCollection>>,
    /// When the library folder was last read; `None` forces a rescan.
    pub scanned: Option<std::time::Instant>,
    pub search: String,
    /// Collections and folders folded in the Library tab.
    pub collapsed: HashSet<String>,
    /// The full-window library view is open.
    pub open: bool,
    /// Shown on app launch so the user can pick an asset or start with an empty project.
    pub on_launch: bool,
    /// Collection or folder (`Collection/Folder`) shown in the full view, or `NO_COLLECTION`;
    /// `None` shows everything.
    pub collection: Option<String>,
    /// Collections and folders whose folders are hidden on the left of the full view.
    pub nav_folded: HashSet<String>,
    /// Folder being named: the collection or folder it goes in, and the typed name.
    pub new_subfolder: Option<(String, String)>,
    /// Name being typed for a new collection in the list on the left.
    pub new_collection: Option<String>,
    /// Collection being renamed and its new name.
    pub rename_collection: Option<(String, String)>,
    /// Collection whose delete button was pressed once.
    pub confirm_delete_collection: Option<(String, std::time::Instant)>,
    /// The open list that puts an asset in collections, or assets in a collection.
    pub picker: Option<LibraryPicker>,
    /// The "save to library" form is open.
    pub save_open: bool,
    /// The form saves the selection instead of the whole model.
    pub save_selection: bool,
    pub asset_name: String,
    /// Collection the saved asset goes in, and the folder there; empty for none.
    pub save_collection: String,
    pub save_folder: String,
    /// What was just saved, to tie the parts to their asset.
    pub saved: Vec<SavedAsset>,
    /// Ids of assets that parts of the scene came from and the library does not have.
    pub missing: Vec<String>,
    /// The names of all assets, in lower case.
    pub names: std::sync::Arc<HashSet<String>>,
    /// The project was saved and has the name of these assets: ask under Save which one it is.
    pub ask: Option<Vec<String>>,
    /// The assets in that open question, and the project it is about (`Scene::project_generation`).
    pub asking: Option<(u64, Vec<String>)>,
    /// Asset whose delete button was pressed once; a second press within a few seconds deletes.
    pub confirm_delete: Option<(String, std::time::Instant)>,
    /// The export form: `Some(Some(reference))` exports one asset, `Some(None)` every asset
    /// the view is showing.
    pub export_scope: Option<Option<String>>,
    /// The collection whose folders a single exported asset is written into.
    pub export_collection: Option<String>,
    pub export: ExportUi,
    pub notes: LibraryNotes,
}

/// The feedback column of the full view.
#[derive(Clone, Default)]
pub struct LibraryNotes {
    pub open: bool,
    /// What a comment is being written about, and the text so far.
    pub on: Option<LibraryPlace>,
    /// The last move in the library that `on` has followed.
    pub moves_seen: u64,
    pub text: String,
    /// Put the cursor in the text.
    pub focus: bool,
    /// Finished comments are listed too.
    pub show_done: bool,
}

impl LibraryNotes {
    fn write(&mut self, place: LibraryPlace) {
        self.open = true;
        self.on = Some(place);
        self.focus = true;
    }

    /// Keeps the comment being written with its place when that is renamed or moved.
    fn follow(&mut self, library: &crate::library_feedback::LibraryFeedback) {
        self.moves_seen = library.follow_moves(self.on.as_mut(), self.moves_seen);
    }
}

#[derive(Clone, Debug)]
pub struct SavedAsset {
    /// `AssetInfo::id`.
    pub asset: String,
    /// The ids of the parts.
    pub parts: Vec<u64>,
    pub whole_model: bool,
    /// `Scene::project_generation`: other projects have parts with the same ids.
    pub project: u64,
}

/// Stands for the assets that are in no collection, where a collection's name is expected.
const NO_COLLECTION: &str = "";
/// What that is called on the screen.
const UNSORTED: &str = "No collection";

#[derive(Clone, Debug, PartialEq)]
pub enum PickerFor {
    /// The collections of this asset (`Section/Subsection/Name`), opened from its card.
    Asset(String),
    /// The assets of this collection or folder, opened from its heading.
    Collection(String),
    /// What this asset was before, opened from its card.
    Versions(String),
}

/// An asset on its way to another collection or folder.
struct AssetDrag {
    /// `Section/Subsection/Name`.
    asset: String,
    name: String,
    /// The collection or folder it was picked up in, or `NO_COLLECTION`.
    from: String,
}

/// An open list of switches that puts assets in collections.
#[derive(Clone)]
pub struct LibraryPicker {
    pub of: PickerFor,
    /// The button it hangs from.
    pub anchor: egui::Rect,
    /// Frame it was opened in, whose click must not close it again.
    pub opened: u64,
    /// Name being typed for a new collection, or the search for an asset.
    pub draft: String,
}

impl LibraryUi {
    /// Shows the scene instead of the library the app opened in. One the user opened stays.
    pub fn leave_launch(&mut self) {
        if self.on_launch {
            self.on_launch = false;
            self.open = false;
            self.picker = None;
        }
    }

    /// What the chosen collection and the search leave visible.
    fn shows(&self, asset: &crate::library::AssetInfo, search: &str) -> bool {
        library_matches(asset, search)
            && self.collection.as_ref().is_none_or(|collection| {
                if collection == NO_COLLECTION { asset.collections.is_empty() } else { asset.in_collection(collection) }
            })
    }
}

/// Export choices shared by the library export form and the scene export dialog.
#[derive(Clone, Default)]
pub struct ExportUi {
    /// The remembered choices have been read from the library folder.
    pub loaded: bool,
    pub directory: String,
    pub blender: bool,
    /// Keep every part as its own object instead of merging by material.
    pub separate: bool,
    pub collision: crate::gltf::Collision,
    /// Triangle budget as typed; empty exports every triangle.
    pub budget: String,
    /// Bake colours into a texture instead of exporting vertex colours.
    pub bake: bool,
    /// Side of the baked texture; 0 means the default.
    pub texture_size: u32,
}

impl ExportUi {
    pub fn bake_texture(&self) -> Option<u32> {
        let size = if self.texture_size == 0 { crate::bake::DEFAULT_SIZE } else { self.texture_size };
        self.bake.then_some(size)
    }

    pub fn max_triangles(&self) -> Option<usize> {
        self.budget.trim().replace([',', '_', ' '], "").parse().ok().filter(|&n: &usize| n > 0)
    }
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            busy_operation: None,
            actions: Vec::new(),
            last_error: None,
            agent: Default::default(),
            project_dialog: None,
            project_file: String::new(),
            outliner_search: String::new(),
            feedback: feedback::Feedback::default(),
            review_tab: 0,
            scene_tab: 0,
            selection_name: String::new(),
            view_name: String::new(),
            clip_enabled: false,
            clip_axis: 0,
            clip_flip: false,
            clip_offset: 0.0,
            measure_active: false,
            measure_points: Vec::new(),
            viewport_rect: egui::Rect::NOTHING,
            focus_comment: None,
            show_shortcuts: false,
            lightbox: None,
            constraint_draft: String::new(),
            screenshot_cache: std::collections::HashMap::new(),
            extrude_distance: 0.45,
            inset_factor: 0.28,
            inset_depth: 0.0,
            sculpt: SculptSettings::default(),
            voxel_op: VoxelBrushOp::AddSphere,
            voxel_brush_radius: 0.45,
            voxel_paint_color: [0.88, 0.55, 0.35],
            voxel_symmetry_x: true,
            io_file_path: "model_export.obj".to_string(),
            status_message: "Ready · select a region to leave feedback".into(),
            show_io_modal: false,
            select_mode: SmartSelectMode::SubPart,
            multi_select: true,
            crease_angle_deg: 32.0,
            selection_radius: 0.45,
            hover_preview_obj_id: None,
            hover_preview_seed_face: None,
            hover_preview_faces: HashSet::new(),
            comment_draft: String::new(),
            scene_dirty_for_disk: false,
            prev_select_mode: SmartSelectMode::SubPart,
            box_through: false,
            box_rect: None,
            volume_dragging: false,
            volume_drag_changed: false,
            target_sections: None,
            face_path: false,
            collapsed_groups: HashSet::new(),
            frame_point: None,
            frame_changes: None,
            last_face_pick: None,
            fly_active: false,
            fly_toggle_requested: false,
            fly_speed: 3.0,
            palette_open: false,
            palette_query: String::new(),
            palette_index: 0,
            auto_send: false,
            draft_attachments: Vec::new(),
            request_changes_for: None,
            request_notes: String::new(),
            compare_split: None,
            focus_composer: false,
            attach_path: None,
            library: LibraryUi::default(),
            projects: ProjectsUi::default(),
            toast: None,
        }
    }
}

impl UiState {
    /// The world-space section plane these settings describe.
    fn section_plane(&self) -> Option<[f32; 4]> {
        let sign = if self.clip_flip { -1.0 } else { 1.0 };
        self.clip_enabled.then(|| {
            let mut plane = [0.0, 0.0, 0.0, -self.clip_offset * sign];
            plane[self.clip_axis] = sign;
            plane
        })
    }

    /// Take the settings over from a scene that is already cut (`section_plane` reversed).
    pub fn adopt_section_plane(&mut self, plane: Option<[f32; 4]>) {
        let axis = plane.and_then(|p| (0..3).find(|&axis| p[axis] != 0.0).map(|axis| (axis, p)));
        self.clip_enabled = axis.is_some();
        if let Some((axis, p)) = axis {
            self.clip_axis = axis;
            self.clip_flip = p[axis] < 0.0;
            self.clip_offset = -p[3] / p[axis];
        }
    }

    /// Reads a picture again that was just written. Within a second its file looks the same as before.
    pub fn forget_picture(&mut self, path: &str) {
        self.screenshot_cache.retain(|key, _| !key.starts_with(&format!("{path}#")));
    }

    /// True while a modal surface (dialog or lightbox) owns Escape and pointer input.
    pub fn modal_open(&self) -> bool {
        self.project_dialog.is_some()
            || self.show_io_modal
            || self.lightbox.is_some()
            || self.palette_open
            || self.library.open
            || self.projects.open
    }
}

/// Fingerprint of everything `Scene::collect_current_target_sections` depends on.
fn selection_stamp(scene: &Scene, selection_radius: f32) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    scene.selected_object.hash(&mut h);
    selection_radius.to_bits().hash(&mut h);
    scene
        .pending_anchor
        .map(|(id, world, local, normal)| {
            (
                id,
                [world, local, normal].map(|v| v.to_array().map(f32::to_bits)),
            )
        })
        .hash(&mut h);
    for o in &scene.objects {
        o.id.hash(&mut h);
        o.name.hash(&mut h);
        o.mesh.version.hash(&mut h);
        o.mesh.selected_faces.len().hash(&mut h);
        o.transform.matrix().to_cols_array().map(f32::to_bits).hash(&mut h);
    }
    // Order-independent: the labels live in a hash map.
    let labels = scene.region_labels.iter().fold(0u64, |acc, entry| {
        let mut e = std::collections::hash_map::DefaultHasher::new();
        entry.hash(&mut e);
        acc.wrapping_add(e.finish())
    });
    labels.hash(&mut h);
    h.finish()
}

/// Comment targets for the current selection, recomputed only when the selection changes.
/// While the 3D box is being dragged the previous result is reused, so a drag over a dense
/// scene is not slowed down by regrouping hundreds of thousands of faces every frame.
fn current_target_sections(
    scene: &Scene,
    state: &mut UiState,
) -> std::sync::Arc<Vec<crate::scene::CommentTargetSection>> {
    if let (true, Some((_, sections))) = (state.volume_dragging, &state.target_sections) {
        return sections.clone();
    }
    let stamp = selection_stamp(scene, state.selection_radius);
    match &state.target_sections {
        Some((key, sections)) if *key == stamp => sections.clone(),
        _ => {
            let sections =
                std::sync::Arc::new(scene.collect_current_target_sections(state.selection_radius));
            state.target_sections = Some((stamp, sections.clone()));
            sections
        }
    }
}

pub fn update_pending_anchor_from_selection(scene: &mut Scene) {
    if let Some(obj) = scene.active_object() {
        let obj_id = obj.id;
        let model = obj.transform.matrix();
        if let Some((lc, ln, _min_b, _max_b)) = obj.mesh.selected_faces_bounds_and_normal() {
            let wc = model.transform_point3(lc);
            let wn = model
                .inverse()
                .transpose()
                .transform_vector3(ln)
                .normalize_or_zero();
            scene.pending_anchor = Some((obj_id, wc, lc, wn));
        } else {
            let (min_b, max_b) = obj.mesh.bounds();
            let lc = (min_b + max_b) * 0.5;
            let wc = model.transform_point3(lc);
            scene.pending_anchor = Some((obj_id, wc, lc, Vec3::Y));
        }
    }
}

// ---------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------

pub const ACCENT: Color32 = Color32::from_rgb(183, 166, 255);
const ON_ACCENT: Color32 = Color32::from_rgb(29, 20, 55);
const TEXT: Color32 = Color32::from_rgb(239, 239, 249);
const MUTED: Color32 = Color32::from_rgb(176, 179, 201);
const SUBTLE: Color32 = Color32::from_rgb(139, 145, 169);
const HEADER: Color32 = Color32::from_rgb(15, 16, 24);
const PANEL: Color32 = Color32::from_rgb(22, 23, 34);
const FIELD: Color32 = Color32::from_rgb(16, 17, 27);
const CARD: Color32 = Color32::from_rgb(31, 33, 47);
const CARD_HI: Color32 = Color32::from_rgb(43, 46, 64);
const BORDER: Color32 = Color32::from_rgb(51, 54, 74);
const OVERLAY: Color32 = Color32::from_rgba_premultiplied(20, 21, 33, 242);
const SELECTED_ROW: Color32 = Color32::from_rgb(54, 47, 82);
const HOVER_ROW: Color32 = Color32::from_rgb(37, 39, 56);
const WARN: Color32 = Color32::from_rgb(255, 195, 126);
const INFO: Color32 = Color32::from_rgb(139, 192, 255);
const READY: Color32 = Color32::from_rgb(104, 222, 193);
const DANGER: Color32 = Color32::from_rgb(255, 160, 150);
const DANGER_BG: Color32 = Color32::from_rgb(64, 35, 41);

use egui_phosphor::regular as icon;

fn revision_status(status: RevisionStatus) -> (&'static str, Color32) {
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
fn command_key(keys: &str) -> String {
    if !cfg!(target_os = "macos") {
        return format!("Ctrl+{keys}");
    }
    match keys.strip_prefix("Shift+") {
        Some(key) => format!("⇧⌘{key}"),
        None if keys.len() > 1 => format!("⌘ {keys}"),
        None => format!("⌘{keys}"),
    }
}

fn medium_font(size: f32) -> FontId {
    FontId::new(size, egui::FontFamily::Name("Studio Medium".into()))
}

fn semibold(text: impl Into<String>, size: f32) -> RichText {
    RichText::new(text).font(FontId::new(
        size,
        egui::FontFamily::Name("Studio Semibold".into()),
    ))
}

fn hint(text: &str) -> RichText {
    RichText::new(text).color(SUBTLE)
}

fn small_muted(text: impl Into<String>) -> RichText {
    RichText::new(text).small().color(MUTED)
}

pub fn apply_theme(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    let fallbacks = fonts.families[&egui::FontFamily::Proportional].clone();
    for (name, bytes) in [
        (
            "Studio Regular",
            include_bytes!("../assets/fonts/FiraSans-Regular.ttf").as_slice(),
        ),
        (
            "Studio Medium",
            include_bytes!("../assets/fonts/FiraSans-Medium.ttf").as_slice(),
        ),
        (
            "Studio Semibold",
            include_bytes!("../assets/fonts/FiraSans-SemiBold.ttf").as_slice(),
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

fn eyebrow(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text.to_uppercase())
            .font(medium_font(11.5))
            .extra_letter_spacing(0.6)
            .line_height(Some(18.0))
            .color(SUBTLE),
    );
}

fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD)
        .stroke(egui::Stroke::new(1.0_f32, BORDER))
        .corner_radius(12)
        .inner_margin(14)
}

fn overlay_frame() -> egui::Frame {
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
fn icon_button(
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
fn icon_text(glyph: &str, text: &str) -> String {
    format!("{glyph}  {text}")
}

/// iOS-style switch with a clickable label.
fn toggle(ui: &mut egui::Ui, on: &mut bool, label: &str) -> egui::Response {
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
fn vdivider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(9.0, 22.0), egui::Sense::hover());
    ui.painter().line_segment(
        [rect.center_top(), rect.center_bottom()],
        egui::Stroke::new(1.0_f32, BORDER),
    );
}

/// Horizontal divider for vertical toolbars.
fn hdivider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(34.0, 9.0), egui::Sense::hover());
    ui.painter().line_segment(
        [rect.left_center() + egui::vec2(6.0, 0.0), rect.right_center() - egui::vec2(6.0, 0.0)],
        egui::Stroke::new(1.0_f32, BORDER),
    );
}

fn action(state: &mut UiState, tool: &str, args: serde_json::Value) {
    state.actions.push(crate::ipc::IpcRequest {
        tool: tool.into(),
        args,
    });
}

fn primary_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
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

fn primary(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    primary_button(ui, text, enabled).clicked()
}

/// Secondary button with a tooltip and an explanation when it is disabled.
fn tool_button(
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

fn quiet_button(ui: &mut egui::Ui, text: &str, tip: &str) -> bool {
    ui.add(egui::Button::new(RichText::new(text).color(MUTED)).frame(false))
        .on_hover_text(tip)
        .clicked()
}

fn pill(ui: &mut egui::Ui, text: &str, color: Color32) -> egui::Response {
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
fn panel_tabs(ui: &mut egui::Ui, current: &mut usize, tabs: &[(String, &str)]) {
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
fn choice_strip<T: PartialEq + Copy>(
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
fn segmented<T: PartialEq + Copy>(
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

fn text_field(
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

fn search_field(ui: &mut egui::Ui, value: &mut String, placeholder: &str) {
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
fn clamped_text(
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
fn truncated(ui: &mut egui::Ui, text: RichText, full: &str) {
    ui.add(egui::Label::new(text).truncate())
        .on_hover_text(full);
}

fn compact_count(n: usize) -> String {
    if n >= 10_000 {
        format!("{}k", n / 1000)
    } else if n >= 1000 {
        format!("{:.1}k", n as f32 / 1000.0)
    } else {
        n.to_string()
    }
}

fn ago(elapsed: std::time::Duration) -> String {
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
fn when(at: u64) -> String {
    if at == 0 {
        return String::new();
    }
    let s = crate::scene::now_seconds().saturating_sub(at);
    // Counting seconds would need a redraw every second.
    if s < 60 { "just now".into() } else { ago(std::time::Duration::from_secs(s)) }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Short and full descriptions of the parts a comment targets.
fn comment_targets(c: &SpatialComment) -> (String, String) {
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

fn selection_summary(scene: &Scene) -> Option<String> {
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

struct RowResponse {
    clicked: bool,
    double_clicked: bool,
    toggle_visibility: bool,
    show_comments: bool,
}

/// A small cube in the colour of a part.
fn cube_mark(p: &egui::Painter, center: egui::Pos2, size: f32, color: Color32) {
    let pt = |x: f32, y: f32| center + egui::vec2(x, y) * size;
    let (l, r) = (pt(-0.88, -0.48), pt(0.88, -0.48));
    let bottom = pt(0.0, 1.0);
    let face = |points, fill| p.add(egui::Shape::convex_polygon(points, fill, egui::Stroke::NONE));
    face(vec![l, center, bottom, pt(-0.88, 0.50)], color);
    face(vec![center, r, pt(0.88, 0.50), bottom], color.lerp_to_gamma(Color32::BLACK, 0.38));
    face(vec![l, pt(0.0, -1.0), r, center], color.lerp_to_gamma(Color32::WHITE, 0.35));
}

/// Compact outliner row: visibility eye, truncated name, face count and open-feedback badge.
fn part_row(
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
fn swatch_color(obj: &crate::scene::SceneObject) -> [f32; 3] {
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

// ---------------------------------------------------------------------------
// Camera helpers
// ---------------------------------------------------------------------------

pub fn frame_all(scene: &Scene, camera: &mut OrbitCamera) {
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    for object in scene.objects.iter().filter(|o| o.visible) {
        let model = object.transform.matrix();
        for &p in &object.mesh.positions {
            let p = model.transform_point3(p);
            min = min.min(p);
            max = max.max(p);
        }
    }
    if min.x <= max.x {
        crate::agent_tools::frame_camera(camera, (min, max), 1.15);
    }
}

pub fn frame_selection(scene: &Scene, camera: &mut OrbitCamera) {
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    if !scene.has_any_selection()
        && let Some(volume) = &scene.selection_volume
    {
        crate::agent_tools::frame_camera(camera, (volume.min(), volume.max()), 1.2);
        return;
    }
    for (i, object) in scene.objects.iter().enumerate() {
        if !object.visible {
            continue;
        }
        if scene.has_any_selection()
            && scene.selected_object != Some(i)
            && object.mesh.selected_faces.is_empty()
        {
            continue;
        }
        let model = object.transform.matrix();
        if object.mesh.selected_faces.is_empty() {
            for &p in &object.mesh.positions {
                let p = model.transform_point3(p);
                min = min.min(p);
                max = max.max(p);
            }
        } else {
            for &fi in &object.mesh.selected_faces {
                for &vi in &object.mesh.faces[fi] {
                    let p = model.transform_point3(object.mesh.positions[vi]);
                    min = min.min(p);
                    max = max.max(p);
                }
            }
        }
    }
    if min.x <= max.x {
        crate::agent_tools::frame_camera(camera, (min, max), 1.2);
    }
}

// ---------------------------------------------------------------------------
// Main UI
// ---------------------------------------------------------------------------

impl UiState {
    /// Open a revision that waits for the user: before and after side by side, with everything
    /// it changed in view.
    fn start_review(&mut self, id: u64) {
        self.compare_split = Some(0.5);
        action(self, "preview_revision", serde_json::json!({"revision_id": id, "before": false}));
        self.frame_changes = Some((id, None));
        // It would cover the labels of the two sides.
        self.toast = None;
        self.show_review(id);
    }

    fn show_review(&mut self, id: u64) {
        self.review_tab = 1;
        self.feedback.composing = false;
        self.feedback.scroll_to_revision = Some(id);
    }

    /// Open the box for what should be different about a revision.
    fn ask_for_changes(&mut self, id: u64) {
        self.show_review(id);
        self.request_changes_for = Some(id);
        self.feedback.focus_notes = true;
    }
}

fn leave_comparison(scene: &mut Scene, state: &mut UiState) {
    scene.preview_revision = None;
    state.compare_split = None;
}

/// Space flips between before and after, F shows what changed, Escape goes back to the scene.
/// Returns whether the picture changed.
fn comparison_keys(ctx: &egui::Context, scene: &mut Scene, state: &mut UiState) -> bool {
    let Some((id, before)) = scene.preview_revision else {
        return false;
    };
    let pressed = |key| ctx.input(|i| i.key_pressed(key) && !i.modifiers.any());
    if pressed(egui::Key::F) {
        state.frame_changes = Some((id, None));
    }
    if pressed(egui::Key::Space) {
        // From the split view, the first press shows what it was like before.
        scene.preview_revision = Some((id, state.compare_split.take().is_some() || !before));
        return true;
    }
    if pressed(egui::Key::Escape) {
        leave_comparison(scene, state);
        return true;
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub fn draw_ui(
    ctx: &egui::Context,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    _gizmo: &mut GizmoState,
    renderer: &mut Renderer3D,
    history: &mut UndoHistory,
    state: &mut UiState,
    _hover_world_pt: Option<Vec3>,
) {
    crate::viewport_input::begin_frame(ctx);
    scene.library.sync();
    let comparing = scene.preview_revision.is_some();
    if !comparing {
        state.compare_split = None;
    }
    let modal = state.modal_open();
    let busy = state.busy_operation.is_some();
    let in_progress = busy
        || scene.revisions.iter().any(|r| {
            matches!(
                r.status,
                RevisionStatus::InProgress | RevisionStatus::ReadyForReview
            )
        });
    let mut view_changed = false;

    draw_header(ctx, scene, history, state, comparing, in_progress);
    draw_status_bar(ctx, scene, state);
    draw_scene_panel(ctx, scene, camera, renderer, state, comparing);
    draw_review_panel(ctx, scene, state, comparing, &mut view_changed);
    draw_viewport(
        ctx,
        scene,
        camera,
        renderer,
        state,
        comparing,
        &mut view_changed,
    );

    if let Some(id) = state.focus_comment.take() {
        if let Some(p) = scene.focus_comment(id) {
            if let Some(volume) = &scene.selection_volume {
                crate::agent_tools::frame_camera(camera, (volume.min(), volume.max()), 1.4);
            } else {
                frame_selection(scene, camera);
                camera.target = p;
            }
            state.scene_dirty_for_disk = true;
        }
    }
    if comparing && !modal && !ctx.wants_keyboard_input() {
        view_changed |= comparison_keys(ctx, scene, state);
    }
    if let Some((id, part)) = state.frame_changes.take()
        && let Some(bounds) = scene.changed_bounds(id, part)
    {
        crate::agent_tools::frame_camera(camera, bounds, 1.5);
    }
    if view_changed {
        scene.invalidate_mesh_caches();
        renderer.invalidate_cache();
    }

    // Image files dropped on the window become comment attachments.
    let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .filter_map(|f| f.path.clone())
            .collect()
    });
    for path in dropped {
        let is_image = path
            .extension()
            .map(|e| matches!(e.to_string_lossy().to_lowercase().as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"))
            .unwrap_or(false);
        if is_image {
            state.draft_attachments.push(path.to_string_lossy().into_owned());
            state.compose_comment();
            state.status_message = "Image attached to your next comment".into();
        } else {
            state.last_error = Some(format!("Only images can be attached: {}", path.display()));
        }
    }

    draw_dialogs(ctx, scene, state);
    draw_library_view(ctx, scene, camera, state, comparing);
    link_saved_parts(scene, state);
    draw_projects_view(ctx, scene, state, comparing);
    let can_undo = !comparing && !in_progress;
    draw_toast(ctx, scene, state, if can_undo { history.undo_id() } else { None });
    draw_command_palette(ctx, scene, camera, renderer, history, state, comparing, in_progress);
    // The toolbar, the Inspect tab and the palette all switch the cut, so apply it once here.
    scene.clip_plane = state.section_plane();
    if let Some(wait) = agent::changes_in(scene, state) {
        ctx.request_repaint_after(wait);
    }

    if state.library.open && state.library.on_launch {
        return;
    }
    if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::K)) {
        state.palette_open = !state.palette_open;
        state.palette_query.clear();
        state.palette_index = 0;
    }
    if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::N)) && !comparing {
        open_projects(state, true);
    }
    if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::O)) {
        open_projects(state, false);
    }
    library_shortcut(ctx, state);
    // Delete removes the selected parts (never a part that only has some faces selected).
    if ctx.input(|i| i.key_pressed(egui::Key::Delete))
        && !ctx.wants_keyboard_input()
        && !state.modal_open()
        && !comparing
    {
        let parts = crate::library::selected_parts(scene);
        let whole = parts.iter().all(|&i| {
            let mesh = &scene.objects[i].mesh;
            mesh.selected_faces.is_empty() || mesh.selected_faces.len() == mesh.faces.len()
        });
        if !parts.is_empty() && whole {
            delete_parts(state, scene, &parts);
        } else if !parts.is_empty() {
            state.status_message =
                "Delete removes whole parts. Pick the part in the Parts list, then press Delete.".into();
        }
    }
    if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::S)) && !comparing {
        if scene.project_path.is_some() {
            action(state, "save_project", serde_json::json!({}));
        } else {
            ask_project_file(state, scene, "save");
        }
    }
    if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Z))
        && !ctx.wants_keyboard_input()
        && !comparing
        && !in_progress
    {
        action(
            state,
            if ctx.input(|i| i.modifiers.shift) {
                "redo"
            } else {
                "undo"
            },
            serde_json::json!({}),
        );
    }
}

fn draw_header(
    ctx: &egui::Context,
    scene: &mut Scene,
    history: &UndoHistory,
    state: &mut UiState,
    comparing: bool,
    in_progress: bool,
) {
    use serde_json::json;
    egui::TopBottomPanel::top("studio_header")
        .frame(
            egui::Frame::new()
                .fill(HEADER)
                .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(47, 49, 69)))
                .inner_margin(egui::Margin::symmetric(18, 10)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let header_center = ui.max_rect().center().x;
                let compact = ui.available_width() < 1050.0;
                let narrow = ui.available_width() < 1200.0;
                let (mark, _) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                crate::logo::paint(ui, mark);
                if !compact { ui.label(semibold("Anima Engine", 17.0)); }
                ui.add_space(4.0);
                vdivider(ui);

                // Project menu: title, save state and file actions.
                let (dot, status) = if scene.project_path.is_some() {
                    (READY, "Autosave on")
                } else {
                    (WARN, "Unsaved")
                };
                let limit = if compact { 16 } else { 24 };
                let short: String = scene.project_name.chars().take(limit).collect();
                let ellipsis = if short.len() < scene.project_name.len() { "…" } else { "" };
                let title = format!("{short}{ellipsis}  {}", icon::CARET_DOWN);
                let menu = crate::viewport_input::menu_button(ui, semibold(title, 14.0), |ui| {
                    ui.set_min_width(250.0);
                    let item = |ui: &mut egui::Ui, glyph: &str, text: &str, keys: &str, enabled: bool| {
                        ui.add_enabled(enabled, egui::Button::new(icon_text(glyph, text)).shortcut_text(keys))
                            .clicked()
                    };
                    if item(ui, icon::FOLDERS, "Projects…", &command_key("O"), true) {
                        open_projects(state, false);
                        ui.close_menu();
                    }
                    if item(ui, icon::FILE_PLUS, "New project…", &command_key("N"), !comparing) {
                        open_projects(state, true);
                        ui.close_menu();
                    }
                    if item(ui, icon::FLOPPY_DISK, "Save project as…", "", true) {
                        ask_project_file(state, scene, "save");
                        ui.close_menu();
                    }
                    if item(ui, icon::CLOCK_COUNTER_CLOCKWISE, "Recover autosave…", "", true) {
                        ask_project_file(state, scene, "recover");
                        ui.close_menu();
                    }
                    if item(ui, icon::EXPORT, "Export model…", "", true) {
                        state.show_io_modal = true;
                        ui.close_menu();
                    }
                    ui.separator();
                    eyebrow(ui, "Project title");
                    if text_field(ui, &mut scene.project_name, "Untitled project", f32::INFINITY).changed() {
                        state.scene_dirty_for_disk = true;
                    }
                    eyebrow(ui, "Display units");
                    let current = scene.units.clone();
                    let mut unit: &str = &current;
                    if segmented(
                        ui,
                        &mut unit,
                        &[
                            ("m", "m".into(), "Meters"),
                            ("cm", "cm".into(), "Centimeters"),
                            ("mm", "mm".into(), "Millimeters"),
                            ("in", "in".into(), "Inches"),
                        ],
                    ) {
                        scene.units = unit.to_string();
                        state.scene_dirty_for_disk = true;
                    }
                    ui.label(small_muted("World coordinates are stored in meters."));
                });
                menu.response.on_hover_text(
                    format!("{}\n{}", scene.project_name, scene.project_path.as_deref().unwrap_or("Not saved yet")),
                );
                ui.label(RichText::new("●").size(8.0).color(dot));
                ui.label(small_muted(status));
                ui.add_space(4.0);
                vdivider(ui);
                let tip = format!("Asset library  ·  {}", command_key("L"));
                if if narrow {
                    icon_button(ui, icon::BOOKS, &tip, false, true).clicked()
                } else {
                    tool_button(ui, &icon_text(icon::BOOKS, "Library"), true, &tip, "")
                } {
                    open_library(state);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    library_scan(state, &crate::library::root(), RESCAN * 5);
                    let sections = state.library.sections.clone();
                    let target = scene.library_asset.as_deref().and_then(|id| crate::library::find_by_id(&sections, id));
                    let mut tip = format!("Save project  ·  {}", command_key("S"));
                    if let Some(asset) = target {
                        tip.push_str(&format!("\nUpdates {} in the library", asset.destination()));
                    }
                    let save = ui
                        .add_enabled(
                            !comparing,
                            egui::Button::new(
                                RichText::new(icon_text(icon::FLOPPY_DISK, "Save"))
                                    .font(medium_font(14.0))
                                    .color(ON_ACCENT),
                            )
                            .min_size(egui::vec2(84.0, 32.0))
                            .stroke(egui::Stroke::NONE)
                            .fill(ACCENT),
                        )
                        .on_hover_text(tip);
                    if save.clicked() {
                        if scene.project_path.is_some() {
                            action(state, "save_project", json!({}));
                        } else {
                            ask_project_file(state, scene, "save");
                        }
                    }
                    // Handle a pending choice before queuing a new one. The click on Save to…
                    // would otherwise count as a click outside the popup anchored to Save.
                    library_which_project(ui, scene, state, &save);
                    if let Some(asset) = target
                        && scene.project_path.is_some()
                    {
                        let all = sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets);
                        let matches = all.filter(|a| crate::library::same_name(&a.name, &asset.name));
                        if matches.clone().nth(1).is_some()
                            && tool_button(ui, "Save to…", !comparing, "Choose which library asset Save updates", "Return to the live scene first")
                        {
                            state.library.ask = Some(matches.map(|a| a.reference()).collect());
                            ui.ctx().request_repaint();
                        }
                    }
                    library_update_button(ui, scene, state, comparing);
                    ui.add_space(4.0);
                    let blocked = !comparing && !in_progress;
                    if icon_button(
                        ui,
                        icon::ARROW_CLOCKWISE,
                        &if history.can_redo() { format!("Redo  ·  {}", command_key("Shift+Z")) } else { "Nothing to redo".into() },
                        false,
                        history.can_redo() && blocked,
                    )
                    .clicked()
                    {
                        action(state, "redo", json!({}));
                    }
                    if icon_button(
                        ui,
                        icon::ARROW_COUNTER_CLOCKWISE,
                        &if history.can_undo() { format!("Undo  ·  {}", command_key("Z")) } else { "Nothing to undo".into() },
                        false,
                        history.can_undo() && blocked,
                    )
                    .clicked()
                    {
                        action(state, "undo", json!({}));
                    }
                    ui.add_space(8.0);
                    // Keep command search centred when the agent comes and goes.
                    agent::header_button(ui, scene, state, comparing);
                    let space = ui.available_rect_before_wrap();
                    let w = (2.0 * (header_center - space.left()).min(space.right() - header_center))
                        .clamp(175.0, 360.0).min(space.width().max(0.0));
                    let pad = (space.right() - header_center - w * 0.5).clamp(0.0, (space.width() - w).max(0.0));
                    if pad > 0.0 {
                        ui.add_space((pad - ui.spacing().item_spacing.x).max(0.0));
                    }
                    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 32.0), egui::Sense::click());
                    let hovered = resp.hovered();
                    let p = ui.painter();
                    p.rect(
                        rect,
                        8,
                        FIELD,
                        egui::Stroke::new(1.0_f32, if hovered { Color32::from_rgb(100, 100, 136) } else { BORDER }),
                        egui::StrokeKind::Inside,
                    );
                    if w < 165.0 {
                        if w >= 20.0 {
                            p.text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                icon::MAGNIFYING_GLASS,
                                FontId::proportional(13.5),
                                SUBTLE,
                            );
                        }
                    } else {
                        p.text(
                            rect.left_center() + egui::vec2(12.0, 0.0),
                            egui::Align2::LEFT_CENTER,
                            icon_text(icon::MAGNIFYING_GLASS, "Search commands…"),
                            FontId::proportional(13.5),
                            SUBTLE,
                        );
                    }
                    if rect.width() > 230.0 {
                        let key = egui::Rect::from_center_size(rect.right_center() - egui::vec2(30.0, 0.0), egui::vec2(47.0, 21.0));
                        p.rect_filled(key, 5, CARD_HI);
                        p.text(key.center(), egui::Align2::CENTER_CENTER, command_key("K").replace('+', " "), medium_font(12.0), MUTED);
                    }
                    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        state.palette_open = true;
                        state.palette_query.clear();
                        state.palette_index = 0;
                    }
                });
            });
        });
}

fn draw_status_bar(ctx: &egui::Context, scene: &Scene, state: &UiState) {
    egui::TopBottomPanel::bottom("studio_status")
        .frame(
            egui::Frame::new()
                .fill(HEADER)
                .inner_margin(egui::Margin::symmetric(16, 3)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                let drafts = scene.draft_count();
                let (agent_text, color) = agent::summary(scene, state);
                ui.label(RichText::new(icon::ROBOT).size(13.0).color(color));
                ui.label(small_muted(agent_text)).on_hover_ui(|ui| {
                    ui.set_max_width(420.0);
                    eyebrow(ui, "Recent agent activity");
                    if state.agent.steps().next().is_none() {
                        ui.label(small_muted("What the agent does appears here."));
                    }
                    agent::recent(ui, state, 10);
                    ui.separator();
                    ui.label(small_muted("An agent that listens gets your comments as soon as you send them."));
                });
                if drafts > 0 {
                    ui.separator();
                    ui.label(RichText::new(format!("{} {} not sent", icon::PAPER_PLANE_TILT, plural(drafts, "comment", "comments"))).small().color(WARN));
                }
                // The agent's own are in its line already.
                if let Some(BusyOperation { name, started, .. }) = state.busy_operation.as_ref().filter(|_| !state.agent.is_running()) {
                    ui.separator();
                    ui.spinner();
                    ui.label(
                        RichText::new(format!("{name} · {:.0}s", started.elapsed().as_secs_f32()))
                            .small()
                            .color(TEXT),
                    );
                }
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let faces: usize = scene.objects.iter().map(|o| o.mesh.faces.len()).sum();
                    ui.label(small_muted(format!(
                        "{}   ·   {} faces   ·   {}",
                        plural(scene.objects.len(), "part", "parts"),
                        faces,
                        scene.units
                    )));
                    ui.separator();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        truncated(
                            ui,
                            RichText::new(&state.status_message).small(),
                            &state.status_message,
                        );
                    });
                });
            });
        });
}

fn draw_scene_panel(
    ctx: &egui::Context,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    renderer: &mut Renderer3D,
    state: &mut UiState,
    comparing: bool,
) {
    use crate::scene::{SavedSelection, SavedView};
    egui::SidePanel::left("scene_panel")
        .default_width((ctx.screen_rect().width() * 0.22).clamp(240.0, 296.0))
        .width_range(230.0..=400.0)
        .frame(egui::Frame::new().fill(PANEL).inner_margin(16))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.set_height(30.0);
                ui.label(RichText::new(icon::STACK).size(21.0).color(ACCENT));
                ui.heading("Scene");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    pill(ui, &plural(scene.objects.len(), "part", "parts"), MUTED);
                });
            });
            // Four tabs do not fit the panel with labels, so only the open tab shows its name.
            let tab = state.scene_tab;
            let label = |i: usize, glyph: &str, text: &str| {
                if tab == i { icon_text(glyph, text) } else { glyph.to_string() }
            };
            panel_tabs(ui, &mut state.scene_tab, &[
                (label(0, icon::TREE_STRUCTURE, "Parts"), "Parts · browse, show and hide parts"),
                (label(1, icon::SLIDERS, "Inspect"), "Inspect · section plane, ghosting and measurement"),
                (label(2, icon::BOOKMARK_SIMPLE, "Saved"), "Saved · selections and camera views"),
                (label(3, icon::BOOKS, "Library"), "Library · reusable assets shared by every project"),
            ]);
            ui.add_space(4.0);

            match state.scene_tab {
                0 => scene_parts_tab(ui, scene, camera, state, comparing),
                1 => scene_inspect_tab(ui, scene, renderer, state),
                3 => scene_library_tab(ui, scene, camera, state, comparing),
                _ => {
                    egui::ScrollArea::vertical()
                        .id_salt("saved_scroll")
                        .show(ui, |ui| {
                            eyebrow(ui, "Saved selections");
                            ui.horizontal(|ui| {
                                let w = (ui.available_width() - 70.0).max(80.0);
                                let r =
                                    text_field(ui, &mut state.selection_name, "Selection name", w);
                                let can = scene.has_any_selection() && !comparing;
                                let enter =
                                    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if tool_button(
                                    ui,
                                    "Save",
                                    can,
                                    "Save the current selection",
                                    "Select a region first",
                                ) || (enter && can)
                                {
                                    let targets = scene
                                        .collect_current_target_sections(state.selection_radius);
                                    let name = if state.selection_name.trim().is_empty() {
                                        format!("Selection {}", scene.saved_selections.len() + 1)
                                    } else {
                                        state.selection_name.trim().into()
                                    };
                                    scene
                                        .saved_selections
                                        .push(SavedSelection { name, targets });
                                    state.selection_name.clear();
                                    state.scene_dirty_for_disk = true;
                                }
                            });
                            if scene.saved_selections.is_empty() {
                                ui.label(small_muted(
                                    "Save a selection to come back to the same regions later.",
                                ));
                            }
                            let mut restore = None;
                            let mut remove = None;
                            for (i, s) in scene.saved_selections.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    let w = ui.available_width() - 34.0;
                                    if ui
                                        .add_enabled(
                                            !comparing,
                                            egui::Button::new(&s.name).min_size(egui::vec2(w, 0.0)),
                                        )
                                        .on_hover_text(format!(
                                            "Restore {}",
                                            plural(s.targets.len(), "region", "regions")
                                        ))
                                        .clicked()
                                    {
                                        restore = Some(s.targets.clone());
                                    }
                                    if quiet_button(ui, "×", "Delete saved selection") {
                                        remove = Some(i);
                                    }
                                });
                            }
                            if let Some(targets) = restore {
                                match scene.restore_targets(&targets) {
                                    Ok(()) => {
                                        update_pending_anchor_from_selection(scene);
                                        state.scene_dirty_for_disk = true;
                                    }
                                    Err(e) => state.last_error = Some(e),
                                }
                            }
                            if let Some(i) = remove {
                                scene.saved_selections.remove(i);
                                state.scene_dirty_for_disk = true;
                            }

                            ui.add_space(14.0);
                            eyebrow(ui, "Saved views");
                            ui.horizontal(|ui| {
                                let w = (ui.available_width() - 70.0).max(80.0);
                                let r = text_field(ui, &mut state.view_name, "View name", w);
                                let enter =
                                    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if tool_button(ui, "Save", true, "Save the current camera", "")
                                    || enter
                                {
                                    let name = if state.view_name.trim().is_empty() {
                                        format!("View {}", scene.saved_views.len() + 1)
                                    } else {
                                        state.view_name.trim().into()
                                    };
                                    scene.saved_views.push(SavedView {
                                        name,
                                        camera: camera.clone(),
                                    });
                                    state.view_name.clear();
                                    state.scene_dirty_for_disk = true;
                                }
                            });
                            if scene.saved_views.is_empty() {
                                ui.label(small_muted("Save camera angles you want to revisit."));
                            }
                            let mut remove = None;
                            for (i, v) in scene.saved_views.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    let w = ui.available_width() - 34.0;
                                    if ui
                                        .add(
                                            egui::Button::new(&v.name).min_size(egui::vec2(w, 0.0)),
                                        )
                                        .on_hover_text("Jump to this view")
                                        .clicked()
                                    {
                                        let aspect = camera.aspect;
                                        *camera = v.camera.clone();
                                        camera.aspect = aspect;
                                    }
                                    if quiet_button(ui, "×", "Delete saved view") {
                                        remove = Some(i);
                                    }
                                });
                            }
                            if let Some(i) = remove {
                                scene.saved_views.remove(i);
                                state.scene_dirty_for_disk = true;
                            }
                        });
                }
            }
        });
}

fn scene_parts_tab(
    ui: &mut egui::Ui,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    state: &mut UiState,
    comparing: bool,
) {
    let has_selection = scene.has_any_selection();
    let any_hidden = scene.objects.iter().any(|o| !o.visible);
    search_field(ui, &mut state.outliner_search, "Search parts…");
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if ui.available_width() > 240.0 {
            eyebrow(ui, "Objects");
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let chosen = crate::library::selected_parts(scene);
            let tip = match (comparing, chosen.len()) {
                (true, _) => "Return to the live scene to delete parts".to_string(),
                (_, 0) => "Select a part to delete it".to_string(),
                (_, n) => format!("Delete {}  ·  Del  ({} brings it back)", plural(n, "selected part", "selected parts"), command_key("Z")),
            };
            if icon_button(ui, icon::TRASH, &tip, false, !chosen.is_empty() && !comparing).clicked() {
                delete_parts(state, scene, &chosen);
            }
            if icon_button(ui, icon::EYE, if any_hidden { "Show every part" } else { "Every part is visible" }, false, any_hidden).clicked() {
                for o in &mut scene.objects {
                    o.visible = true;
                }
                state.scene_dirty_for_disk = true;
            }
            if icon_button(ui, icon::CUBE_FOCUS, if has_selection { "Isolate · hide everything except the selection" } else { "Select a part to isolate it" }, false, has_selection).clicked() {
                let selected = scene.selected_object;
                for (i, o) in scene.objects.iter_mut().enumerate() {
                    o.visible = selected == Some(i) || !o.mesh.selected_faces.is_empty();
                }
                state.scene_dirty_for_disk = true;
            }
            if icon_button(ui, icon::FRAME_CORNERS, if has_selection { "Frame selection  ·  F" } else { "Frame everything  ·  F" }, false, true).clicked() {
                frame_selection(scene, camera);
            }
        });
    });
    ui.add_space(2.0);

    let mut open_counts: HashMap<u64, usize> = HashMap::new();
    for c in scene
        .comments
        .iter()
        .filter(|c| !c.resolved && !c.is_general)
    {
        let mut ids: Vec<u64> = c.targets.iter().map(|t| t.object_id).collect();
        ids.push(c.object_id);
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            *open_counts.entry(id).or_default() += 1;
        }
    }
    let selected_idx = scene.selected_object;
    let search = state.outliner_search.to_lowercase();
    let mut clicked = None;
    let mut frame = false;
    let mut matches = 0;
    let mut delete_group: Option<Vec<usize>> = None;
    egui::ScrollArea::vertical()
        .id_salt("scene_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            // Parts named "Group/Part" are listed under a collapsible "Group" heading.
            let mut order: Vec<(Option<String>, Vec<usize>)> = Vec::new();
            for (i, obj) in scene.objects.iter().enumerate() {
                if !obj.name.to_lowercase().contains(&search) {
                    continue;
                }
                matches += 1;
                let group = obj
                    .name
                    .split_once('/')
                    .map(|(g, _)| g.trim().to_string())
                    .filter(|g| !g.is_empty());
                match (&group, order.iter_mut().find(|(g, _)| g.is_some() && *g == group)) {
                    (Some(_), Some((_, list))) => list.push(i),
                    _ => order.push((group, vec![i])),
                }
            }
            for (group, indices) in order {
                let grouped = group.is_some() && indices.len() > 1;
                let mut collapsed = false;
                if let (true, Some(name)) = (grouped, &group) {
                    collapsed = state.collapsed_groups.contains(name) && search.is_empty();
                    let any_visible = indices.iter().any(|&i| scene.objects[i].visible);
                    let faces: usize = indices.iter().map(|&i| scene.objects[i].mesh.faces.len()).sum();
                    let (rect, row) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 28.0),
                        egui::Sense::click(),
                    );
                    let eye_rect = egui::Rect::from_center_size(
                        egui::pos2(rect.left() + 17.0, rect.center().y),
                        egui::vec2(28.0, 24.0),
                    );
                    let eye = ui
                        .interact(eye_rect, row.id.with("group_eye"), egui::Sense::click())
                        .on_hover_text(if any_visible { "Hide this group" } else { "Show this group" });
                    let p = ui.painter();
                    if row.hovered() {
                        p.rect_filled(rect, 6, HOVER_ROW);
                    }
                    p.text(
                        eye_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        if any_visible { icon::EYE } else { icon::EYE_SLASH },
                        FontId::proportional(15.0),
                        if eye.hovered() { TEXT } else { SUBTLE },
                    );
                    p.text(
                        egui::pos2(rect.left() + 40.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        if collapsed { icon::CARET_RIGHT } else { icon::CARET_DOWN },
                        FontId::proportional(12.0),
                        MUTED,
                    );
                    p.text(
                        egui::pos2(rect.left() + 58.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        name,
                        medium_font(13.5),
                        TEXT,
                    );
                    // Deleting the group removes every part in it (an inserted asset, say).
                    let bin_rect = egui::Rect::from_center_size(
                        egui::pos2(rect.right() - 15.0, rect.center().y),
                        egui::vec2(26.0, 24.0),
                    );
                    let show_bin = !comparing && search.is_empty() && ui.rect_contains_pointer(rect);
                    let bin = ui
                        .interact(bin_rect, row.id.with("group_delete"), egui::Sense::click())
                        .on_hover_text(format!(
                            "Delete “{name}” and its {}  ({} brings it back)",
                            plural(indices.len(), "part", "parts"),
                            command_key("Z")
                        ));
                    let p = ui.painter();
                    if show_bin {
                        p.text(
                            bin_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            icon::TRASH,
                            FontId::proportional(15.0),
                            if bin.hovered() { DANGER } else { SUBTLE },
                        );
                    }
                    p.text(
                        egui::pos2(rect.right() - if show_bin { 34.0 } else { 8.0 }, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        format!("{} · {}", indices.len(), compact_count(faces)),
                        FontId::proportional(11.5),
                        SUBTLE,
                    );
                    if show_bin && bin.clicked() {
                        delete_group = Some(indices.clone());
                    } else if eye.clicked() {
                        for &i in &indices {
                            scene.objects[i].visible = !any_visible;
                        }
                        state.scene_dirty_for_disk = true;
                    } else if row.clicked() {
                        if !state.collapsed_groups.remove(name) {
                            state.collapsed_groups.insert(name.clone());
                        }
                    }
                }
                if collapsed {
                    continue;
                }
                for i in indices {
                    let obj = &mut scene.objects[i];
                    let selected = selected_idx == Some(i) || !obj.mesh.selected_faces.is_empty();
                    let open = open_counts.get(&obj.id).copied().unwrap_or(0);
                    let shown = if grouped {
                        obj.name.split_once('/').map(|(_, n)| n.trim()).unwrap_or(&obj.name).to_string()
                    } else {
                        obj.name.clone()
                    };
                    let row = ui
                        .push_id(obj.id, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                if grouped {
                                    ui.add_space(14.0);
                                }
                                part_row(
                                    ui,
                                    &shown,
                                    obj.mesh.faces.len(),
                                    open,
                                    obj.visible,
                                    selected,
                                    swatch_color(obj),
                                )
                            })
                            .inner
                        })
                        .inner;
                    if row.toggle_visibility {
                        obj.visible = !obj.visible;
                        state.scene_dirty_for_disk = true;
                    } else if row.show_comments {
                        state.show_part_feedback(obj.id);
                    } else if row.clicked || row.double_clicked {
                        clicked = Some(i);
                        frame |= row.double_clicked;
                    }
                }
            }
            if matches == 0 {
                ui.add_space(12.0);
                ui.label(small_muted(if scene.objects.is_empty() {
                    "This scene is empty. Ask your agent to build something, or add an asset from the Library tab."
                } else {
                    "No parts match your search."
                }));
            }
        });
    if let Some(indices) = delete_group {
        delete_parts(state, scene, &indices);
    }
    if let Some(i) = clicked {
        if !comparing {
            select_part_from_list(scene, i);
            state.scene_dirty_for_disk = true;
        }
        if frame {
            frame_selection(scene, camera);
        }
    }
}

/// Select a single whole part from the Parts list, clearing any stale face selections or 3D box.
fn select_part_from_list(scene: &mut Scene, i: usize) {
    scene.clear_all_selections();
    scene.selection_volume = None;
    scene.selected_object = Some(i);
    let o = &scene.objects[i];
    let (min, max) = o.mesh.bounds();
    let local = (min + max) * 0.5;
    scene.pending_anchor = Some((
        o.id,
        o.transform.matrix().transform_point3(local),
        local,
        Vec3::Y,
    ));
}

/// Text field with a menu of existing names to pick from.
fn name_with_choices(ui: &mut egui::Ui, value: &mut String, placeholder: &str, choices: &[String]) {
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
fn row_buttons(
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
fn folder_row(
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
fn new_folder_row(ui: &mut egui::Ui, draft: &mut String, placeholder: &str, verb: &str) -> Option<bool> {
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

fn library_thumbnail(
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
const RESCAN: std::time::Duration = std::time::Duration::from_secs(2);

/// Rereads the library folder when it has not been read for a moment: agents and other
/// windows can change it.
fn library_refresh(ctx: &egui::Context, state: &mut UiState, root: &std::path::Path) {
    ctx.request_repaint_after(RESCAN);
    library_scan(state, root, RESCAN);
}

/// Rereads the library folder when what is known about it is older than this.
fn library_scan(state: &mut UiState, root: &std::path::Path, age: std::time::Duration) {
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
fn library_groups<'a>(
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
fn place_name(place: &str) -> &str {
    place.rsplit('/').next().unwrap_or(place)
}

/// The places above a folder, from the collection down.
fn places_above(place: &str) -> impl Iterator<Item = &str> {
    place.match_indices('/').map(|(i, _)| &place[..i])
}

/// `Castle game/Props` as people read it.
fn place_label(place: &str) -> String {
    place.replace('/', " › ")
}

fn has_folders(collections: &[crate::library::AssetCollection], place: &str) -> bool {
    collections.iter().any(|p| places_above(&p.name).any(|above| above == place))
}

fn library_matches(asset: &crate::library::AssetInfo, search: &str) -> bool {
    search.is_empty()
        || asset.name.to_lowercase().contains(search)
        || asset.description.to_lowercase().contains(search)
        || asset.tags.iter().any(|t| t.to_lowercase().contains(search))
}

/// Where a new asset lands: the picked surface point, otherwise the centre of the view.
fn library_insert_point(scene: &Scene, _camera: &OrbitCamera) -> InsertSpot {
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
struct InsertSpot {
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
fn delete_parts(state: &mut UiState, scene: &Scene, parts: &[usize]) {
    let ids: Vec<u64> = parts.iter().filter_map(|&i| scene.objects.get(i)).map(|o| o.id).collect();
    if !ids.is_empty() {
        action(state, "delete_object", serde_json::json!({ "object_ids": ids }));
    }
}

/// The group every listed part shares ("Bookshelf/…"), if there is one.
fn shared_group<'a>(scene: &'a Scene, parts: &[usize]) -> Option<&'a str> {
    let group = |i: usize| {
        scene.objects[i].name.split_once('/').map(|(g, _)| g.trim()).filter(|g| !g.is_empty())
    };
    let first = group(*parts.first()?)?;
    parts.iter().all(|&i| group(i) == Some(first)).then_some(first)
}

/// Opens the save form with a suggested name. The whole model is the default: one asset
/// for the bookshelf, not for a shelf board of it.
fn library_open_save(scene: &Scene, state: &mut UiState) {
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
fn link_saved_parts(scene: &mut Scene, state: &mut UiState) {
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
fn library_place_fields(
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
fn library_save_form(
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
fn library_open_export(state: &mut UiState, root: &std::path::Path, asset: Option<String>) {
    load_export_choices(&mut state.library.export, root);
    state.library.save_open = false;
    state.library.export_scope = Some(asset);
}

fn load_export_choices(export: &mut ExportUi, root: &std::path::Path) {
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
fn export_options(ui: &mut egui::Ui, export: &mut ExportUi, godot: bool, id: &str) {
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
fn godot_folder_note(ui: &mut egui::Ui, directory: &str) {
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
fn library_export_form(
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
fn expand_home(path: &str) -> String {
    crate::project::expand_home(path)
}

fn library_asset_tip(ui: &mut egui::Ui, asset: &crate::library::AssetInfo) {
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
fn library_places(asset: &crate::library::AssetInfo) -> String {
    if asset.collections.is_empty() {
        UNSORTED.into()
    } else {
        format!("In {}", place_label(&asset.collections.join(", ")))
    }
}

/// The delete button of an asset: (glyph, tooltip, colour) and whether it is armed.
fn library_delete_button(state: &UiState, reference: &str) -> ((&'static str, &'static str, Color32), bool) {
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
fn library_asset_actions(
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

fn paint_thumbnail(ui: &egui::Ui, state: &mut UiState, asset: &crate::library::AssetInfo, rect: egui::Rect, glyph_size: f32) {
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
fn nav_heading(ui: &mut egui::Ui, text: &str, glyph: &str, tip: &str) -> bool {
    let (rect, row) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::hover());
    let heading = egui::Rect::from_min_max(egui::pos2(rect.left() + 6.0, rect.top() + 5.0), rect.max);
    eyebrow(&mut ui.new_child(egui::UiBuilder::new().max_rect(heading)), text);
    row_buttons(ui, rect, row.id, &[(glyph, tip, SUBTLE)]).0.is_some()
}

/// The field that names a new collection. Returns true when it was made.
fn library_new_collection(ui: &mut egui::Ui, state: &mut UiState, root: &std::path::Path) -> bool {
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
fn library_drop(ui: &egui::Ui, rect: egui::Rect, place: &str) -> Option<std::sync::Arc<AssetDrag>> {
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
fn library_drop_asset(state: &mut UiState, drag: &AssetDrag, place: &str) -> bool {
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
fn library_switch(state: &mut UiState, asset: &crate::library::AssetInfo, place: &str, member: bool) -> bool {
    match crate::library::set_in_collection(asset, place, member) {
        Ok(()) if member => state.status_message = format!("Put '{}' in {}", asset.name, place_label(place)),
        Ok(()) => state.status_message = format!("Took '{}' out of {}", asset.name, place_label(place)),
        Err(e) => state.last_error = Some(e),
    }
    true
}

/// The collections and their folders in the library view's navigation. Assets can be dropped
/// on them. Returns true when the library changed.
fn library_collection_list(ui: &mut egui::Ui, scene: &Scene, state: &mut UiState, root: &std::path::Path) -> bool {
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
fn library_group_heading(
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
fn library_notes_on(scene: &Scene, here: impl Fn(&LibraryPlace) -> bool) -> usize {
    scene.library.comments.iter().filter(|c| !c.resolved && c.library.as_ref().is_some_and(&here)).count()
}

/// Opens the list for `of` below `anchor`, or closes it when it is the open one.
fn toggle_library_picker(ui: &egui::Ui, state: &mut UiState, of: PickerFor, anchor: egui::Rect) {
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
fn library_picker(ctx: &egui::Context, state: &mut UiState, root: &std::path::Path) -> bool {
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
fn library_update_button(ui: &mut egui::Ui, scene: &mut Scene, state: &mut UiState, comparing: bool) {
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
fn library_which_project(ui: &egui::Ui, scene: &Scene, state: &mut UiState, save: &egui::Response) {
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
fn library_choice(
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
fn scene_library_tab(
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
fn library_asset_row(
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

const LIBRARY_CARD: egui::Vec2 = egui::vec2(216.0, 244.0);

/// One asset in the library view: a large preview with its name, counts and actions. It can be
/// dragged from the collection or folder it is shown in, `place`, to another one.
/// Returns true when the library changed.
#[allow(clippy::too_many_arguments)]
fn library_asset_card(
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

fn draw_toast(ctx: &egui::Context, scene: &mut Scene, state: &mut UiState, undo_id: Option<u64>) {
    const SECONDS: f32 = 8.0;
    let Some(toast) = state.toast.clone() else {
        return;
    };
    // A comment can be deleted in the library view, so there it has to come back too.
    let hidden = state.modal_open() && !(state.library.open && toast.deleted.is_some());
    if toast.shown.elapsed().as_secs_f32() > SECONDS || hidden {
        if !hidden {
            state.toast = None;
        }
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(500));
    let rect = if state.viewport_rect.is_positive() { state.viewport_rect } else { ctx.screen_rect() };
    egui::Area::new("action_toast".into())
        .order(egui::Order::Foreground)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(egui::pos2(rect.center().x, rect.bottom() - 54.0))
        .show(ctx, |ui| {
            overlay_frame().show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::CHECK_CIRCLE).size(16.0).color(ACCENT));
                    ui.label(RichText::new(&toast.text).color(TEXT));
                    if let Some(c) = &toast.deleted {
                        if ui.button(icon_text(icon::ARROW_COUNTER_CLOCKWISE, "Undo")).clicked() {
                            if c.library.is_some() {
                                state.last_error = scene.library.restore((**c).clone()).err();
                            } else {
                                let at = scene.comments.partition_point(|x| x.id < c.id);
                                scene.comments.insert(at, (**c).clone());
                            }
                            state.scene_dirty_for_disk = true;
                            state.show_thread(scene, c.id);
                            state.toast = None;
                        }
                    } else if let Some(id) = toast.undo_id.filter(|id| Some(*id) == undo_id)
                        && ui
                            .button(icon_text(icon::ARROW_COUNTER_CLOCKWISE, "Undo"))
                            .on_hover_text(command_key("Z"))
                            .clicked()
                    {
                        action(state, "undo", serde_json::json!({ "history_id": id }));
                        state.toast = None;
                    }
                    if quiet_button(ui, "×", "Dismiss") {
                        state.toast = None;
                    }
                });
            });
        });
}

/// How long ago a file changed, from its modification time.
fn modified_ago(seconds: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    ago(std::time::Duration::from_secs(now.saturating_sub(seconds)))
}

const PROJECT_CARD: egui::Vec2 = egui::vec2(232.0, 236.0);

/// The Projects screen: start a project by name, or click one to switch to it. Projects made
/// here live in the projects folder and the one being left is saved first, so nothing asks
/// for a file path or a confirmation.
fn draw_projects_view(ctx: &egui::Context, scene: &Scene, state: &mut UiState, comparing: bool) {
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
fn project_card(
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

/// The full-window library: collections and their folders on the left, a grid of asset previews on the right.
fn draw_library_view(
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

fn scene_inspect_tab(
    ui: &mut egui::Ui,
    scene: &mut Scene,
    renderer: &mut Renderer3D,
    state: &mut UiState,
) {
    egui::ScrollArea::vertical()
        .id_salt("inspect_scroll")
        .show(ui, |ui| {
            eyebrow(ui, "Display");
            toggle(ui, &mut renderer.xray_selection, "Show selection through geometry")
                .on_hover_text("Selection outlines stay visible behind other parts");
            toggle(ui, &mut renderer.ghost_unselected, "Ghost unselected parts")
                .on_hover_text("Fade everything except the selection");
            if toggle(ui, &mut scene.lighting.shadows, "Cast shadows")
                .on_hover_text("Cast directional shadows from the key light")
                .changed()
            {
                state.scene_dirty_for_disk = true;
            }
            if toggle(ui, &mut scene.lighting.show_backfaces, "Highlight backfaces")
                .on_hover_text("Tint back-facing triangles coral-red to spot flipped normals")
                .changed()
            {
                state.scene_dirty_for_disk = true;
            }
            ui.add_space(6.0);
            eyebrow(ui, "Lighting");
            ui.horizontal_wrapped(|ui| {
                for (id, label) in [
                    ("studio", "Studio"),
                    ("warm", "Warm"),
                    ("cool", "Cool"),
                    ("dramatic", "Dramatic"),
                ] {
                    if quiet_button(ui, label, &format!("Apply the {label} lighting preset"))
                        && let Ok(mut preset) = crate::scene::LightingSettings::preset(id)
                    {
                        preset.show_backfaces = scene.lighting.show_backfaces;
                        scene.lighting = preset;
                        state.scene_dirty_for_disk = true;
                    }
                }
            });
            ui.add_space(8.0);
            eyebrow(ui, "Section plane");
            toggle(ui, &mut state.clip_enabled, "Cut the model with a plane");
            if state.clip_enabled {
                ui.horizontal(|ui| {
                    segmented(
                        ui,
                        &mut state.clip_axis,
                        &[
                            (0, "X".into(), "Cut along X"),
                            (1, "Y".into(), "Cut along Y"),
                            (2, "Z".into(), "Cut along Z"),
                        ],
                    );
                    toggle(ui, &mut state.clip_flip, "Flip");
                });
                ui.add(
                    egui::DragValue::new(&mut state.clip_offset)
                        .speed(0.05)
                        .prefix("Position  ")
                        .suffix(" m"),
                )
                .on_hover_text("Drag to move the plane");
            }
            ui.add_space(8.0);
            eyebrow(ui, "Measure");
            toggle(ui, &mut state.measure_active, "Pick measurement points");
            ui.label(small_muted(
                "Two points give a distance; a third gives the angle at the middle point.",
            ));
            if let Some(text) =
                measurement_text(&state.measure_points, scene.unit_factor(), &scene.units)
            {
                card().inner_margin(10).show(ui, |ui| {
                    ui.label(RichText::new(&text).strong().color(ACCENT));
                    ui.horizontal(|ui| {
                        if ui
                            .button("Add to comment")
                            .on_hover_text("Insert this measurement into the comment draft")
                            .clicked()
                        {
                            if !state.comment_draft.is_empty() {
                                state.comment_draft.push('\n');
                            }
                            state.comment_draft.push_str(&format!(
                                "Measurement: {text}. World points (m): {:?}. ",
                                state
                                    .measure_points
                                    .iter()
                                    .map(|p| p.to_array())
                                    .collect::<Vec<_>>()
                            ));
                            state.compose_comment();
                        }
                        if ui.button("Clear points").clicked() {
                            state.measure_points.clear();
                        }
                    });
                });
            } else if !state.measure_points.is_empty() && ui.button("Clear points").clicked() {
                state.measure_points.clear();
            }
            ui.add_space(8.0);
            eyebrow(ui, "Agent activity");
            if state.agent.steps().next().is_none() {
                ui.label(small_muted("What the agent does appears here."));
            }
            agent::recent(ui, state, 12);
        });
}

fn draw_review_panel(
    ctx: &egui::Context,
    scene: &mut Scene,
    state: &mut UiState,
    comparing: bool,
    view_changed: &mut bool,
) {
    use serde_json::json;
    egui::SidePanel::right("review_panel")
        .default_width((ctx.screen_rect().width() * 0.30).clamp(328.0, 390.0))
        .width_range(320.0..=500.0)
        .frame(egui::Frame::new().fill(PANEL).inner_margin(16))
        .show(ctx, |ui| {
            state.feedback.hovered = None;
            // "2m ago" has to count on while nothing else happens.
            let count = scene.every_comment().count();
            if count > 0 {
                ctx.request_repaint_after(std::time::Duration::from_secs(60));
            }
            let to_review = scene.revisions.iter().any(|r| r.status == RevisionStatus::ReadyForReview);
            let show_new = !comparing && count > 0
                && (state.review_tab != 0 || !state.feedback.composing);
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon::CHATS_CIRCLE).size(21.0).color(ACCENT));
                ui.heading("Feedback");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if show_new {
                        let resume = !state.comment_draft.is_empty() || !state.constraint_draft.is_empty()
                            || !state.draft_attachments.is_empty();
                        let label = if resume { "Continue writing" } else { "New comment" };
                        if primary(ui, &icon_text(if resume { icon::PENCIL_LINE } else { icon::PLUS }, label), true) {
                            state.compose_comment();
                        }
                    } else if to_review {
                        pill(ui, "Review ready", READY);
                    }
                });
            });
            let revision_label = format!("Revisions   {}{}", scene.revisions.len(), if to_review { "  ●" } else { "" });
            panel_tabs(ui, &mut state.review_tab, &[
                (icon_text(icon::CHAT_TEXT, &format!("Comments   {count}{}", if feedback::latest_reply(scene).is_some() { "  ●" } else { "" })), "Feedback anchored in 3D"),
                (icon_text(icon::GIT_DIFF, &revision_label), "Compare agent changes before accepting"),
            ]);
            ui.add_space(4.0);
            agent::card_now(ui, scene, state);
            // An operation of the user's own, such as an export.
            if let Some(BusyOperation { name, started, can_cancel }) = state.busy_operation.clone().filter(|_| !state.agent.is_running()) {
                card()
                    .stroke(egui::Stroke::new(1.0_f32, INFO.gamma_multiply(0.5)))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new(name).strong());
                            ui.label(small_muted(format!(
                                "{:.1}s",
                                started.elapsed().as_secs_f32()
                            )));
                        });
                        if can_cancel
                            && ui.button("Cancel operation")
                            .on_hover_text(
                                "Discard this operation's result; your live scene stays unchanged",
                            )
                            .clicked()
                        {
                            action(state, "cancel_operation", json!({}));
                        }
                    });
                ui.add_space(4.0);
            }
            if state.review_tab == 0 {
                feedback::comments_tab(ui, scene, state, comparing);
            } else {
                revisions_tab(ui, ctx, scene, state, comparing, view_changed);
            }
        });
}

fn comment_composer(ui: &mut egui::Ui, scene: &mut Scene, state: &mut UiState) {
    ui.horizontal(|ui| {
        ui.label(semibold(icon_text(icon::NOTE_PENCIL, "New comment"), 16.0));
        if scene.every_comment().next().is_some() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if quiet_button(ui, &icon_text(icon::ARROW_LEFT, "Comments"), "Return to comments and keep your text here") {
                    state.feedback.composing = false;
                }
            });
        }
    });
    card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let has_faces = scene.objects.iter().any(|o| !o.mesh.selected_faces.is_empty());
        // A 3D box over empty space is a target of its own.
        let volume_only = scene.selection_volume.is_some() && !has_faces;
        let has_target = has_faces || volume_only || scene.active_object().is_some();
        let mut scene_wide = !has_target || state.feedback.scene_wide;
        if has_target {
            if choice_strip(ui, &mut scene_wide, &[
                (false, icon_text(icon::CROSSHAIR, "Selection"), "Follow the current viewport selection"),
                (true, icon_text(icon::GLOBE, "Whole scene"), "Leave feedback without a pin"),
            ]) {
                state.feedback.scene_wide = scene_wide;
            }
        } else {
            ui.label(semibold(icon_text(icon::GLOBE, "Whole scene"), 14.0).color(ACCENT));
            ui.label(small_muted("Select a part or draw a 3D box to pin this comment."));
        }
        if !scene_wide && volume_only {
            ui.label(small_muted("Your 3D box marks empty space. Describe what belongs there."));
        } else if !scene_wide {
            let sections = current_target_sections(scene, state);
            if let Some(v) = &scene.selection_volume {
                ui.label(small_muted(if v.label.is_empty() { "3D box" } else { &v.label }));
            }
            // One row per part, however many regions it contributes.
            let mut groups: Vec<(u64, String, usize, usize)> = Vec::new();
            for t in sections.iter() {
                match groups.iter_mut().find(|g| g.0 == t.object_id) {
                    Some(g) => {
                        g.2 += 1;
                        g.3 += t.selected_faces.len();
                    }
                    None => groups.push((t.object_id, t.object_name.clone(), 1, t.selected_faces.len())),
                }
            }
            let mut remove = None;
            for (id, name, regions, faces) in groups.iter().take(4) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::MAP_PIN).size(15.0).color(ACCENT));
                    let detail = match (*regions, *faces) {
                        (_, 0) => "whole part".to_string(),
                        (1, f) => plural(f, "face", "faces"),
                        (r, f) => format!("{} · {}", plural(r, "region", "regions"), plural(f, "face", "faces")),
                    };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if quiet_button(ui, "×", "Remove this part from the selection") {
                            remove = Some(*id);
                        }
                        ui.label(small_muted(&detail));
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            truncated(ui, RichText::new(name).small(), name);
                        });
                    });
                });
            }
            if groups.len() > 4 {
                ui.label(small_muted(format!("+ {} more", plural(groups.len() - 4, "part", "parts"))));
            }
            if let Some(id) = remove {
                if let Some(o) = scene.objects.iter_mut().find(|o| o.id == id) {
                    o.mesh.selected_faces.clear();
                    o.mesh.bump_version();
                }
                if scene.active_object().map(|o| o.id) == Some(id) {
                    scene.selected_object =
                        scene.objects.iter().position(|o| !o.mesh.selected_faces.is_empty());
                }
                update_pending_anchor_from_selection(scene);
                state.scene_dirty_for_disk = true;
            }
            // Individual regions: name them for the agent, or drop one.
            let regions: Vec<_> = sections.iter().filter(|t| !t.selected_faces.is_empty()).collect();
            if !regions.is_empty() {
                egui::CollapsingHeader::new(
                    RichText::new(format!("Name or remove {}", if regions.len() == 1 { "this region".to_string() } else { plural(regions.len(), "region", "regions") }))
                        .small()
                        .color(MUTED),
                )
                .id_salt("region_names")
                .show(ui, |ui| {
                    let mut drop_region: Option<(u64, Vec<usize>)> = None;
                    egui::ScrollArea::vertical().id_salt("region_list").max_height(150.0)
                        .show_rows(ui, ui.spacing().interact_size.y, regions.len(), |ui, rows| {
                            for i in rows {
                                let t = regions[i];
                                let key = (t.object_id, t.selected_faces[0]);
                                let mut label = scene.region_labels.get(&key).cloned().unwrap_or_default();
                                ui.horizontal(|ui| {
                                    ui.label(small_muted(format!("{:>2}", i + 1)));
                                    let w = (ui.available_width() - 96.0).max(60.0);
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(&mut label)
                                            .id_salt(("region_name", key))
                                            .hint_text(hint(&format!("{} · {}", t.object_name, plural(t.selected_faces.len(), "face", "faces"))))
                                            .desired_width(w),
                                    );
                                    if resp.changed() {
                                        if label.trim().is_empty() {
                                            scene.region_labels.remove(&key);
                                        } else {
                                            scene.region_labels.insert(key, label.clone());
                                        }
                                    }
                                    if quiet_button(ui, icon::CROSSHAIR, "Show this region") {
                                        state.frame_point = Some(t.world_anchor);
                                    }
                                    if quiet_button(ui, "×", "Remove this region from the selection") {
                                        drop_region = Some((t.object_id, t.selected_faces.clone()));
                                    }
                                });
                            }
                        });
                    if let Some((id, faces)) = drop_region {
                        if let Some(o) = scene.objects.iter_mut().find(|o| o.id == id) {
                            for f in &faces {
                                o.mesh.selected_faces.remove(f);
                            }
                            o.mesh.bump_version();
                        }
                        scene.region_labels.remove(&(id, faces[0]));
                        update_pending_anchor_from_selection(scene);
                        state.scene_dirty_for_disk = true;
                    }
                });
            }
        }
        let draft = ui.add(
            egui::TextEdit::multiline(&mut state.comment_draft)
                .id_salt("new_comment_text")
                .margin(egui::vec2(12.0, 11.0))
                .hint_text(hint(if scene_wide {
                    "What would you like to change about the scene?"
                } else if volume_only {
                    "What should be added inside this box?"
                } else {
                    "What would you like to change here?"
                }))
                .desired_rows(5)
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut state.focus_composer) {
            draft.request_focus();
            draft.scroll_to_me(None);
        }
        let mut constraint_focused = false;
        egui::CollapsingHeader::new(RichText::new("Dimensions & constraints").small().color(MUTED))
            .id_salt("constraints")
            .show(ui, |ui| {
                let r = text_field(
                    ui,
                    &mut state.constraint_draft,
                    "e.g. opening +20 mm; keep pillars equal",
                    f32::INFINITY,
                );
                constraint_focused = r.has_focus();
            });
        let submit_key = (draft.has_focus() || constraint_focused)
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        // Reference images for the agent.
        ui.separator();
        eyebrow(ui, "Reference images");
        let mut remove_attachment = None;
        if !state.draft_attachments.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (i, path) in state.draft_attachments.clone().iter().enumerate() {
                    let resp = match load_screenshot(ui.ctx(), state, path) {
                        Ok(t) => ui.add(
                            egui::Image::new((t.id(), t.size_vec2()))
                                .max_height(54.0)
                                .max_width(86.0)
                                .corner_radius(6)
                                .sense(egui::Sense::click()),
                        ),
                        Err(_) => ui.add(egui::Button::new(RichText::new(icon::IMAGE).size(20.0)).min_size(egui::vec2(54.0, 54.0))),
                    };
                    let file = std::path::Path::new(path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                    if resp.on_hover_text(format!("{file}\nClick to remove")).clicked() {
                        remove_attachment = Some(i);
                    }
                }
            });
        }
        if let Some(i) = remove_attachment {
            state.draft_attachments.remove(i);
        }
        if let Some(path) = state.attach_path.as_mut() {
            let mut add = false;
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 60.0).max(80.0);
                let r = text_field(ui, path, "/path/to/reference.png", w);
                add = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                add |= ui.button("Add").clicked();
            });
            if add {
                let p = path.trim().to_string();
                if !p.is_empty() {
                    match crate::project::absolute_path(&p) {
                        Ok(abs) if std::path::Path::new(&abs).is_file() => {
                            state.draft_attachments.push(abs);
                            state.attach_path = None;
                        }
                        _ => state.last_error = Some(format!("No image at {p}")),
                    }
                }
            }
        }
        ui.horizontal(|ui| {
            let width = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
            if ui.add_sized([width, 33.0], egui::Button::new(icon_text(icon::CAMERA, "Snapshot")))
                .on_hover_text("Attach the current viewport")
                .clicked()
            {
                let dir = attachments_dir(scene);
                let _ = std::fs::create_dir_all(&dir);
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                let path = dir.join(format!("snapshot-{stamp}.png")).to_string_lossy().into_owned();
                action(state, "capture_viewport", serde_json::json!({"path": path, "width": 1280, "height": 800}));
                state.draft_attachments.push(path);
            }
            if ui.add_sized([width, 33.0], egui::Button::new(icon_text(icon::PAPERCLIP, "Image path")))
                .on_hover_text("Enter an image path or drop files on the window")
                .clicked()
            {
                state.attach_path = if state.attach_path.is_some() { None } else { Some(String::new()) };
            }
        });
        ui.label(small_muted("Or drop images anywhere in the window."));
        ui.separator();
        ui.horizontal(|ui| {
            toggle(ui, &mut state.auto_send, "Send immediately")
                .on_hover_text("Send just this comment when you post it. Other drafts stay unsent.");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(small_muted(command_key("Enter")));
            });
        });
        let enabled = !state.comment_draft.trim().is_empty();
        let label = if state.auto_send {
            icon_text(icon::PAPER_PLANE_TILT, "Send comment")
        } else {
            icon_text(icon::FLOPPY_DISK, "Save draft")
        };
        let button = egui::Button::new(semibold(label, 14.0).color(if enabled { ON_ACCENT } else { TEXT }))
            .fill(if enabled { ACCENT } else { SELECTED_ROW })
            .stroke(egui::Stroke::NONE);
        let submit = ui.add_enabled_ui(enabled, |ui| {
            ui.add_sized([ui.available_width(), 37.0], button).clicked()
        }).inner;
        if submit || (submit_key && enabled) {
            feedback::post_comment(scene, state, scene_wide);
        }
    });
    if !state.auto_send {
        ui.label(small_muted(icon_text(icon::LOCK_SIMPLE, "Drafts stay here until you send them.")));
    }
    let presence = state.agent.presence(scene);
    agent::invite(ui, state, &presence);
}

fn revisions_tab(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    scene: &mut Scene,
    state: &mut UiState,
    comparing: bool,
    view_changed: &mut bool,
) {
    use serde_json::json;
    ui.horizontal(|ui| {
        if toggle(ui, &mut scene.highlight_changes, "Highlight changed parts").changed() {
            *view_changed = true;
        }
        if comparing {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Back to live").on_hover_text("Close the comparison and decide later  (Esc)").clicked() {
                    leave_comparison(scene, state);
                    *view_changed = true;
                }
            });
        }
    });
    let mut go_to_comment = None;
    let scroll_to = state.feedback.scroll_to_revision.take();
    egui::ScrollArea::vertical()
        .id_salt("revision_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if scene.revisions.is_empty() {
                card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    eyebrow(ui, "No revisions yet");
                    ui.label(RichText::new("When your agent changes the model it submits a revision here. You can compare before and after, then accept or revert it.").color(MUTED));
                });
            }
            let live_names = std::cell::LazyCell::new(|| part_names(&scene.objects));
            for r in scene.revisions.iter().rev() {
                let rid = r.id;
                let previewing = scene.preview_revision.filter(|(id, _)| *id == rid);
                let (status_text, status_color) = revision_status(r.status);
                let shown = card()
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        if previewing.is_some() {
                            ACCENT
                        } else if r.status == RevisionStatus::ReadyForReview {
                            ACCENT.gamma_multiply(0.45)
                        } else {
                            BORDER
                        },
                    ))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            eyebrow(ui, &format!("Revision {:02}", r.id));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                pill(ui, status_text, status_color);
                                ui.label(RichText::new(when(r.at)).small().color(SUBTLE));
                            });
                        });
                        ui.label(semibold(&r.label, 17.0).line_height(Some(23.0)));
                        let several = r.comment_ids().nth(1).is_some();
                        for id in r.comment_ids() {
                            if let Some(c) = scene.comments.iter().find(|c| c.id == id) {
                                egui::Frame::new().fill(FIELD).corner_radius(6).inner_margin(9).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    if ui.link(semibold(icon_text(icon::CHAT_CIRCLE, &format!("Comment #{id:02}")), 13.0).color(ACCENT))
                                        .on_hover_text("Open the full thread").clicked() {
                                        go_to_comment = Some(id);
                                    }
                                    clamped_text(ui, &c.comment, 14.0, 20.0, MUTED, if several { 1 } else { 3 }, false);
                                    // What was done for this one, when the agent said so.
                                    let done = c.agent_reply.as_deref().filter(|t| *t != r.summary && r.status == RevisionStatus::ReadyForReview);
                                    if let Some(done) = done {
                                        clamped_text(ui, &format!("{}  {done}", icon::ROBOT), 14.0, 20.0, TEXT, 2, false);
                                    }
                                });
                            } else {
                                ui.label(small_muted(format!("Comment #{id:02} was deleted")));
                            }
                        }
                        if !r.summary.is_empty() {
                            clamped_text(ui, &r.summary, 14.5, 21.0, TEXT, usize::MAX, true);
                        }
                        if r.status != RevisionStatus::InProgress {
                            changed_parts(ui, &live_names, state, r, &r.changes(&scene.objects));
                        }
                        ui.add_space(2.0);
                        if r.geometry_pruned {
                            ui.label(small_muted("History only · older geometry is dropped to keep the project small"));
                        } else {
                            ui.horizontal(|ui| {
                                let mut choice = match previewing {
                                    Some(_) if state.compare_split.is_some() => 3,
                                    Some((_, true)) => 1,
                                    Some((_, false)) => 2,
                                    None => 0,
                                };
                                if choice_strip(
                                    ui,
                                    &mut choice,
                                    &[
                                        (0, "Live".into(), "The current scene"),
                                        (1, "Before".into(), "Geometry before this revision"),
                                        (3, "Split".into(), "Split view · drag the divider between before and after"),
                                        (2, "After".into(), "Geometry after this revision"),
                                    ],
                                ) {
                                    state.compare_split = (choice == 3).then_some(0.5);
                                    if previewing.is_none() {
                                        state.frame_changes = Some((rid, None));
                                    }
                                    match choice {
                                        0 => scene.preview_revision = None,
                                        n => action(state, "preview_revision", json!({"revision_id": rid, "before": n == 1})),
                                    }
                                    *view_changed = true;
                                }
                            });
                        }
                        if let Some(notes) = &r.change_request {
                            egui::Frame::new()
                                .fill(WARN.gamma_multiply(0.08))
                                .corner_radius(6)
                                .inner_margin(8)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    eyebrow(ui, "You asked for changes");
                                    ui.label(RichText::new(notes).size(13.5).color(TEXT));
                                });
                        }
                        if r.status == RevisionStatus::ReadyForReview {
                            if state.request_changes_for == Some(rid) {
                                use feedback::Edited;
                                let focus = std::mem::take(&mut state.feedback.focus_notes);
                                match feedback::inline_editor(ui, &mut state.request_notes, focus, "What should be different? The agent gets this as a reply.", "Revert & send notes") {
                                    Edited::Submit => {
                                        action(state, "request_changes", json!({"revision_id": rid, "notes": state.request_notes.trim()}));
                                        *view_changed = true;
                                    }
                                    Edited::Cancel => {
                                        state.request_changes_for = None;
                                        state.request_notes.clear();
                                    }
                                    Edited::Close => state.request_changes_for = None,
                                    Edited::No => {}
                                }
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    if primary(ui, &icon_text(icon::CHECK, "Accept"), true) {
                                        action(state, "accept_revision", json!({"revision_id": rid}));
                                        *view_changed = true;
                                    }
                                    if ui
                                        .button(icon_text(icon::CHAT_TEXT, "Request changes"))
                                        .on_hover_text("Revert this revision and tell the agent what to change")
                                        .clicked()
                                    {
                                        state.ask_for_changes(rid);
                                    }
                                    if ui
                                        .button(icon::ARROW_U_UP_LEFT)
                                        .on_hover_text("Revert without notes")
                                        .clicked()
                                    {
                                        action(state, "revert_revision", json!({"revision_id": rid, "author": "You"}));
                                        *view_changed = true;
                                    }
                                });
                            }
                        } else if r.status == RevisionStatus::InProgress
                            && ui
                                .button("Cancel revision")
                                .on_hover_text("Restore its starting geometry between agent operations")
                                .clicked()
                        {
                            action(state, "cancel_revision", json!({"revision_id": rid}));
                            *view_changed = true;
                        }
                        let shots = r.screenshots.clone();
                        if !shots.is_empty() {
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                let w = if shots.len() == 1 {
                                    ui.available_width()
                                } else {
                                    (ui.available_width() - ui.spacing().item_spacing.x) / 2.0
                                };
                                for path in &shots {
                                    match load_screenshot(ctx, state, path) {
                                        Ok(texture) => {
                                            let resp = ui
                                                .add(
                                                    egui::Image::new((texture.id(), texture.size_vec2()))
                                                        .max_width(w)
                                                        .max_height(200.0)
                                                        .corner_radius(6)
                                                        .sense(egui::Sense::click()),
                                                )
                                                .on_hover_text("Click to enlarge")
                                                .on_hover_cursor(egui::CursorIcon::ZoomIn);
                                            if resp.clicked() {
                                                state.lightbox = Some(path.clone());
                                            }
                                        }
                                        Err(_) => {
                                            ui.label(small_muted("Screenshot unavailable")).on_hover_text(path);
                                        }
                                    }
                                }
                            });
                        }
                    });
                if scroll_to == Some(rid) {
                    shown.response.scroll_to_me(Some(egui::Align::TOP));
                }
                ui.add_space(8.0);
            }
        });
    if let Some(id) = go_to_comment {
        state.show_thread(scene, id);
    }
}

fn part_names(parts: &[crate::scene::SceneObject]) -> HashMap<u64, &str> {
    parts.iter().map(|part| (part.id, part.name.as_str())).collect()
}

/// The parts a revision touched; a click shows one of them.
fn changed_parts(
    ui: &mut egui::Ui,
    live: &HashMap<u64, &str>,
    state: &mut UiState,
    r: &crate::review::Revision,
    changed: &[u64],
) {
    const SHOWN: usize = 8;
    const TOOLTIP: usize = 40;
    if changed.is_empty() {
        ui.label(small_muted("No parts changed"));
        return;
    }
    let before = part_names(&r.before);
    let after = r.after.as_deref().map(part_names);
    let after = after.as_ref().unwrap_or(live);
    let parts: Vec<_> = changed
        .iter()
        .filter_map(|&id| {
            Some(match (before.get(&id), after.get(&id)) {
                (Some(_), Some(&name)) => (id, name, ""),
                (None, Some(&name)) => (id, name, "new"),
                (Some(&name), None) => (id, name, "removed"),
                (None, None) => (id, *live.get(&id)?, ""),
            })
        })
        .take(SHOWN + TOOLTIP)
        .collect();
    ui.label(RichText::new(plural(changed.len(), "changed part", "changed parts")).small().color(ACCENT));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
        ui.spacing_mut().button_padding = egui::vec2(7.0, 2.0);
        ui.spacing_mut().interact_size.y = 24.0;
        for (id, name, note) in parts.iter().take(SHOWN) {
            let short = name.rsplit('/').next().unwrap_or(name);
            let text = if note.is_empty() { short.to_string() } else { format!("{short} · {note}") };
            let shown = ui
                .add_enabled(!r.geometry_pruned, egui::Button::new(RichText::new(text).size(13.0)).stroke(egui::Stroke::NONE).truncate())
                .on_hover_text(format!("{name}\nClick to look at it"));
            if shown.clicked() {
                state.frame_changes = Some((r.id, Some(*id)));
            }
        }
        if parts.len() > SHOWN {
            let rest: Vec<&str> = parts[SHOWN..].iter().map(|p| p.1).collect();
            ui.label(small_muted(format!("+ {} more", changed.len() - SHOWN))).on_hover_text(rest.join("\n"));
        }
    });
}

fn attachments_dir(scene: &Scene) -> std::path::PathBuf {
    match &scene.project_path {
        Some(p) => {
            let p = std::path::Path::new(p);
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into());
            let stem = stem.trim_end_matches(".spatial").to_string();
            p.parent().unwrap_or(std::path::Path::new(".")).join(format!("{stem}.attachments"))
        }
        None => crate::project::data_dir().join("attachments"),
    }
}

fn screenshot_cache_key(path: &str) -> Option<(String, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some((format!("{path}#{modified}#{}", meta.len()), meta.len()))
}

fn load_screenshot(
    ctx: &egui::Context,
    state: &mut UiState,
    path: &str,
) -> Result<egui::TextureHandle, String> {
    let prefix = format!("{path}#");
    // A snapshot may still be rendering; wait until a non-empty file exists before caching.
    let Some((key, len)) = screenshot_cache_key(path) else {
        state.screenshot_cache.retain(|k, _| k != path && !k.starts_with(&prefix));
        return Err("Not rendered yet".into());
    };
    if len == 0 {
        state.screenshot_cache.retain(|k, _| k != path && !k.starts_with(&prefix));
        return Err("Not rendered yet".into());
    }
    if let Some(cached) = state.screenshot_cache.get(&key) {
        return cached.clone();
    }
    // Evict older cached versions of the same path before loading the updated file.
    state.screenshot_cache.retain(|k, _| k != path && !k.starts_with(&prefix));
    let loaded = (|| {
        let img = image::open(path).map_err(|e| e.to_string())?;
        let image = if img.width() > 1600 || img.height() > 1200 {
            img.thumbnail(1600, 1200).into_rgba8()
        } else {
            img.into_rgba8()
        };
        let pixels = egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        );
        Ok(ctx.load_texture(key.clone(), pixels, egui::TextureOptions::LINEAR))
    })();
    state.screenshot_cache.insert(key, loaded.clone());
    loaded
}

fn draw_viewport(
    ctx: &egui::Context,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    renderer: &mut Renderer3D,
    state: &mut UiState,
    comparing: bool,
    view_changed: &mut bool,
) {
    use serde_json::json;
    renderer.compare_split = scene.preview_revision.and(state.compare_split);
    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
        state.viewport_rect = ui.max_rect();
        let rect = ui.max_rect();
        if rect.is_positive() {
            camera.aspect = rect.width() / rect.height().max(1.0);
        }
        if let Some(p) = state.frame_point.take() {
            camera.target = p;
            *view_changed = true;
        }

        let was_dragging_volume = std::mem::take(&mut state.volume_dragging);
        viewport_tool_strip(ctx, rect, scene, camera, state, comparing);
        let context = viewport_context_bar(ctx, rect, scene, state, comparing);
        if !comparing && !state.fly_active {
            viewport_volume(ctx, ui, rect, scene, camera, state);
        }
        if was_dragging_volume && !state.volume_dragging {
            // Drag finished: save once and let the comment panel catch up with the selection.
            state.scene_dirty_for_disk |= std::mem::take(&mut state.volume_drag_changed);
            ctx.request_repaint();
        }
        viewport_view_controls(ctx, rect, scene, camera, renderer, state, context);
        viewport_axis_gizmo(ctx, rect, camera);
        viewport_selection_chip(ctx, rect, scene, state, comparing);

        // Comparison banner (top-centre)
        let mut top = rect.top() + 14.0;
        if let Some((rid, before)) = scene.preview_revision {
            let narrow = rect.width() < 640.0;
            let (label, ready) = scene
                .revisions
                .iter()
                .find(|r| r.id == rid)
                .map(|r| (r.label.clone(), r.status == RevisionStatus::ReadyForReview))
                .unwrap_or_default();
            let resp = egui::Area::new("compare_banner".into())
                .pivot(egui::Align2::CENTER_TOP)
                // In a small window the view controls take two rows, next to the tool strip.
                .fixed_pos(if narrow {
                    egui::pos2(rect.center().x + 26.0, rect.top() + 106.0)
                } else {
                    egui::pos2(rect.center().x, rect.top() + 76.0)
                })
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(OVERLAY)
                        .stroke(egui::Stroke::new(1.5_f32, ACCENT))
                        .corner_radius(10)
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if rect.width() >= if ready { 940.0 } else { 730.0 } {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 0.0;
                                        eyebrow(ui, &format!("Comparing revision {rid:02} · read-only"));
                                        ui.set_max_width(260.0);
                                        truncated(ui, semibold(&label, 14.0), &label);
                                    });
                                    ui.add_space(8.0);
                                }
                                let mut choice = match (state.compare_split.is_some(), before) {
                                    (true, _) => 1,
                                    (false, true) => 0,
                                    (false, false) => 2,
                                };
                                if segmented(
                                    ui,
                                    &mut choice,
                                    &[
                                        (0, "Before".into(), "Geometry before the revision  (Space flips)"),
                                        (1, if narrow { icon::SQUARE_HALF.into() } else { icon_text(icon::SQUARE_HALF, "Split") }, "Split · drag the divider to wipe between before and after"),
                                        (2, "After".into(), "Geometry after the revision  (Space flips)"),
                                    ],
                                ) {
                                    state.compare_split = (choice == 1).then_some(0.5);
                                    if choice != 1 {
                                        action(state, "preview_revision", json!({"revision_id": rid, "before": choice == 0}));
                                    }
                                    *view_changed = true;
                                }
                                if ready && state.request_changes_for != Some(rid) {
                                    if primary(ui, &icon_text(icon::CHECK, "Accept"), true) {
                                        action(state, "accept_revision", json!({"revision_id": rid}));
                                        *view_changed = true;
                                    }
                                    let text = if narrow { icon::CHAT_TEXT.into() } else { icon_text(icon::CHAT_TEXT, "Request changes") };
                                    if ui.button(text).on_hover_text("Revert this revision and tell the agent what to change").clicked() {
                                        state.ask_for_changes(rid);
                                    }
                                }
                                if quiet_button(ui, icon::X, "Back to the live scene  (Esc)") {
                                    leave_comparison(scene, state);
                                    *view_changed = true;
                                }
                            });
                        });
                });
            top = resp.response.rect.bottom() + 8.0;
            if let Some(split) = state.compare_split {
                // Wipe divider: drag to reveal before (left) and after (right).
                // Placed in its own Middle-order Area so presses never leak to the 3D viewport.
                let x = rect.left() + rect.width() * split;
                let handle_top = top.min(rect.bottom());
                let handle_height = (rect.bottom() - handle_top).max(1.0);
                let mut dragged = false;
                let mut hovered = false;
                egui::Area::new("compare_split_handle".into())
                    .order(egui::Order::Middle)
                    .fixed_pos(egui::pos2(x - 14.0, handle_top))
                    .show(ctx, |ui| {
                        let (_, drag) = ui.allocate_exact_size(
                            egui::vec2(28.0, handle_height),
                            egui::Sense::drag(),
                        );
                        dragged = drag.dragged();
                        hovered = drag.hovered();
                        if dragged {
                            if let Some(p) = drag.interact_pointer_pos() {
                                state.compare_split =
                                    Some(((p.x - rect.left()) / rect.width()).clamp(0.02, 0.98));
                            }
                        }
                    });
                let painter = ui.painter().with_clip_rect(rect);
                painter.line_segment(
                    [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                    egui::Stroke::new(2.0_f32, Color32::from_white_alpha(220)),
                );
                let knob = egui::pos2(x, rect.center().y);
                painter.circle(knob, 15.0, OVERLAY, egui::Stroke::new(1.5_f32, Color32::WHITE));
                painter.text(knob, egui::Align2::CENTER_CENTER, icon::ARROWS_OUT_LINE_HORIZONTAL, FontId::proportional(15.0), TEXT);
                for (text, pos, align) in [
                    ("BEFORE", egui::pos2(x - 12.0, rect.bottom() - 60.0), egui::Align2::RIGHT_BOTTOM),
                    ("AFTER", egui::pos2(x + 12.0, rect.bottom() - 60.0), egui::Align2::LEFT_BOTTOM),
                ] {
                    let g = painter.layout_no_wrap(text.into(), medium_font(11.5), TEXT);
                    let r = align.anchor_size(pos, g.size()).expand2(egui::vec2(8.0, 4.0));
                    painter.rect_filled(r, 6, OVERLAY);
                    painter.galley(r.min + egui::vec2(8.0, 4.0), g, TEXT);
                }
                if hovered || dragged {
                    ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
            }
        } else {
            top += 50.0;
        }

        // Error toast
        if let Some(error) = state.last_error.clone() {
            egui::Area::new("error_toast".into())
                .pivot(egui::Align2::CENTER_TOP)
                .fixed_pos(egui::pos2(rect.center().x, top))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(DANGER_BG)
                        .stroke(egui::Stroke::new(1.0_f32, DANGER.gamma_multiply(0.5)))
                        .corner_radius(8)
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_max_width((rect.width() - 80.0).clamp(240.0, 560.0));
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("!").strong().color(DANGER));
                                ui.label(RichText::new(&error).color(Color32::from_rgb(255, 205, 198)));
                                if quiet_button(ui, "×", "Dismiss") {
                                    state.last_error = None;
                                }
                            });
                        });
                });
        }

        // Comment pins
        let viewport = Vec2::new(rect.width(), rect.height());
        if !comparing {
            // Project every pin, then merge the ones that would overlap into one badge.
            let mut clusters: Vec<(egui::Pos2, Vec<&SpatialComment>)> = Vec::new();
            for c in &scene.comments {
                if c.resolved || c.is_general || scene.comment_needs_reattachment(c) {
                    continue;
                }
                let Some(p) = camera.world_to_screen(scene.current_comment_anchor(c), viewport) else {
                    continue;
                };
                let pos = rect.left_top() + egui::vec2(p.x, p.y);
                if !rect.shrink(20.0).contains(pos) {
                    continue;
                }
                match clusters.iter_mut().find(|(q, _)| q.distance(pos) < 34.0) {
                    Some((_, list)) => list.push(c),
                    None => clusters.push((pos, vec![c])),
                }
            }
            let presence = state.agent.presence(scene);
            for (pos, list) in &clusters {
                let active_in = list.iter().position(|c| scene.active_comment_id == Some(c.id));
                let lead = list[active_in.unwrap_or(0)];
                let active = active_in.is_some();
                let hovered = list.iter().any(|c| state.feedback.hovered == Some(c.id));
                let live = agent::on_pin(ctx, &presence, list);
                let color = if active || hovered || live.is_some() { ACCENT } else { agent::badge(state, lead).1 };
                let bold = hovered || live.is_some_and(|(_, bold)| bold);
                egui::Area::new(egui::Id::new(("comment_pin", list[0].id)))
                    .pivot(egui::Align2::CENTER_BOTTOM)
                    .fixed_pos(*pos - egui::vec2(0.0, 7.0))
                    .show(ctx, |ui| {
                        ui.spacing_mut().button_padding = egui::vec2(9.0, 4.0);
                        ui.spacing_mut().interact_size.y = 25.0;
                        // An area is as wide as it was before a second comment joined the badge.
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        let label = if list.len() > 1 {
                            format!("#{:02} +{}", lead.id, list.len() - 1)
                        } else {
                            format!("#{:02}", lead.id)
                        };
                        let label = match live {
                            Some((phase, _)) => format!("{label} · {phase}"),
                            None => label,
                        };
                        let text = RichText::new(label)
                            .font(medium_font(12.5))
                            .color(if active { ON_ACCENT } else { color });
                        let resp = ui
                            .add(
                                egui::Button::new(text)
                                    .fill(if active { ACCENT } else { OVERLAY })
                                    .stroke(egui::Stroke::new(if bold { 2.4_f32 } else { 1.2 }, color))
                                    .corner_radius(8)
                                    .min_size(egui::vec2(0.0, 25.0)),
                            )
                            .on_hover_ui(|ui| {
                                ui.set_max_width(300.0);
                                for c in list.iter().take(6) {
                                    ui.horizontal_wrapped(|ui| {
                                        let (status, color) = agent::badge(state, c);
                                        ui.label(semibold(format!("#{:02} · {status}", c.id), 13.0).color(color));
                                        let (target, detail) = comment_targets(c);
                                        truncated(ui, small_muted(target), &detail);
                                    });
                                    clamped_text(ui, &c.comment, 14.0, 19.0, TEXT, 3, false);
                                }
                                if list.len() > 6 {
                                    ui.label(small_muted(format!("+ {} more", list.len() - 6)));
                                }
                                ui.label(small_muted(if list.len() > 1 {
                                    "Click to step through these comments".to_string()
                                } else {
                                    "Click to open the thread".to_string()
                                }));
                            });
                        let tip = resp.rect.center_bottom();
                        ui.painter().add(egui::Shape::convex_polygon(
                            vec![tip - egui::vec2(5.0, 1.0), tip + egui::vec2(5.0, -1.0), tip + egui::vec2(0.0, 6.0)],
                            color, egui::Stroke::NONE,
                        ));
                        if resp.clicked() {
                            // A cluster steps to the next comment each click.
                            let next = match active_in {
                                Some(i) => list[(i + 1) % list.len()],
                                None => lead,
                            };
                            state.focus_comment = Some(next.id);
                            state.show_thread(scene, next.id);
                        }
                    });
            }
        }

        // Measurement overlay
        let painter = ui.painter().with_clip_rect(rect);
        if let Some(r) = state.box_rect {
            let r = r.intersect(rect);
            painter.rect_filled(r, 2.0, ACCENT.gamma_multiply(0.10));
            painter.rect_stroke(r, 2.0, egui::Stroke::new(1.5_f32, ACCENT), egui::StrokeKind::Inside);
        }
        if state.fly_active {
            let c = rect.center();
            let stroke = egui::Stroke::new(1.5_f32, Color32::from_white_alpha(220));
            let shadow = egui::Stroke::new(3.5_f32, Color32::from_black_alpha(140));
            for s in [shadow, stroke] {
                painter.line_segment([c - egui::vec2(9.0, 0.0), c - egui::vec2(3.0, 0.0)], s);
                painter.line_segment([c + egui::vec2(3.0, 0.0), c + egui::vec2(9.0, 0.0)], s);
                painter.line_segment([c - egui::vec2(0.0, 9.0), c - egui::vec2(0.0, 3.0)], s);
                painter.line_segment([c + egui::vec2(0.0, 3.0), c + egui::vec2(0.0, 9.0)], s);
            }
        }
        let mut screen_points = Vec::new();
        for (i, &p) in state.measure_points.iter().enumerate() {
            if let Some(p) = camera.world_to_screen(p, viewport) {
                let p = rect.left_top() + egui::vec2(p.x, p.y);
                screen_points.push(p);
                painter.circle_filled(p, 5.0, ACCENT);
                painter.text(
                    p + egui::vec2(9.0, -9.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("{}", i + 1),
                    FontId::proportional(12.0),
                    ACCENT,
                );
            }
        }
        for pair in screen_points.windows(2) {
            painter.line_segment([pair[0], pair[1]], egui::Stroke::new(2.0_f32, ACCENT));
        }

        // Contextual hint (bottom-left)
        let mode_hint = if state.fly_active {
            fly_hint(state.fly_speed, scene)
        } else if comparing {
            "Space flips before and after · F frames the changes · Esc goes back".to_string()
        } else if state.measure_active {
            "Measure · click surfaces to place points".to_string()
        } else {
            match state.select_mode {
                SmartSelectMode::SubPart => "Click a connected piece to select it",
                SmartSelectMode::SmartSurface => "Click a surface · the crease angle sets its edges",
                SmartSelectMode::WholeLayer => "Click an object to select all of it",
                SmartSelectMode::Box => "Drag boxes over each place to change · Shift adds · Ctrl removes · each separate patch becomes its own AI target",
                SmartSelectMode::Face => "Click polygons one at a time · Ctrl+click removes · turn on Path to fill between two clicks",
                SmartSelectMode::Volume => "Click a surface to place the 3D box · drag coloured handles to resize, the centre to move · it can sit in empty space",
            }
            .to_string()
        };
        let chip_visible = !comparing
            && !state.fly_active
            && (scene.has_any_selection() || scene.selection_volume.is_some());
        if !chip_visible || state.measure_active || state.select_mode.is_drag() {
        egui::Area::new("viewport_hint".into())
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(egui::pos2(rect.left() + 66.0, rect.bottom() - 12.0))
            .show(ctx, |ui| {
                ui.set_max_width((rect.width() - 220.0).max(200.0));
                egui::Frame::new()
                    .fill(OVERLAY)
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(RichText::new(icon::INFO).size(13.0).color(SUBTLE));
                            ui.add(egui::Label::new(RichText::new(mode_hint).small().color(MUTED)).truncate())
                                .on_hover_text("Middle-drag or Alt+drag orbit · Right-drag pan · Scroll zoom · F frame · ` fly");
                        });
                    });
            });
        }
    });
}

fn mode_icon(mode: SmartSelectMode) -> &'static str {
    match mode {
        SmartSelectMode::SubPart => icon::CUBE,
        SmartSelectMode::SmartSurface => icon::POLYGON,
        SmartSelectMode::WholeLayer => icon::STACK,
        SmartSelectMode::Box => icon::SELECTION,
        SmartSelectMode::Face => icon::TRIANGLE,
        SmartSelectMode::Volume => icon::BOUNDING_BOX,
    }
}

const AXIS_COLORS: [Color32; 3] = [
    Color32::from_rgb(240, 96, 96),
    Color32::from_rgb(104, 214, 120),
    Color32::from_rgb(96, 156, 250),
];

/// The 3D box selector: wireframe, size label, six face handles (resize) and a centre handle
/// (move). Handles live in their own egui areas so the viewport does not treat a press on
/// them as a click on the model.
fn viewport_volume(
    ctx: &egui::Context,
    ui: &egui::Ui,
    rect: egui::Rect,
    scene: &mut Scene,
    camera: &OrbitCamera,
    state: &mut UiState,
) {
    use crate::scene::SelectionVolume;
    let Some(mut volume) = scene.selection_volume.clone() else {
        return;
    };
    let placed = volume.clone();
    let viewport = Vec2::new(rect.width(), rect.height());
    let to_screen = |p: Vec3| {
        camera
            .world_to_screen(p, viewport)
            .map(|s| rect.left_top() + egui::vec2(s.x, s.y))
    };
    let painter = ui.painter().with_clip_rect(rect);
    let pts: Vec<Option<egui::Pos2>> = volume.corners().iter().map(|&c| to_screen(c)).collect();
    for (a, b) in SelectionVolume::EDGES {
        if let (Some(a), Some(b)) = (pts[a], pts[b]) {
            painter.line_segment([a, b], egui::Stroke::new(3.5_f32, Color32::from_black_alpha(90)));
            painter.line_segment([a, b], egui::Stroke::new(1.5_f32, ACCENT));
        }
    }
    let size = volume.half_extents * 2.0 * scene.unit_factor();
    if let Some(top) = to_screen(volume.face_handle(1, true)) {
        let text = format!(
            "{}{:.2} × {:.2} × {:.2} {}",
            if volume.label.is_empty() { String::new() } else { format!("{} · ", volume.label) },
            size.x,
            size.y,
            size.z,
            scene.units
        );
        let g = painter.layout_no_wrap(text, medium_font(11.5), TEXT);
        let r = egui::Align2::CENTER_BOTTOM
            .anchor_size(top - egui::vec2(0.0, 16.0), g.size())
            .expand2(egui::vec2(7.0, 3.0));
        painter.rect_filled(r, 6, OVERLAY);
        painter.galley(r.min + egui::vec2(7.0, 3.0), g, TEXT);
    }
    if state.select_mode != SmartSelectMode::Volume || state.measure_active {
        return;
    }

    let pointer_ray = |p: egui::Pos2| {
        camera.screen_ray(Vec2::new(p.x - rect.left(), p.y - rect.top()), viewport)
    };
    let handle = |id: egui::Id, pos: egui::Pos2, color: Color32, radius: f32, tip: &str| {
        egui::Area::new(id)
            .pivot(egui::Align2::CENTER_CENTER)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                let (r, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::drag());
                let hot = resp.hovered() || resp.dragged();
                ui.painter().circle(
                    r.center(),
                    if hot { radius + 1.5 } else { radius },
                    color,
                    egui::Stroke::new(1.5_f32, Color32::WHITE),
                );
                if hot {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                }
                resp.on_hover_text(tip)
            })
            .inner
    };
    for axis in 0..3 {
        for positive in [false, true] {
            let Some(pos) = to_screen(volume.face_handle(axis, positive)) else {
                continue;
            };
            if !rect.contains(pos) {
                continue;
            }
            let resp = handle(
                egui::Id::new(("volume_face", axis, positive)),
                pos,
                AXIS_COLORS[axis],
                5.5,
                &format!("Drag to resize along {}", ["X", "Y", "Z"][axis]),
            );
            state.volume_dragging |= resp.dragged();
            if let (true, Some(p)) = (resp.dragged(), resp.interact_pointer_pos()) {
                let mut dir = Vec3::ZERO;
                dir[axis] = 1.0;
                if let Some(t) = pointer_ray(p).try_closest_t_on_axis(volume.center, dir) {
                    volume.move_face(axis, positive, volume.center[axis] + t);
                }
            }
        }
    }
    if let Some(pos) = to_screen(volume.center).filter(|p| rect.contains(*p)) {
        let resp = handle(
            egui::Id::new("volume_centre"),
            pos,
            ACCENT,
            6.5,
            "Drag to move the box",
        );
        state.volume_dragging |= resp.dragged();
        if let (true, Some(p)) = (resp.dragged(), resp.interact_pointer_pos()) {
            let ray = pointer_ray(p);
            if let Some(t) = ray.intersect_plane(volume.center, camera.forward()) {
                let hit = ray.at(t);
                if hit.is_finite() {
                    volume.center = hit;
                }
            }
        }
    }
    // A held handle reports a drag every frame; only redo the selection when the box moved.
    // The project is saved once, when the drag ends (see `viewport`).
    if volume != placed {
        scene.selection_volume = Some(volume);
        scene.apply_volume_selection();
        update_pending_anchor_from_selection(scene);
        state.volume_drag_changed = true;
    }
}

/// Vertical tool strip on the viewport's left edge.
fn viewport_tool_strip(
    ctx: &egui::Context,
    rect: egui::Rect,
    scene: &Scene,
    camera: &mut OrbitCamera,
    state: &mut UiState,
    comparing: bool,
) {
    egui::Area::new("viewport_tools".into())
        .fixed_pos(rect.left_top() + egui::vec2(12.0, 12.0))
        .show(ctx, |ui| {
            overlay_frame()
                .inner_margin(egui::Margin::same(4))
                .corner_radius(11)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.vertical(|ui| {
                        for (key, mode, what) in [
                            ("1", SmartSelectMode::SubPart, "Click selects one connected piece"),
                            ("2", SmartSelectMode::SmartSurface, "Click selects a surface bounded by sharp edges"),
                            ("3", SmartSelectMode::WholeLayer, "Click selects the entire object"),
                            ("4", SmartSelectMode::Box, "Drag rectangles over the places to change; Shift adds, Ctrl removes  ·  Ctrl+C"),
                            ("5", SmartSelectMode::Face, "Click single polygons; Path fills the faces between two clicks"),
                            ("6", SmartSelectMode::Volume, "Place a 3D box and resize it; selects everything inside from any angle, and can mark empty space"),
                        ] {
                            let selected = state.select_mode == mode && !state.measure_active;
                            let resp = icon_button(ui, mode_icon(mode), "", selected, !comparing);
                            // Shortcut digit in the corner, so the keys teach themselves.
                            ui.painter().text(
                                resp.rect.right_bottom() - egui::vec2(4.0, 2.0),
                                egui::Align2::RIGHT_BOTTOM,
                                key,
                                FontId::proportional(9.0),
                                if selected { ACCENT } else { SUBTLE },
                            );
                            let resp = resp.on_hover_ui_at_pointer(|ui| {
                                ui.set_max_width(280.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(mode_icon(mode)).size(16.0).color(ACCENT));
                                    ui.label(semibold(format!("{} select", mode.label()), 14.0));
                                    pill(ui, key, MUTED);
                                });
                                ui.label(small_muted(what));
                            });
                            if resp.clicked() {
                                if mode == SmartSelectMode::Box && state.select_mode != SmartSelectMode::Box {
                                    state.prev_select_mode = state.select_mode;
                                }
                                state.select_mode = mode;
                                state.hover_preview_seed_face = None;
                                state.measure_active = false;
                            }
                        }
                        hdivider(ui);
                        if icon_button(ui, icon::RULER, "Measure distances and angles", state.measure_active, !comparing).clicked() {
                            state.measure_active = !state.measure_active;
                        }
                        if icon_button(
                            ui,
                            icon::AIRPLANE_TILT,
                            "Fly  ·  ` (backtick)\nWASD move · Q/E down/up · mouse look · Esc exits",
                            state.fly_active,
                            true,
                        )
                        .clicked()
                        {
                            state.fly_toggle_requested = true;
                        }
                        hdivider(ui);
                        let has_sel = scene.has_any_selection();
                        if icon_button(
                            ui,
                            icon::FRAME_CORNERS,
                            if has_sel { "Frame selection  ·  F" } else { "Frame everything  ·  F" },
                            false,
                            true,
                        )
                        .clicked()
                        {
                            frame_selection(scene, camera);
                        }
                        if icon_button(ui, icon::KEYBOARD, "Keyboard shortcuts  ·  F1", state.show_shortcuts, true).clicked() {
                            state.show_shortcuts = !state.show_shortcuts;
                        }
                    });
                });
        });
}

/// Options for the active selection tool, top-left of the viewport.
fn viewport_context_bar(
    ctx: &egui::Context,
    rect: egui::Rect,
    scene: &mut Scene,
    state: &mut UiState,
    comparing: bool,
) -> Option<egui::Rect> {
    if comparing || state.fly_active {
        return None;
    }
    let area = egui::Area::new("viewport_context".into())
        .fixed_pos(rect.left_top() + egui::vec2(66.0, 12.0))
        .show(ctx, |ui| {
            overlay_frame()
                .inner_margin(egui::Margin::symmetric(10, 5))
                .corner_radius(11)
                .show(ui, |ui| {
                    ui.set_max_width((rect.width() - 100.0).max(180.0));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (glyph, label) = if state.measure_active {
                            (icon::RULER, "Measure")
                        } else {
                            (mode_icon(state.select_mode), state.select_mode.label())
                        };
                        ui.label(RichText::new(glyph).size(15.0).color(ACCENT));
                        ui.label(semibold(label, 13.5));
                        if !state.measure_active {
                            match state.select_mode {
                                SmartSelectMode::SmartSurface => {
                                    vdivider(ui);
                                    ui.label(small_muted("Crease"));
                                    ui.spacing_mut().slider_width = 90.0;
                                    if ui
                                        .add(egui::Slider::new(&mut state.crease_angle_deg, 5.0..=85.0).suffix("°"))
                                        .on_hover_text("Edges sharper than this angle stop the surface fill")
                                        .changed()
                                    {
                                        state.hover_preview_seed_face = None;
                                    }
                                }
                                SmartSelectMode::Box => {
                                    vdivider(ui);
                                    toggle(ui, &mut state.box_through, "Through")
                                        .on_hover_text("Also pick faces hidden behind other geometry inside the box");
                                }
                                SmartSelectMode::Face => {
                                    vdivider(ui);
                                    toggle(ui, &mut state.face_path, "Path")
                                        .on_hover_text("Each click also selects the shortest run of faces from the previous click");
                                }
                                SmartSelectMode::Volume => {
                                    vdivider(ui);
                                    let factor = scene.unit_factor();
                                    let units = scene.units.clone();
                                    let mut changed = false;
                                    let mut remove = false;
                                    let mut dragging = false;
                                    if let Some(volume) = scene.selection_volume.as_mut() {
                                        ui.label(small_muted("Size"));
                                        for axis in 0..3 {
                                            let mut v = volume.half_extents[axis] * 2.0 * factor;
                                            let resp = ui.add(
                                                egui::DragValue::new(&mut v)
                                                    .speed(0.01 * factor)
                                                    .range(0.01 * factor..=10_000.0 * factor)
                                                    .max_decimals(2)
                                                    .prefix(["X ", "Y ", "Z "][axis]),
                                            );
                                            dragging |= resp.dragged();
                                            if resp.on_hover_text(format!("Box size in {units}")).changed() {
                                                volume.half_extents[axis] = (v / factor * 0.5)
                                                    .max(crate::scene::SelectionVolume::MIN_HALF);
                                                changed = true;
                                            }
                                        }
                                        ui.add(
                                            egui::TextEdit::singleline(&mut volume.label)
                                                .hint_text(hint("Name this region"))
                                                .desired_width(120.0),
                                        )
                                        .on_hover_text("The agent sees this name with your comment");
                                        if quiet_button(ui, icon::TRASH, "Remove the 3D box") {
                                            remove = true;
                                        }
                                    } else {
                                        ui.label(small_muted("Click a surface to place the box"));
                                    }
                                    if remove {
                                        scene.selection_volume = None;
                                        scene.clear_all_selections();
                                        scene.selected_object = None;
                                        state.scene_dirty_for_disk = true;
                                    } else if changed {
                                        scene.apply_volume_selection();
                                        update_pending_anchor_from_selection(scene);
                                        // A dragged size field saves once, when the drag ends.
                                        state.volume_drag_changed |= dragging;
                                        state.scene_dirty_for_disk |= !dragging;
                                    }
                                    state.volume_dragging |= dragging;
                                }
                                _ => {}
                            }
                            if state.select_mode != SmartSelectMode::Volume {
                                vdivider(ui);
                                toggle(ui, &mut state.multi_select, "Add")
                                    .on_hover_text("Multi-select: each click adds to the selection; click a selected region to remove it.\nOff: Shift+click adds, Ctrl+click removes.");
                            }
                        }
                    });
                });
        });
    Some(area.response.rect)
}

/// Floating selection summary with grow / shrink / clear, bottom-centre of the viewport.
fn viewport_selection_chip(
    ctx: &egui::Context,
    rect: egui::Rect,
    scene: &mut Scene,
    state: &mut UiState,
    comparing: bool,
) {
    if comparing || state.fly_active || !(scene.has_any_selection() || scene.selection_volume.is_some()) {
        return;
    }
    let Some(summary) = selection_summary(scene) else {
        return;
    };
    egui::Area::new("viewport_selection".into())
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(egui::pos2(rect.center().x, rect.bottom() - if rect.width() < 500.0 { 106.0 } else { 14.0 }))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(OVERLAY)
                .stroke(egui::Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.45)))
                .corner_radius(20)
                .inner_margin(egui::Margin { left: 14, right: 6, top: 4, bottom: 4 })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(RichText::new(icon::SELECTION_ALL).size(14.0).color(ACCENT));
                        ui.add_space(2.0);
                        let wide = rect.width() > 660.0;
                        let available = (rect.width() - if wide { 558.0 } else if rect.width() < 500.0 { 300.0 } else { 465.0 }).clamp(30.0, 340.0);
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            summary.clone(), FontId::proportional(13.0), TEXT);
                        job.wrap = egui::text::TextWrapping::truncate_at_width(available);
                        let galley = ui.fonts(|fonts| fonts.layout_job(job));
                        ui.label(galley).on_hover_text(&summary);
                        ui.add_space(6.0);
                        let has_faces = scene.objects.iter().any(|o| !o.mesh.selected_faces.is_empty());
                        let small = |ui: &mut egui::Ui, glyph: &str, tip: &str, enabled: bool| {
                            ui.add_enabled(
                                enabled,
                                egui::Button::new(RichText::new(glyph).size(16.0))
                                    .frame(false)
                                    .min_size(egui::vec2(28.0, 28.0)),
                            )
                            .on_hover_text(tip)
                            .on_disabled_hover_text("Select faces (Part, Surface, Face or Box) to grow or shrink")
                            .clicked()
                        };
                        if small(ui, icon::PLUS_CIRCLE, "Grow selection by one ring  ·  ]", has_faces) {
                            for o in &mut scene.objects {
                                if !o.mesh.selected_faces.is_empty() {
                                    o.mesh.grow_selection();
                                }
                            }
                            update_pending_anchor_from_selection(scene);
                            state.scene_dirty_for_disk = true;
                        }
                        if small(ui, icon::MINUS_CIRCLE, "Shrink selection by one ring  ·  [", has_faces) {
                            for o in &mut scene.objects {
                                if !o.mesh.selected_faces.is_empty() {
                                    o.mesh.shrink_selection();
                                }
                            }
                            update_pending_anchor_from_selection(scene);
                            state.scene_dirty_for_disk = true;
                        }
                        if small(ui, icon::SELECTION_INVERSE, "Invert selection on the selected parts  ·  I", has_faces) {
                            for o in &mut scene.objects {
                                if !o.mesh.selected_faces.is_empty() {
                                    o.mesh.invert_selection();
                                }
                            }
                            scene.selection_volume = None;
                            scene.region_labels.clear();
                            update_pending_anchor_from_selection(scene);
                            state.scene_dirty_for_disk = true;
                        }
                        let mut similar = None;
                        ui.add_enabled_ui(has_faces, |ui| {
                            crate::viewport_input::menu_button(ui, RichText::new(icon::MAGIC_WAND).size(16.0), |ui| {
                                ui.label(small_muted("Also select faces with a similar…"));
                                for (label, by, tip) in [
                                    ("Direction", crate::mesh::SimilarBy::Normal, "Faces pointing the same way, e.g. every sill or every roof slope"),
                                    ("Size", crate::mesh::SimilarBy::Area, "Faces of about the same area"),
                                    ("Colour", crate::mesh::SimilarBy::Color, "Faces painted about the same colour"),
                                ] {
                                    if ui.button(label).on_hover_text(tip).clicked() {
                                        similar = Some(by);
                                        ui.close_menu();
                                    }
                                }
                            })
                            .response
                            .on_hover_text("Select similar faces on the selected parts");
                        });
                        if let Some(by) = similar {
                            let mut added = 0;
                            for o in &mut scene.objects {
                                if !o.mesh.selected_faces.is_empty() {
                                    added += o.mesh.select_similar(by, by.default_tolerance());
                                }
                            }
                            scene.selection_volume = None;
                            update_pending_anchor_from_selection(scene);
                            state.status_message = format!("Added {}", plural(added, "similar face", "similar faces"));
                            state.scene_dirty_for_disk = true;
                        }
                        let comment = if wide { icon_text(icon::CHAT_CIRCLE_TEXT, "Comment") } else { icon::CHAT_CIRCLE_TEXT.into() };
                        if ui.button(RichText::new(comment).color(ACCENT))
                            .on_hover_text("Write a comment about this selection  ·  M").clicked() {
                            state.feedback.scene_wide = false;
                            state.compose_comment();
                        }
                        if small(ui, icon::X_CIRCLE, "Clear selection  ·  Esc", true) {
                            scene.selection_volume = None;
                            scene.clear_all_selections();
                            scene.selected_object = None;
                            state.scene_dirty_for_disk = true;
                        }
                    });
                });
        });
}

/// Shading, overlays and camera menu, top-right of the viewport.
fn viewport_view_controls(
    ctx: &egui::Context,
    rect: egui::Rect,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    renderer: &mut Renderer3D,
    state: &mut UiState,
    context: Option<egui::Rect>,
) {
    // Stack the floating controls only when the current tool options need the space.
    let top = context.filter(|bar| rect.right() - bar.right() < 385.0)
        .map_or(rect.top() + 12.0, |bar| bar.bottom() + 9.0);
    egui::Area::new("viewport_view".into())
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(egui::pos2(rect.right() - 12.0, top))
        .show(ctx, |ui| {
            overlay_frame()
                .inner_margin(egui::Margin::same(4))
                .corner_radius(11)
                .show(ui, |ui| {
                    ui.set_max_width((rect.width() - 90.0).max(160.0));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for (mode, glyph, tip) in [
                            (ViewportShading::StudioLit, icon::SUN, "Lit · materials and studio lighting"),
                            (ViewportShading::SculptClay, icon::SPHERE, "Clay · neutral material to judge form"),
                            (ViewportShading::WireframeOnly, icon::CUBE_TRANSPARENT, "Wireframe only"),
                        ] {
                            if icon_button(ui, glyph, tip, renderer.shading == mode, true).clicked() {
                                renderer.shading = mode;
                            }
                        }
                        vdivider(ui);
                        if icon_button(ui, icon::POLYGON, "Show edges", renderer.show_wireframe_overlay, true).clicked() {
                            renderer.show_wireframe_overlay = !renderer.show_wireframe_overlay;
                        }
                        if icon_button(ui, icon::GRID_FOUR, "Ground grid and contact shadow", renderer.show_grid, true).clicked() {
                            renderer.show_grid = !renderer.show_grid;
                        }
                        if icon_button(ui, icon::GHOST, "Ghost everything except the selection", renderer.ghost_unselected, true).clicked() {
                            renderer.ghost_unselected = !renderer.ghost_unselected;
                        }
                        if icon_button(ui, icon::KNIFE, "Section plane · cut the model to see inside", state.clip_enabled, true).clicked() {
                            state.clip_enabled = !state.clip_enabled;
                            if state.clip_enabled {
                                state.scene_tab = 1;
                            }
                        }
                        vdivider(ui);
                        crate::viewport_input::menu_button(
                            ui,
                            RichText::new(format!(
                                "{}  {}",
                                if camera.orthographic { "Ortho" } else { "Persp" },
                                icon::CARET_DOWN
                            ))
                            .size(13.0),
                            |ui| {
                                ui.set_min_width(190.0);
                                for (name, f) in [
                                    ("Front", OrbitCamera::set_view_front as fn(&mut OrbitCamera)),
                                    ("Right", OrbitCamera::set_view_right),
                                    ("Top", OrbitCamera::set_view_top),
                                ] {
                                    if ui.button(name).clicked() {
                                        f(camera);
                                        ui.close_menu();
                                    }
                                }
                                ui.separator();
                                toggle(ui, &mut camera.orthographic, "Orthographic");
                                ui.separator();
                                if ui.add(egui::Button::new("Frame selection").shortcut_text("F")).clicked() {
                                    frame_selection(scene, camera);
                                    ui.close_menu();
                                }
                                if ui.button("Frame all").clicked() {
                                    frame_all(scene, camera);
                                    ui.close_menu();
                                }
                            },
                        )
                        .response
                        .on_hover_text("Camera views and projection");
                    });
                });
        });
}

/// Orientation gizmo; click an axis to look along it.
fn viewport_axis_gizmo(ctx: &egui::Context, rect: egui::Rect, camera: &mut OrbitCamera) {
    let radius = 34.0;
    let center = rect.right_bottom() + egui::vec2(-radius - 22.0, -radius - 22.0);
    let area = egui::Rect::from_center_size(center, egui::vec2(radius * 2.0 + 24.0, radius * 2.0 + 24.0));
    egui::Area::new("axis_gizmo".into())
        .fixed_pos(area.min)
        .show(ctx, |ui| {
            let (r, bg) = ui.allocate_exact_size(area.size(), egui::Sense::hover());
            let p = ui.painter();
            if bg.hovered() {
                p.circle_filled(center, radius + 12.0, OVERLAY);
            }
            let view = camera.view_matrix();
            let mut axes: Vec<(Vec3, Color32, &str, f32, f32, f32)> = Vec::new();
            for (dir, color, label, yaw, pitch) in [
                (Vec3::X, Color32::from_rgb(236, 92, 104), "X", std::f32::consts::FRAC_PI_2, 0.0),
                (Vec3::Y, Color32::from_rgb(132, 214, 96), "Y", 0.0, std::f32::consts::FRAC_PI_2 - 0.021),
                (Vec3::Z, Color32::from_rgb(92, 150, 240), "Z", 0.0, 0.0),
                (-Vec3::X, Color32::from_rgb(236, 92, 104), "", -std::f32::consts::FRAC_PI_2, 0.0),
                (-Vec3::Y, Color32::from_rgb(132, 214, 96), "", 0.0, -(std::f32::consts::FRAC_PI_2 - 0.021)),
                (-Vec3::Z, Color32::from_rgb(92, 150, 240), "", std::f32::consts::PI, 0.0),
            ] {
                let v = view.transform_vector3(dir);
                axes.push((v, color, label, yaw, pitch, v.z));
            }
            // Far axes first so near ones draw on top.
            axes.sort_by(|a, b| a.5.total_cmp(&b.5));
            let mut clicked = None;
            for (i, (v, color, label, yaw, pitch, _)) in axes.iter().enumerate() {
                let tip = center + egui::vec2(v.x, -v.y) * radius;
                let positive = !label.is_empty();
                if positive {
                    p.line_segment([center, tip], egui::Stroke::new(2.0_f32, *color));
                }
                let knob = if positive { 9.0 } else { 6.5 };
                let resp = ui.interact(
                    egui::Rect::from_center_size(tip, egui::vec2(knob * 2.0, knob * 2.0)),
                    ui.id().with(("axis", i)),
                    egui::Sense::click(),
                );
                let fill = if positive { *color } else { color.gamma_multiply(0.35) };
                p.circle(tip, knob, fill, egui::Stroke::new(if resp.hovered() { 1.5_f32 } else { 0.0 }, Color32::WHITE));
                if positive {
                    p.text(tip, egui::Align2::CENTER_CENTER, *label, medium_font(11.0), Color32::from_rgb(16, 18, 24));
                }
                if resp.clicked() {
                    clicked = Some((*yaw, *pitch));
                }
                resp.on_hover_text("Look along this axis");
            }
            if let Some((yaw, pitch)) = clicked {
                camera.yaw = yaw;
                camera.pitch = pitch;
            }
            let _ = r;
        });
}

#[derive(Clone, Copy)]
enum Cmd {
    Mode(SmartSelectMode),
    Measure,
    Fly,
    FrameSelection,
    FrameAll,
    ViewFront,
    ViewRight,
    ViewTop,
    Ortho,
    Shading(ViewportShading),
    Edges,
    Grid,
    Ghost,
    Section,
    Undo,
    Redo,
    Save,
    SaveAs,
    Open,
    New,
    Recover,
    Export,
    SendDrafts,
    AutoSend,
    Comment,
    CommentsTab,
    RevisionsTab,
    Library,
    BackToLive,
    ClearSelection,
    Shortcuts,
}

#[allow(clippy::too_many_arguments)]
fn draw_command_palette(
    ctx: &egui::Context,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    renderer: &mut Renderer3D,
    history: &UndoHistory,
    state: &mut UiState,
    comparing: bool,
    in_progress: bool,
) {
    use serde_json::json;
    if !state.palette_open {
        return;
    }
    let drafts = scene.draft_count();
    let editable = !comparing && !in_progress;
    let [undo_key, redo_key, save_key, new_key, library_key] = ["Z", "Shift+Z", "S", "N", "L"].map(command_key);
    let mut commands: Vec<(&str, String, &str, bool, Cmd)> = vec![
        (icon::CUBE, "Select: Part".into(), "1", !comparing, Cmd::Mode(SmartSelectMode::SubPart)),
        (icon::POLYGON, "Select: Surface".into(), "2", !comparing, Cmd::Mode(SmartSelectMode::SmartSurface)),
        (icon::STACK, "Select: Layer (whole object)".into(), "3", !comparing, Cmd::Mode(SmartSelectMode::WholeLayer)),
        (icon::SELECTION, "Select: Box".into(), "4", !comparing, Cmd::Mode(SmartSelectMode::Box)),
        (icon::TRIANGLE, "Select: Face (single polygons)".into(), "5", !comparing, Cmd::Mode(SmartSelectMode::Face)),
        (icon::BOUNDING_BOX, "Select: 3D box (volume)".into(), "6", !comparing, Cmd::Mode(SmartSelectMode::Volume)),
        (icon::X_CIRCLE, "Clear selection".into(), "Esc", scene.has_any_selection(), Cmd::ClearSelection),
        (icon::CHAT_CIRCLE_TEXT, "Comment on selection".into(), "M", !comparing, Cmd::Comment),
        (icon::PAPER_PLANE_TILT, format!("Send {} to the agent", plural(drafts, "draft", "drafts")), "", drafts > 0 && !comparing && state.feedback.edit.is_none(), Cmd::SendDrafts),
        (icon::LIGHTNING, format!("Send comments immediately: {}", if state.auto_send { "on → off" } else { "off → on" }), "", true, Cmd::AutoSend),
        (icon::CHAT_TEXT, "Show comments".into(), "", true, Cmd::CommentsTab),
        (icon::GIT_DIFF, "Show revisions".into(), "", true, Cmd::RevisionsTab),
        (icon::BOOKS, "Open asset library".into(), &library_key, true, Cmd::Library),
        (icon::ARROW_LEFT, "Back to live scene".into(), "", comparing, Cmd::BackToLive),
        (icon::RULER, "Measure".into(), "", !comparing, Cmd::Measure),
        (icon::AIRPLANE_TILT, "Fly mode".into(), "`", true, Cmd::Fly),
        (icon::FRAME_CORNERS, "Frame selection".into(), "F", true, Cmd::FrameSelection),
        (icon::CORNERS_OUT, "Frame all".into(), "", true, Cmd::FrameAll),
        (icon::CUBE, "View: Front".into(), "", true, Cmd::ViewFront),
        (icon::CUBE, "View: Right".into(), "", true, Cmd::ViewRight),
        (icon::CUBE, "View: Top".into(), "", true, Cmd::ViewTop),
        (icon::PERSPECTIVE, "Toggle orthographic camera".into(), "", true, Cmd::Ortho),
        (icon::SUN, "Shading: Lit".into(), "", true, Cmd::Shading(ViewportShading::StudioLit)),
        (icon::SPHERE, "Shading: Clay".into(), "", true, Cmd::Shading(ViewportShading::SculptClay)),
        (icon::CUBE_TRANSPARENT, "Shading: Wireframe".into(), "", true, Cmd::Shading(ViewportShading::WireframeOnly)),
        (icon::POLYGON, "Toggle edges".into(), "", true, Cmd::Edges),
        (icon::GRID_FOUR, "Toggle grid and shadow".into(), "", true, Cmd::Grid),
        (icon::GHOST, "Toggle ghosting".into(), "", true, Cmd::Ghost),
        (icon::KNIFE, "Toggle section plane".into(), "", true, Cmd::Section),
        (icon::ARROW_COUNTER_CLOCKWISE, "Undo".into(), &undo_key, history.can_undo() && editable, Cmd::Undo),
        (icon::ARROW_CLOCKWISE, "Redo".into(), &redo_key, history.can_redo() && editable, Cmd::Redo),
        (icon::FLOPPY_DISK, "Save project".into(), &save_key, !comparing, Cmd::Save),
        (icon::FLOPPY_DISK, "Save project as…".into(), "", true, Cmd::SaveAs),
        (icon::FOLDER_OPEN, "Open project…".into(), "", true, Cmd::Open),
        (icon::FILE_PLUS, "New project…".into(), &new_key, !comparing, Cmd::New),
        (icon::CLOCK_COUNTER_CLOCKWISE, "Recover autosave…".into(), "", true, Cmd::Recover),
        (icon::EXPORT, "Export model…".into(), "", true, Cmd::Export),
        (icon::KEYBOARD, "Keyboard shortcuts".into(), "F1", true, Cmd::Shortcuts),
    ];
    let query = state.palette_query.to_lowercase();
    commands.retain(|(_, label, _, enabled, _)| {
        *enabled && query.split_whitespace().all(|w| label.to_lowercase().contains(w))
    });
    let count = commands.len();
    if count > 0 {
        state.palette_index = state.palette_index.min(count - 1);
    }
    let (up, down, enter, escape) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
            i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
        )
    });
    if escape {
        state.palette_open = false;
        return;
    }
    if down && count > 0 {
        state.palette_index = (state.palette_index + 1) % count;
    }
    if up && count > 0 {
        state.palette_index = (state.palette_index + count - 1) % count;
    }
    let mut run = enter.then(|| commands.get(state.palette_index).map(|c| c.4)).flatten();

    let screen = ctx.screen_rect();
    // Dim the app behind the palette; clicking outside closes it.
    let backdrop = egui::Area::new("palette_backdrop".into())
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (r, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
            ui.painter().rect_filled(r, 0, Color32::from_black_alpha(110));
            resp.clicked()
        })
        .inner;
    egui::Area::new("command_palette".into())
        .order(egui::Order::Tooltip)
        .pivot(egui::Align2::CENTER_TOP)
        .fixed_pos(egui::pos2(screen.center().x, screen.top() + 90.0))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(CARD)
                .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(54, 66, 84)))
                .corner_radius(14)
                .shadow(ctx.style().visuals.window_shadow)
                .inner_margin(8)
                .show(ui, |ui| {
                    ui.set_width(560.0);
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui.label(RichText::new(icon::MAGNIFYING_GLASS).size(17.0).color(SUBTLE));
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut state.palette_query)
                                .hint_text(hint("Type a command…"))
                                .frame(false)
                                .font(FontId::proportional(16.0))
                                .desired_width(f32::INFINITY)
                                .margin(egui::vec2(4.0, 8.0)),
                        );
                        r.request_focus();
                        if r.changed() {
                            state.palette_index = 0;
                        }
                    });
                    ui.separator();
                    egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        if commands.is_empty() {
                            ui.add_space(8.0);
                            ui.label(small_muted("  No matching commands"));
                            ui.add_space(8.0);
                        }
                        for (i, (glyph, label, keys, _, cmd)) in commands.iter().enumerate() {
                            let active = i == state.palette_index;
                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click());
                            if resp.hovered() && ui.input(|i| i.pointer.delta().length_sq() > 0.0) {
                                state.palette_index = i;
                            }
                            let p = ui.painter();
                            if active {
                                p.rect_filled(rect, 8, SELECTED_ROW);
                                if up || down {
                                    ui.scroll_to_rect(rect, None);
                                }
                            }
                            p.text(rect.left_center() + egui::vec2(14.0, 0.0), egui::Align2::LEFT_CENTER, *glyph, FontId::proportional(16.0), if active { ACCENT } else { MUTED });
                            p.text(rect.left_center() + egui::vec2(42.0, 0.0), egui::Align2::LEFT_CENTER, label, FontId::proportional(14.5), TEXT);
                            if !keys.is_empty() {
                                p.text(rect.right_center() - egui::vec2(12.0, 0.0), egui::Align2::RIGHT_CENTER, *keys, medium_font(12.0), SUBTLE);
                            }
                            if resp.clicked() {
                                run = Some(*cmd);
                            }
                        }
                    });
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        ui.label(small_muted("↑↓ move   ·   Enter run   ·   Esc close"));
                    });
                });
        });
    if backdrop && run.is_none() {
        state.palette_open = false;
    }
    let Some(cmd) = run else { return };
    state.palette_open = false;
    match cmd {
        Cmd::Mode(m) => {
            if m == SmartSelectMode::Box && state.select_mode != SmartSelectMode::Box {
                state.prev_select_mode = state.select_mode;
            }
            state.select_mode = m;
            state.measure_active = false;
            state.hover_preview_seed_face = None;
        }
        Cmd::Measure => state.measure_active = !state.measure_active,
        Cmd::Fly => state.fly_toggle_requested = true,
        Cmd::FrameSelection => frame_selection(scene, camera),
        Cmd::FrameAll => frame_all(scene, camera),
        Cmd::ViewFront => camera.set_view_front(),
        Cmd::ViewRight => camera.set_view_right(),
        Cmd::ViewTop => camera.set_view_top(),
        Cmd::Ortho => camera.orthographic = !camera.orthographic,
        Cmd::Shading(s) => renderer.shading = s,
        Cmd::Edges => renderer.show_wireframe_overlay = !renderer.show_wireframe_overlay,
        Cmd::Grid => renderer.show_grid = !renderer.show_grid,
        Cmd::Ghost => renderer.ghost_unselected = !renderer.ghost_unselected,
        Cmd::Section => {
            state.clip_enabled = !state.clip_enabled;
            state.scene_tab = 1;
        }
        Cmd::Undo => action(state, "undo", json!({})),
        Cmd::Redo => action(state, "redo", json!({})),
        Cmd::Save => {
            if scene.project_path.is_some() {
                action(state, "save_project", json!({}));
            } else {
                ask_project_file(state, scene, "save");
            }
        }
        Cmd::SaveAs => ask_project_file(state, scene, "save"),
        Cmd::Open => open_projects(state, false),
        Cmd::New => open_projects(state, true),
        Cmd::Recover => ask_project_file(state, scene, "recover"),
        Cmd::Export => state.show_io_modal = true,
        Cmd::SendDrafts => feedback::send_all(scene, state),
        Cmd::AutoSend => state.auto_send = !state.auto_send,
        Cmd::Comment => {
            state.feedback.scene_wide = false;
            state.compose_comment();
        }
        Cmd::CommentsTab => {
            state.review_tab = 0;
            state.feedback.composing = false;
        }
        Cmd::RevisionsTab => state.review_tab = 1,
        Cmd::Library => open_library(state),
        Cmd::BackToLive => {
            leave_comparison(scene, state);
            scene.invalidate_mesh_caches();
            renderer.invalidate_cache();
        }
        Cmd::ClearSelection => {
            scene.clear_all_selections();
            scene.selected_object = None;
            state.scene_dirty_for_disk = true;
        }
        Cmd::Shortcuts => state.show_shortcuts = true,
    }
}

fn draw_dialogs(ctx: &egui::Context, scene: &Scene, state: &mut UiState) {
    use serde_json::json;
    let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));

    if let Some(mode) = state.project_dialog.clone() {
        let mut open = true;
        let (title, verb, help) = match mode.as_str() {
            "open" => (
                "Open project",
                "Open project",
                "Loads geometry, feedback, saved views and revision history.",
            ),
            "recover" => (
                "Recover autosave",
                "Recover autosave",
                "Loads the most recent .autosave copy of this project.",
            ),
            _ => (
                "Save project",
                "Save project",
                "Saves geometry, feedback, saved views and revision history, and puts the model in your library.",
            ),
        };
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(480.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                eyebrow(ui, "Project file (.spatial.json)");
                let r = text_field(ui, &mut state.project_file, "path/to/project.spatial.json", f32::INFINITY);
                if !r.has_focus() && ui.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                }
                ui.label(small_muted(help));
                ui.add_space(4.0);
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let ok = !state.project_file.trim().is_empty();
                // Another file is another project, also when this one is in the library.
                let mut place = String::new();
                if mode == "save" && (scene.library_asset.is_none() || scene.project_path.is_some()) {
                    eyebrow(ui, "In the library");
                    let (collection, folder) = (&mut state.projects.collection, &mut state.projects.folder);
                    place = library_place_fields(ui, &state.library.collections, collection, folder, "Collection (optional)");
                    ui.add_space(4.0);
                }
                ui.horizontal(|ui| {
                    if primary(ui, verb, ok) || (enter && ok) {
                        let path = expand_home(&state.project_file);
                        if mode == "save" {
                            let place = Some(place).filter(|place| !place.is_empty());
                            action(state, "save_project", json!({ "path": path, "collection": place }));
                        } else {
                            action(state, "open_project", json!({ "path": path, "recover": mode == "recover" }));
                        }
                        state.project_dialog = None;
                    }
                    if ui.button("Cancel").clicked() {
                        state.project_dialog = None;
                    }
                });
            });
        if !open || escape {
            state.project_dialog = None;
        }
    }

    if state.show_io_modal {
        let mut open = true;
        egui::Window::new("Export model")
            .open(&mut open)
            .default_width(460.0)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                eyebrow(ui, "Format");
                let ext = std::path::Path::new(state.io_file_path.trim())
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_lowercase())
                    .unwrap_or_default();
                let mut chosen: &str = &ext;
                if segmented(
                    ui,
                    &mut chosen,
                    &[
                        ("obj", "OBJ".into(), "Wavefront OBJ"),
                        ("stl", "STL".into(), "STL for 3D printing"),
                        ("glb", "GLB".into(), "Binary glTF 2.0"),
                    ],
                ) {
                    state.io_file_path = std::path::Path::new(state.io_file_path.trim())
                        .with_extension(chosen)
                        .to_string_lossy()
                        .into_owned();
                }
                eyebrow(ui, "Destination");
                let r = text_field(
                    ui,
                    &mut state.io_file_path,
                    "model_export.obj",
                    f32::INFINITY,
                );
                if !r.has_focus() && ui.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                }
                let valid = matches!(ext.as_str(), "obj" | "stl" | "glb");
                if !valid && !state.io_file_path.trim().is_empty() {
                    ui.label(
                        RichText::new("Use a .obj, .stl or .glb file name")
                            .small()
                            .color(WARN),
                    );
                }
                let path = expand_home(&state.io_file_path);
                if ext == "glb" {
                    // The game-ready format: Godot and Blender both import it.
                    let godot = crate::gltf::godot_resource_path(std::path::Path::new(&path));
                    if let Some((_, res)) = &godot {
                        ui.label(small_muted(format!("Godot project file · {res}")));
                    }
                    load_export_choices(&mut state.library.export, &crate::library::root());
                    export_options(ui, &mut state.library.export, true, "scene_export_collision");
                    ui.label(small_muted(
                        "Collision shapes are read by Godot. Save inside a Godot project and it imports the file by itself.",
                    ));
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    let ready = valid && state.busy_operation.is_none();
                    if primary(ui, "Export scene", ready) || (enter && ready) {
                        let export = &state.library.export;
                        let mut args = json!({ "path": path });
                        if ext == "glb" {
                            args["merge"] = json!(!export.separate);
                            args["collision"] = json!(export.collision.name());
                            args["max_triangles"] = json!(export.max_triangles().unwrap_or(0));
                            args["bake_texture"] = json!(export.bake);
                            args["texture_size"] = json!(export.bake_texture());
                        }
                        action(state, "export_model", args);
                        state.show_io_modal = false;
                    }
                    if ui.button("Cancel").clicked() {
                        state.show_io_modal = false;
                    }
                });
            });
        if !open || escape {
            state.show_io_modal = false;
        }
    }

    if let Some(path) = state.lightbox.clone() {
        let screen = ctx.screen_rect();
        egui::Area::new("lightbox_scrim".into())
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 0, Color32::from_black_alpha(200));
                if let Ok(texture) = load_screenshot(ctx, state, &path) {
                    let size = texture.size_vec2();
                    let scale = ((screen.width() * 0.88) / size.x)
                        .min((screen.height() * 0.85) / size.y)
                        .min(2.0);
                    let img_rect = egui::Rect::from_center_size(screen.center(), size * scale);
                    ui.painter().image(
                        texture.id(),
                        img_rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.painter().text(
                        egui::pos2(img_rect.left(), img_rect.bottom() + 10.0),
                        egui::Align2::LEFT_TOP,
                        format!("{path}   ·   click or press Esc to close"),
                        FontId::proportional(12.0),
                        MUTED,
                    );
                }
                if resp.clicked() {
                    state.lightbox = None;
                }
            });
        if escape {
            state.lightbox = None;
        }
    }

    if state.show_shortcuts {
        let mut open = true;
        shortcuts_window(ctx, &mut open);
        if !open || (escape && !state.modal_open()) {
            state.show_shortcuts = false;
        }
    }
}

/// Every key, in two columns where there is room. It scrolls when the window is lower than the list.
fn shortcuts_window(ctx: &egui::Context, open: &mut bool) {
    let spaced = ["Enter", "K", "O", "N", "L", "S", "Z", "Shift+Z"].map(|k| command_key(k).replace('+', " + "));
    let [submit_key, palette_key, projects_key, new_key, library_key, save_key, undo_key, redo_key] =
        spaced.each_ref().map(String::as_str);
    let groups: [(&str, &[(&str, &str)]); 5] = [
        (
            "Select",
            &[
                ("1  2  3", "Part · Surface · Layer"),
                ("4  5  6", "Box · Face · 3D box"),
                ("3D box", "Click a surface to place it, drag handles to resize"),
                ("I", "Invert selection"),
                ("Ctrl + C", "Toggle the box selector"),
                ("Box: drag", "Select visible faces in a rectangle"),
                ("Tab", "Cycle selection mode"),
                ("Shift + click", "Add to selection"),
                ("Ctrl + click", "Remove from selection"),
                ("A", "Select all faces of the active part"),
                ("]  /  [", "Grow / shrink selection"),
                ("Esc  or  C", "Clear selection"),
                ("M", "Write a comment"),
                (submit_key, "Save a draft, send or reply"),
            ],
        ),
        (
            "Navigate",
            &[
                ("Middle-drag  /  Alt + drag", "Orbit"),
                ("Right-drag  /  Shift + middle", "Pan"),
                ("Scroll", "Zoom"),
                ("F", "Frame selection"),
                ("`  (backtick)", "Enter / leave fly mode"),
            ],
        ),
        (
            "Review",
            &[
                ("Space", "Flip between before and after"),
                ("F", "Frame what changed"),
                ("Esc", "Back to the live scene"),
            ],
        ),
        (
            "Fly mode",
            &[
                ("W A S D  /  arrows", "Move"),
                ("Q  /  E  or  Space", "Down / up"),
                ("Mouse", "Look around"),
                ("Shift  /  Ctrl", "Fast / slow"),
                ("Scroll", "Change fly speed"),
                ("Click", "Select at the crosshair"),
                ("Esc  /  `  /  right-click", "Leave fly mode"),
            ],
        ),
        (
            "Project",
            &[
                (palette_key, "Command palette"),
                (projects_key, "Projects"),
                (new_key, "New project"),
                (library_key, "Asset library"),
                (save_key, "Save project"),
                (undo_key, "Undo"),
                (redo_key, "Redo"),
                ("Del", "Delete the selected parts"),
                ("Drop images", "Attach references to your next comment"),
                ("F1  or  ?", "Toggle this panel"),
            ],
        ),
    ];
    let list = |ui: &mut egui::Ui, groups: &[(&str, &[(&str, &str)])]| {
        for (group, rows) in groups {
            eyebrow(ui, group);
            egui::Grid::new(group).num_columns(2).min_row_height(20.0).spacing([18.0, 5.0]).show(ui, |ui| {
                for (keys, what) in *rows {
                    ui.label(RichText::new(*keys).font(medium_font(13.0)).color(ACCENT));
                    ui.label(RichText::new(*what).size(13.5));
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
        }
    };
    let screen = ctx.screen_rect().size();
    egui::Window::new("Keyboard shortcuts")
        .open(open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.spacing_mut().interact_size.y = 20.0;
            egui::ScrollArea::vertical().max_height((screen.y - 110.0).max(120.0)).show(ui, |ui| {
                if screen.x < 940.0 {
                    return list(ui, &groups);
                }
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 28.0;
                    for half in [&groups[..2], &groups[2..]] {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            list(ui, half);
                        });
                    }
                });
            });
        });
}

/// Speeds are in metres; the user reads them in the project's unit.
fn fly_hint(speed: f32, scene: &Scene) -> String {
    format!(
        "Fly · WASD move · Q/E down/up · Shift fast · Ctrl slow · Scroll speed ({:.1} {}/s) · Click selects at the crosshair · Esc exits",
        speed * scene.unit_factor(),
        scene.units
    )
}

pub fn measurement_text(points: &[Vec3], factor: f32, unit: &str) -> Option<String> {
    if points.len() < 2 {
        return None;
    }
    let distance = points[0].distance(points[1]) * factor;
    let mut result = format!("Distance {distance:.3} {unit}");
    if points.len() >= 3 {
        let a = points[0] - points[1];
        let b = points[2] - points[1];
        if a.length_squared() > 1e-12 && b.length_squared() > 1e-12 {
            result.push_str(&format!(
                " · Angle {:.1}°",
                a.normalize()
                    .dot(b.normalize())
                    .clamp(-1.0, 1.0)
                    .acos()
                    .to_degrees()
            ));
        }
    }
    Some(result)
}

/// What starting a new project would do to the current one, as shown in the confirmation.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn section_plane_follows_its_settings() {
        let mut state = UiState::default();
        assert_eq!(state.section_plane(), None);
        for (axis, flip, offset) in [(0, false, 0.5), (1, true, -1.25), (2, true, 0.0)] {
            (state.clip_enabled, state.clip_axis, state.clip_flip, state.clip_offset) = (true, axis, flip, offset);
            let plane = state.section_plane().unwrap();
            // The cut goes through the offset, and an offscreen capture can take it over.
            assert!((plane[axis] * offset + plane[3]).abs() < 1e-6);
            let mut capture = UiState::default();
            capture.adopt_section_plane(Some(plane));
            assert_eq!(capture.section_plane(), Some(plane));
        }
        state.adopt_section_plane(None);
        assert_eq!(state.section_plane(), None);
    }

    /// The header says "listening" for three seconds; it has to be drawn again to stop.
    #[test]
    fn agent_label_asks_to_be_redrawn_when_it_changes() {
        let (scene, mut state) = (Scene::empty(), UiState::default());
        assert_eq!(agent::changes_in(&scene, &state), None);
        state.agent.begin("get_feedback_state", &serde_json::json!({}), &scene);
        assert_eq!(agent::summary(&scene, &state).0, "Agent listening for feedback");
        assert!(agent::changes_in(&scene, &state).unwrap() <= std::time::Duration::from_secs(1));
    }

    #[test]
    fn save_and_recover_start_with_the_right_file() {
        use crate::ipc::{IpcRequest, execute_ipc_command};
        let dir = std::env::temp_dir().join(format!("rust_modeler_dialog_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::project::set_test_folder("RUST_MODELER_PROJECTS", &dir);
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &dir.join("library"));
        let mut scene = Scene::empty();
        scene.project_name = "Castle".into();
        let mut state = UiState::default();
        let save = |scene: &mut Scene, path: &str| {
            let request = IpcRequest { tool: "save_project".into(), args: serde_json::json!({ "path": path }) };
            let (mut camera, mut history) = (OrbitCamera::default(), UndoHistory::default());
            let (shading, state) = (&mut ViewportShading::StudioLit, &mut UiState::default());
            execute_ipc_command(&request, scene, &mut camera, &mut history, state, shading, &mut false, &mut true)
        };

        // The projects folder does not exist yet; saving there makes it.
        ask_project_file(&mut state, &scene, "save");
        let castle = dir.join("Castle.spatial.json").to_string_lossy().into_owned();
        assert_eq!(state.project_file, castle);
        assert!(save(&mut scene, &state.project_file).ok);

        // From then on both dialogs are about the open project.
        for mode in ["save", "recover"] {
            state.project_file.clear();
            ask_project_file(&mut state, &scene, mode);
            assert_eq!((state.project_file.as_str(), state.project_dialog.as_deref()), (&castle[..], Some(mode)));
        }

        // Another project with the same title gets a name of its own and has no autosave.
        scene.project_path = None;
        ask_project_file(&mut state, &scene, "save");
        assert_eq!(state.project_file, dir.join("Castle 2.spatial.json").to_string_lossy());
        ask_project_file(&mut state, &scene, "recover");
        assert_eq!(state.project_file, "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fly_speed_is_shown_in_the_unit_of_the_project() {
        let mut scene = Scene::empty();
        assert!(fly_hint(1.5, &scene).contains("(1.5 m/s)"));
        scene.units = "cm".into();
        assert!(fly_hint(1.5, &scene).contains("(150.0 cm/s)"));
    }

    #[test]
    fn the_key_list_stays_inside_the_window() {
        for size in [egui::vec2(1920.0, 1000.0), egui::vec2(1280.0, 720.0), egui::vec2(800.0, 600.0)] {
            let ctx = egui::Context::default();
            apply_theme(&ctx);
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            for _ in 0..3 {
                let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
                let _ = ctx.run(input, |ctx| shortcuts_window(ctx, &mut true));
            }
            let window = ctx.memory(|m| m.area_rect(egui::Id::new("Keyboard shortcuts"))).unwrap();
            assert!(screen.contains_rect(window), "{window:?} is cut off in {size:?}");
        }
    }

    #[test]
    fn shortcuts_are_named_after_the_key_the_app_listens_for() {
        let expected = if cfg!(target_os = "macos") { ["⌘S", "⇧⌘Z", "⌘ Enter"] } else { ["Ctrl+S", "Ctrl+Shift+Z", "Ctrl+Enter"] };
        assert_eq!(["S", "Shift+Z", "Enter"].map(command_key), expected);
    }

    #[test]
    fn sidebar_controls_fit_at_minimum_width() {
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let mut state = UiState::default();
        let mut scene = Scene::empty();
        scene.add_mesh_object("Long part name ".repeat(8), crate::mesh::Mesh::cube(2.0), [0.5; 3]);
        scene.add_general_comment("Revisit the materials");
        scene.comments[0].draft = true;
        let mut camera = OrbitCamera::default();
        for composing in [false, true] {
            state.feedback.composing = composing;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::SidePanel::left("narrow_parts").exact_width(230.0)
                    .frame(egui::Frame::new().inner_margin(16)).show(ctx, |ui| {
                        let width = ui.available_width();
                        scene_parts_tab(ui, &mut scene, &mut camera, &mut state, false);
                        assert!(ui.min_rect().width() <= width + 1.0);
                    });
                egui::SidePanel::right("narrow_feedback").exact_width(320.0)
                    .frame(egui::Frame::new().inner_margin(16)).show(ctx, |ui| {
                        let width = ui.available_width();
                        feedback::comments_tab(ui, &mut scene, &mut state, false);
                        assert!(ui.min_rect().width() <= width + 1.0);
                    });
            });
        }
    }

    #[test]
    fn load_screenshot_recovers_after_delayed_snapshot_file() {
        let ctx = egui::Context::default();
        let mut state = UiState::default();
        let path = std::env::temp_dir().join(format!(
            "rust_modeler_snap_test_{}.png",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let path_str = path.to_string_lossy().into_owned();

        assert!(load_screenshot(&ctx, &mut state, &path_str).is_err());
        assert!(!state.screenshot_cache.contains_key(&path_str));

        // Partial/empty or corrupt file must recover once replaced with a valid PNG.
        std::fs::write(&path, b"").unwrap();
        assert!(load_screenshot(&ctx, &mut state, &path_str).is_err());
        std::fs::write(&path, b"not a png").unwrap();
        assert!(load_screenshot(&ctx, &mut state, &path_str).is_err());

        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([180, 160, 255, 255]));
        img.save(&path).unwrap();
        let first = load_screenshot(&ctx, &mut state, &path_str).unwrap();
        assert_eq!(first.size(), [2, 2]);

        // Overwriting the same path with a new screenshot reloads instead of returning the stale cache.
        let img2 = image::RgbaImage::from_pixel(4, 3, image::Rgba([40, 200, 120, 255]));
        img2.save(&path).unwrap();
        let second = load_screenshot(&ctx, &mut state, &path_str).unwrap();
        assert_eq!(second.size(), [4, 3]);
        assert_eq!(state.screenshot_cache.len(), 1);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn selecting_part_from_list_clears_stale_face_selections_and_volume() {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Cube A", crate::mesh::Mesh::cube(1.0), [0.8; 3]);
        scene.add_mesh_object("Cube B", crate::mesh::Mesh::cube(1.0), [0.5; 3]);
        scene.objects[0].mesh.selected_faces.insert(0);
        scene.selected_object = Some(0);
        scene.selection_volume = Some(crate::scene::SelectionVolume {
            center: Vec3::ZERO,
            half_extents: Vec3::ONE,
            label: String::new(),
            left_out: None,
        });

        select_part_from_list(&mut scene, 1);

        assert_eq!(scene.selected_object, Some(1));
        assert!(scene.objects[0].mesh.selected_faces.is_empty());
        assert!(scene.selection_volume.is_none());
        assert_eq!(crate::library::selected_parts(&scene), vec![1]);
        let targets = scene.collect_current_target_sections(0.45);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].object_id, scene.objects[1].id);
    }

    #[test]
    fn composer_refreshes_when_the_same_part_gets_a_new_anchor() {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Part", crate::mesh::Mesh::cube(2.0), [0.5; 3]);
        scene.selected_object = Some(0);
        let id = scene.objects[0].id;

        let mut state = UiState::default();
        assert_eq!(
            current_target_sections(&scene, &mut state)[0].world_anchor,
            Vec3::ZERO
        );

        scene.pending_anchor = Some((id, Vec3::X, Vec3::X, Vec3::X));
        assert_eq!(
            current_target_sections(&scene, &mut state)[0].world_anchor,
            Vec3::X
        );
    }

    #[test]
    fn expand_home_resolves_tilde_paths() {
        assert_eq!(expand_home("~alice/project"), "~alice/project");
        if let Some(home) = crate::project::home_dir() {
            assert_eq!(std::path::PathBuf::from(expand_home("~")), home);
            assert_eq!(
                std::path::PathBuf::from(expand_home("~/game/assets")),
                home.join("game/assets")
            );
            #[cfg(windows)]
            assert_eq!(
                std::path::PathBuf::from(expand_home(r"~\game\assets")),
                home.join(r"game\assets")
            );
        }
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

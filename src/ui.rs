use crate::camera::OrbitCamera;
use crate::library_feedback::{LibraryPlace, tag};
use crate::gizmo::GizmoState;
use crate::history::UndoHistory;
use crate::renderer::{Renderer3D, ViewportShading};
use crate::review::RevisionStatus;
use crate::scene::{CommentStatus, Scene, SpatialComment};
use crate::voxel::{SculptSettings, VoxelBrushOp};
use egui::{Color32, FontId, RichText};
use glam::Vec3;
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
mod dialogs;
mod library_view;
mod projects_view;
mod review;
mod scene_panel;
mod theme;
mod viewport;
use dialogs::*;
use egui_phosphor::regular as icon;
use library_view::*;
use projects_view::*;
use review::*;
use scene_panel::*;
use theme::*;
use viewport::*;
pub use theme::{ACCENT, apply_theme};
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


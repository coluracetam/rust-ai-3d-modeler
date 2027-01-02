use crate::camera::OrbitCamera;
use crate::groups;
use crate::history::UndoHistory;
use crate::io;
use crate::mesh::{EditElementMode, Mesh};
use crate::renderer::{ViewportShading, render_scene_headless_to_png};
use crate::scene::{CommentTargetSection, InteractionMode, ProceduralPattern, Scene, SpatialComment};
use crate::ui::UiState;
use crate::voxel::{
    SculptBrush, SculptSettings, VoxelBrushOp, VoxelGrid, VoxelMeshingMode, apply_sculpt_stroke,
    voxel_remesh,
};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcRequest {
    pub tool: String,
    #[serde(default)]
    pub args: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
    pub message: String,
    #[serde(default)]
    pub data: Value,
}

impl IpcResponse {
    pub fn success(message: impl Into<String>, data: Value) -> Self {
        Self {
            ok: true,
            message: message.into(),
            data,
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            ok: false,
            message: message.into(),
            data: Value::Null,
        }
    }
}

/// The revision a call is about: the one it names, or the one in progress. There is only ever one.
fn open_revision(scene: &Scene, args: &serde_json::Value) -> Result<u64, String> {
    let in_progress = || scene.revisions.iter().find(|r| r.status == crate::review::RevisionStatus::InProgress);
    args["revision_id"]
        .as_u64()
        .or_else(|| in_progress().map(|r| r.id))
        .ok_or_else(|| "No revision is in progress; begin_revision starts one".into())
}

pub(crate) fn parse_vec3(v: &Value, default: Vec3) -> Vec3 {
    if let Some(arr) = v.as_array() {
        if arr.len() >= 3 {
            let x = arr[0].as_f64().unwrap_or(default.x as f64) as f32;
            let y = arr[1].as_f64().unwrap_or(default.y as f64) as f32;
            let z = arr[2].as_f64().unwrap_or(default.z as f64) as f32;
            return Vec3::new(x, y, z);
        }
    }
    default
}

/// Tells the agent when voxels were too coarse for parts of the shape.
fn lost_detail_warning(lost: f32, voxel_size: f32) -> Option<String> {
    (lost > 0.02).then(|| {
        format!(
            "{:.0}% of the surface was too thin for {voxel_size:.4}-sized voxels and is gone. Undo and use a higher resolution (up to {}), or remesh the thin pieces as separate parts",
            lost * 100.0,
            VoxelGrid::MAX_RESOLUTION
        )
    })
}

/// Says which texture layers a joined part has no room for.
pub(crate) fn missing_labels(names: Vec<String>) -> Option<String> {
    (!names.is_empty()).then(|| {
        format!("A part holds {} texture layers, so these were left out: {}", crate::texture::MAX_LAYERS, names.join(", "))
    })
}

pub(crate) fn parse_color(v: &Value, default: [f32; 3]) -> [f32; 3] {
    if let Some(arr) = v.as_array() {
        if arr.len() >= 3 {
            return [
                (arr[0].as_f64().unwrap_or(default[0] as f64) as f32).clamp(0.0, 1.0),
                (arr[1].as_f64().unwrap_or(default[1] as f64) as f32).clamp(0.0, 1.0),
                (arr[2].as_f64().unwrap_or(default[2] as f64) as f32).clamp(0.0, 1.0),
            ];
        }
    }
    default
}

pub(crate) fn resolve_object_index(scene: &Scene, args: &Value) -> Option<usize> {
    if let Some(id) = args.get("object_id").and_then(|v| v.as_u64()) {
        return scene.objects.iter().position(|o| o.id == id);
    }
    if let Some(name) = args.get("name").and_then(|v| v.as_str()) {
        let lower = name.to_lowercase();
        if let Some(idx) = scene
            .objects
            .iter()
            .position(|o| o.name.to_lowercase() == lower)
        {
            return Some(idx);
        }
    }
    scene.selected_object
}

/// Faces listed for one comment or selection. A brush over a dense part marks thousands, and an
/// answer with all of them is longer than most agents can read.
const MOST_FACES_LISTED: usize = 256;

/// Marked places as agents get them: without the hashes that only this app can use, and with
/// `too_many` in place of face lists past `MOST_FACES_LISTED`.
fn places_for_agent(places: &[CommentTargetSection], too_many: &str) -> Vec<Value> {
    let mut left = MOST_FACES_LISTED;
    places
        .iter()
        .map(|place| {
            let count = place.selected_faces.len();
            let mut out = json!({
                "object_id": place.object_id,
                "object_name": place.object_name,
                "label": place.label,
                "world_anchor": place.world_anchor.to_array(),
                "local_anchor": place.local_anchor.to_array(),
                "surface_normal": place.surface_normal.to_array(),
                "local_bounds_min": place.local_bounds_min.to_array(),
                "local_bounds_max": place.local_bounds_max.to_array(),
                "selected_faces_count": count,
            });
            if count <= left {
                left -= count;
                out["selected_faces"] = json!(place.selected_faces);
            } else {
                out["selected_faces_left_out"] = json!(too_many);
            }
            out
        })
        .collect()
}

/// The places of a comment, for `get_comments`, `select_comment_region` and `get_scene_info`.
fn comment_places(places: &[CommentTargetSection]) -> Vec<Value> {
    places_for_agent(places, "Too many to list. select_comment_region selects them; query_geometry then lists them")
}

/// A comment as agents get it.
fn comment_for_agent(scene: &Scene, c: &SpatialComment) -> Value {
    let resolved = scene.resolved_targets(c);
    let first = resolved.first();
    let object_id = first.map_or(c.object_id, |t| t.object_id);
    let object_name = match resolved.len() {
        0 => c.object_name.clone(),
        1 => resolved[0].object_name.clone(),
        n => {
            let names: Vec<&str> = resolved.iter().map(|t| t.object_name.as_str()).collect();
            format!("{n} Parts ({})", names.join(", "))
        }
    };
    let selected_faces: &[usize] = match first {
        Some(t) => &t.selected_faces,
        None if c.volume.is_some() => &[],
        None => &c.selected_faces,
    };
    let local_anchor = first.map_or(c.local_anchor, |t| t.local_anchor);
    let surface_normal = first.map_or(c.surface_normal, |t| t.surface_normal);
    let local_bounds_min = first.map_or(c.local_bounds_min, |t| t.local_bounds_min);
    let local_bounds_max = first.map_or(c.local_bounds_max, |t| t.local_bounds_max);
    json!({
        "id": c.id,
        "is_general": c.is_general || (c.object_id == 0 && c.volume.is_none()),
        "volume": c.volume.as_ref().map(|v| json!({
            "label": v.label,
            "center": v.center.to_array(),
            "size": (v.half_extents * 2.0).to_array(),
            "min": v.min().to_array(),
            "max": v.max().to_array(),
            "space": "world",
            "contains_geometry": !resolved.is_empty(),
        })),
        "object_id": object_id,
        "object_name": object_name,
        "comment": c.comment,
        "world_anchor": scene.current_comment_anchor(c).to_array(),
        "local_anchor": local_anchor.to_array(),
        "surface_normal": surface_normal.to_array(),
        "selection_radius": c.selection_radius,
        "selected_faces_count": selected_faces.len(),
        "local_bounds_min": local_bounds_min.to_array(),
        "local_bounds_max": local_bounds_max.to_array(),
        "targets_count": resolved.len(),
        "targets": comment_places(&resolved),
        "status": c.status,
        "needs_reattachment": scene.comment_needs_reattachment(c),
        "replies": c.replies,
        "resolved": c.resolved,
        "agent_reply": c.agent_reply,
        "awaits_agent": c.awaits_agent(),
        "draft": c.draft,
        "attachments": c.attachments,
    })
}

/// A part of the scene for an agent, with all there is to know about it.
fn every_detail(scene: &Scene, idx: usize, alone: bool) -> Value {
    let obj = &scene.objects[idx];
    let mut min_p = Vec3::splat(f32::MAX);
    let mut max_p = Vec3::splat(f32::MIN);
    for &p in &obj.mesh.positions {
        min_p = min_p.min(p);
        max_p = max_p.max(p);
    }
    if obj.mesh.positions.is_empty() {
        min_p = Vec3::ZERO;
        max_p = Vec3::ZERO;
    }
    let mut facts = json!({
        "index": idx,
        "id": obj.id,
        "name": obj.name,
        "visible": obj.visible,
        "selected": scene.selected_object == Some(idx),
        "is_voxel": obj.voxel_grid.is_some(),
        "vertices": obj.mesh.positions.len(),
        "faces": obj.mesh.faces.len(),
        "triangles": crate::agent_tools::triangle_count(&obj.mesh),
        "texture_layers": obj.textures.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        "world_bounds_min": crate::agent_tools::world_bounds(obj).map(|b| b.0.to_array()),
        "world_bounds_max": crate::agent_tools::world_bounds(obj).map(|b| b.1.to_array()),
        "selected_faces": obj.mesh.selected_faces.len(),
        "selected_edges": obj.mesh.selected_edges.len(),
        "selected_vertices": obj.mesh.selected_vertices.len(),
        "position": obj.transform.translation.to_array(),
        "rotation_deg": obj.transform.rotation_deg.to_array(),
        "scale": obj.transform.scale.to_array(),
        "color": obj.color,
        "roughness": obj.roughness,
        "metallic": obj.metallic,
        "flat_shading": obj.flat_shading,
        "sharp_angle_deg": obj.sharp_angle,
        "pattern": obj.pattern.label(),
        "secondary_color": obj.secondary_color,
        "texture_scale": obj.texture_scale,
        "emission_color": obj.emission_color,
        "emission_strength": obj.emission_strength,
        "local_bounds_min": min_p.to_array(),
        "local_bounds_max": max_p.to_array(),
    });
    crate::parametric::describe(obj, &mut facts, alone);
    crate::links::describe(scene, idx, true, &mut facts);
    facts
}

/// A part of a scene with many: what it is called, where it is and how heavy.
fn main_facts(scene: &Scene, idx: usize) -> Value {
    use crate::agent_tools::{round3, triangle_count, world_bounds};
    let obj = &scene.objects[idx];
    let bounds = world_bounds(obj);
    let mut facts = json!({
        "id": obj.id,
        "name": obj.name,
        "triangles": triangle_count(&obj.mesh),
        "world_bounds_min": bounds.map(|b| round3(b.0)),
        "world_bounds_max": bounds.map(|b| round3(b.1)),
    });
    if !obj.visible {
        facts["visible"] = json!(false);
    }
    if scene.selected_object == Some(idx) {
        facts["selected"] = json!(true);
    }
    crate::links::describe(scene, idx, false, &mut facts);
    facts
}

/// The groups among `parts` (`Group/Part` names), in the order of the scene, and how many are left out.
fn sum_up_groups(scene: &Scene, parts: &[usize]) -> (Vec<Value>, usize) {
    use crate::agent_tools::{parts_bounds, round3, triangle_count};
    let mut groups: Vec<(&str, Vec<usize>)> = Vec::new();
    let mut places: HashMap<&str, usize> = HashMap::new();
    for &i in parts {
        let Some((group, _)) = scene.objects[i].name.split_once('/') else { continue };
        let place = *places.entry(group).or_insert(groups.len());
        if place == groups.len() {
            groups.push((group, Vec::new()));
        }
        groups[place].1.push(i);
    }
    let describe = |(group, parts): (&str, Vec<usize>)| {
        let bounds = parts_bounds(scene, &parts);
        json!({
            "group": group,
            "parts": parts.len(),
            "triangles": parts.iter().map(|&i| triangle_count(&scene.objects[i].mesh)).sum::<usize>(),
            "world_bounds_min": bounds.map(|b| round3(b.0)),
            "world_bounds_max": bounds.map(|b| round3(b.1)),
        })
    };
    let left_out = groups.len().saturating_sub(LISTED_GROUPS);
    (groups.into_iter().take(LISTED_GROUPS).map(describe).collect(), left_out)
}

/// With more parts than this an answer keeps to the main facts of each. A part with every detail
/// takes about 800 characters.
pub const DETAILED_PARTS: usize = 40;
/// Parts an answer names at all, and groups it sums up.
const LISTED_PARTS: usize = 200;
const LISTED_GROUPS: usize = 100;

/// The scene for an agent, with `parts` (indices) described one by one, from the one at `offset`.
pub fn summarize_scene(
    scene: &Scene,
    parts: &[usize],
    offset: usize,
    camera: &OrbitCamera,
    shading: ViewportShading,
    show_wireframe: bool,
    show_grid: bool,
) -> Value {
    let brief = parts.len() > DETAILED_PARTS;
    let describe = |&idx: &usize| if brief { main_facts(scene, idx) } else { every_detail(scene, idx, parts.len() == 1) };
    let objects: Vec<Value> = parts.iter().skip(offset).take(LISTED_PARTS).map(describe).collect();
    let next = offset + objects.len();

    let unresolved_comments: Vec<Value> = scene
        .comments
        .iter()
        .filter(|c| !c.resolved && !c.draft)
        .map(|c| {
            let targets = scene.resolved_targets(c);
            let anchor = scene.current_comment_anchor(c);
            json!({
                "id": c.id,
                "is_general": c.is_general || (c.object_id == 0 && c.volume.is_none()),
                "object_id": c.object_id,
                "object_name": c.object_name,
                "comment": c.comment,
                "world_anchor": anchor.to_array(),
                "local_anchor": c.local_anchor.to_array(),
                "surface_normal": c.surface_normal.to_array(),
                "selection_radius": c.selection_radius,
                "selected_faces_count": c.selected_faces.len(),
                "local_bounds_min": c.local_bounds_min.to_array(),
                "local_bounds_max": c.local_bounds_max.to_array(),
                "targets_count": targets.len().max(if c.is_general || c.volume.is_some() { 0 } else { 1 }),
                "targets": comment_places(&targets),
                "resolved": c.resolved,
                "agent_reply": c.agent_reply,
            })
        })
        .collect();

    let current_targets = scene.collect_current_target_sections(0.45);
    let active_selection = scene.active_object().map(|obj| {
        let bounds_info =
            obj.mesh
                .selected_faces_bounds_and_normal()
                .map(|(c, n, min_b, max_b)| {
                    json!({
                        "local_centroid": c.to_array(),
                        "local_normal": n.to_array(),
                        "local_bounds_min": min_b.to_array(),
                        "local_bounds_max": max_b.to_array(),
                    })
                });
        json!({
            "object_id": obj.id,
            "object_name": obj.name,
            "selected_faces_count": obj.mesh.selected_faces.len(),
            "total_faces": obj.mesh.faces.len(),
            "pending_anchor": scene.pending_anchor.map(|(oid, wp, lp, wn)| json!({
                "object_id": oid,
                "world_point": wp.to_array(),
                "local_point": lp.to_array(),
                "world_normal": wn.to_array(),
            })),
            "selected_section_bounds": bounds_info,
            "selected_sections_count": current_targets.len(),
            "selected_sections": places_for_agent(&current_targets, "Too many to list. query_geometry lists the selected faces"),
        })
    });

    let view = describe_view(camera, shading, show_wireframe, show_grid);
    let mut info = json!({
        "mode": scene.mode.label(),
        "selected_object_index": scene.selected_object,
        "object_count": scene.objects.len(),
        "weight": crate::agent_tools::weight_report(scene, None),
        "objects": objects,
        "unresolved_comments_count": unresolved_comments.len(),
        "unresolved_comments": unresolved_comments,
        "active_selection": active_selection,
        "project_name": scene.project_name,
        // Every size and place here is in metres, whatever the user reads in the window.
        "units": "m",
        "display_units": scene.units,
        "project_path": scene.project_path,
        "revision_count": scene.revisions.len(),
        "camera": view["camera"],
        "viewport": view["viewport"],
    });
    if brief {
        info["objects_note"] = json!(format!(
            "Only the main facts, for {} parts. Pass group or up to {DETAILED_PARTS} object_ids for transforms, materials and the rest",
            parts.len()
        ));
    }
    if next < parts.len() {
        info["objects_left_out"] = json!(format!("{} more. Pass offset {next} to go on, or a group", parts.len() - next));
    }
    if parts.len() > LISTED_PARTS && offset == 0 {
        let (groups, left_out) = sum_up_groups(scene, parts);
        info["groups"] = json!(groups);
        if left_out > 0 {
            info["groups_left_out"] = json!(format!("{left_out} more. Their parts are listed with the next offsets"));
        }
    }
    info
}

/// The camera and how the viewport draws.
fn describe_view(camera: &OrbitCamera, shading: ViewportShading, show_wireframe: bool, show_grid: bool) -> Value {
    json!({
        "camera": {
            "target": camera.target.to_array(),
            "distance": camera.distance,
            "yaw_deg": camera.yaw.to_degrees(),
            "pitch_deg": camera.pitch.to_degrees(),
            "orthographic": camera.orthographic,
        },
        "viewport": {
            "shading": format!("{shading:?}"),
            "wireframe_overlay": show_wireframe,
            "show_grid": show_grid,
        }
    })
}

pub fn is_export(tool: &str) -> bool {
    matches!(tool, "export_model" | "library_export")
}

/// Tools that write, move, or delete external files on disk (exports and mutating library tools).
/// They cannot safely run concurrently with another background operation or be cancelled mid-write.
pub fn writes_external_files(tool: &str) -> bool {
    is_export(tool) || crate::library::DISK_WRITES.contains(&tool)
}

pub fn allowed_during_operation(tool: &str) -> bool {
    (is_read_only(tool) && !writes_external_files(tool))
        || matches!(
            tool,
            "update_comment" | "reattach_comment" | "delete_comment" | "save_project"
        )
}

pub fn is_geometry_tool(tool: &str) -> bool {
    matches!(
        tool,
        "clear_scene"
            | "add_primitive"
            | "transform_object"
            | "set_material"
            | "texture_and_bake"
            | "duplicate_object"
            | "delete_object"
            | "edit_mesh"
            | "sculpt_stroke"
            | "voxel_brush"
            | "voxel_remesh"
            | "import_model"
            | "mirror_object"
            | "array_object"
            | "add_lathe"
            | "add_sweep"
            | "boolean"
    ) || crate::agent_tools::GEOMETRY.contains(&tool)
        || crate::library::GEOMETRY.contains(&tool)
}

/// Whether this command, or one in this batch, does something in the scene that the user should see.
/// Answers to comments and library commands do not.
pub fn works_on_scene(req: &IpcRequest) -> bool {
    let works = |tool: &str| is_geometry_tool(tool) || matches!(tool, "begin_revision" | "finish_revision" | "set_lighting");
    match req.args["commands"].as_array() {
        Some(commands) if req.tool == "batch" => commands.iter().any(|c| c["tool"].as_str().is_some_and(works)),
        _ => works(&req.tool),
    }
}

/// Clear per-project UI state (hover, clipping, measurements, comment focus, screenshots)
/// when a different project replaces the scene.
pub(crate) fn reset_project_ui(ui_state: &mut UiState) {
    ui_state.toast = None;
    ui_state.agent.forget_comments();
    ui_state.frame_changes = None;
    ui_state.hover_preview_faces.clear();
    ui_state.hover_preview_obj_id = None;
    ui_state.hover_preview_seed_face = None;
    ui_state.volume_dragging = false;
    ui_state.volume_drag_changed = false;
    ui_state.clip_enabled = false;
    ui_state.measure_active = false;
    ui_state.measure_points.clear();
    ui_state.screenshot_cache.clear();
    ui_state.focus_comment = None;
    ui_state.feedback = Default::default();
    ui_state.review_tab = 0;
    ui_state.library.leave_launch();
    ui_state.focus_composer = false;
    ui_state.comment_draft.clear();
    ui_state.constraint_draft.clear();
    ui_state.draft_attachments.clear();
    ui_state.attach_path = None;
    ui_state.request_changes_for = None;
    ui_state.request_notes.clear();
    ui_state.lightbox = None;
}

pub fn is_read_only(tool: &str) -> bool {
    matches!(
        tool,
        "get_scene_info"
            | "get_comments"
            | "get_revisions"
            | "capture_viewport"
            | "capture_studio"
            | "get_feedback_state"
            | "export_model"
            | "wait_for_feedback"
            | "list_projects"
            | "report_progress"
    ) || crate::agent_tools::READ_ONLY.contains(&tool)
        || crate::library::READ_ONLY.contains(&tool)
}

/// Changes the material and painted colours of a part as `set_material` asks.
pub(crate) fn change_look(obj: &mut crate::scene::SceneObject, args: &Value) -> Result<(), String> {
    if !args["color"].is_null() {
        obj.color = parse_color(&args["color"], obj.color);
    }
    if let Some(r) = args.get("roughness").and_then(|v| v.as_f64()) {
        obj.roughness = (r as f32).clamp(0.05, 1.0);
    }
    if let Some(m) = args.get("metallic").and_then(|v| v.as_f64()) {
        obj.metallic = (m as f32).clamp(0.0, 1.0);
    }
    if let Some(flat) = args.get("flat_shading").and_then(|v| v.as_bool()) {
        obj.flat_shading = flat;
    }
    if let Some(angle) = args.get("sharp_angle_deg").and_then(|v| v.as_f64()) {
        obj.sharp_angle = (angle as f32).clamp(0.0, 180.0);
    }
    if let Some(pat_str) = args.get("pattern").and_then(|v| v.as_str()) {
        obj.pattern = ProceduralPattern::parse(pat_str)?;
    }
    if !args["secondary_color"].is_null() {
        obj.secondary_color = parse_color(&args["secondary_color"], obj.secondary_color);
    }
    if let Some(scale) = args.get("texture_scale").and_then(|v| v.as_f64()) {
        obj.texture_scale = (scale as f32).clamp(0.1, 30.0);
    }
    if !args["emission_color"].is_null() {
        obj.emission_color = parse_color(&args["emission_color"], obj.emission_color);
    }
    if let Some(em_s) = args.get("emission_strength").and_then(|v| v.as_f64()) {
        obj.emission_strength = (em_s as f32).clamp(0.0, 5.0);
    }

    let model = obj.transform.matrix();
    if args["reset_vertex_colors"].as_bool().unwrap_or(false) {
        obj.mesh.reset_vertex_colors([1.0; 3]);
    }

    if args
        .get("bake_ao")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        let ao_s = args
            .get("ao_strength")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.55) as f32;
        let wear_s = args
            .get("wear_strength")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.45) as f32;
        // These multiply the part's colour, so they may be above 1.
        let tint = |key: &str, default: [f32; 3]| {
            parse_vec3(&args[key], default.into()).clamp(Vec3::ZERO, Vec3::splat(4.0)).to_array()
        };
        let crevice = tint("crevice_color", [0.16, 0.16, 0.20]);
        let wear = tint("wear_color", [1.32, 1.28, 1.22]);
        obj.mesh.bake_ao_and_curvature(model, ao_s, wear_s, crevice, wear);
    }

    let end = |key: &str| (!args[key].is_null()).then(|| obj.vertex_color(parse_color(&args[key], [1.0; 3])));
    let (bottom, top, coat) = (end("bottom_color"), end("top_color"), end("top_coat_color"));
    let number = |key: &str, default: f32| args[key].as_f64().map_or(default, |v| v as f32);
    if bottom.is_some() || top.is_some() {
        obj.mesh.paint_gradient(model, bottom, top, number("gradient_blend", 0.35));
    }
    if let Some(coat) = coat {
        let (threshold, strength) = (number("top_coat_threshold", 0.45), number("top_coat_strength", 0.65));
        obj.mesh.paint_top_coat(model, obj.sharp_angle, coat, threshold, strength);
    }

    obj.mesh.bump_version();
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub fn execute_ipc_command(
    req: &IpcRequest,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    history: &mut UndoHistory,
    ui_state: &mut UiState,
    shading: &mut ViewportShading,
    show_wireframe: &mut bool,
    show_grid: &mut bool,
) -> IpcResponse {
    // `null` counts as left out (see `tool_check`). Without this a tool that only looks whether an
    // argument is there would take one.
    let without_nulls;
    let req = match req.args.as_object() {
        Some(args) if args.values().any(Value::is_null) => {
            let given = args.iter().filter(|(_, v)| !v.is_null());
            without_nulls = IpcRequest {
                tool: req.tool.clone(),
                args: given.map(|(k, v)| (k.clone(), v.clone())).collect::<serde_json::Map<_, _>>().into(),
            };
            &without_nulls
        }
        _ => req,
    };
    scene.library.sync();
    // A failed edit leaves the parts and the undo steps as they were, also when it fails halfway. A save
    // that fails has not made the project another asset.
    let undone_on_error = is_geometry_tool(&req.tool) || ["batch", "save_project"].contains(&req.tool.as_str());
    if !is_read_only(&req.tool) {
        crate::links::look(scene);
    }
    let before = (!is_read_only(&req.tool)).then(|| (scene.clone(), history.clone()));
    let view_before = (req.tool == "batch")
        .then(|| (camera.clone(), *shading, *show_wireframe, *show_grid));
    // A mistake in one tool must not close the window or end the connection to the agent.
    let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        match crate::tool_check::check(&req.tool, &req.args, scene) {
            Ok(()) => dispatch(
                req,
                scene,
                camera,
                history,
                ui_state,
                shading,
                show_wireframe,
                show_grid,
            ),
            Err(e) => IpcResponse::error(e),
        }
    }));
    let crashed = answer.is_err();
    // The files a batch gave to projects that had none, which go when it is taken back.
    let created: Vec<String> = answer.iter().filter(|_| req.tool == "batch").flat_map(|r| created_files(&r.data)).collect();
    let added: Vec<String> = answer.iter().filter(|_| req.tool == "batch").flat_map(|r| added_projects(&r.data)).collect();
    let mut response = answer.unwrap_or_else(|_| {
        IpcResponse::error(format!(
            "{} stopped because of an error in the app, and nothing was changed. Try it with other values",
            req.tool
        ))
    });
    if let Some((mut scene_before, history_before)) = before {
        // A command that set the anchor itself has put it in the right place already.
        let kept = scene.pending_anchor == scene_before.pending_anchor;
        let done = if response.ok { crate::links::settle(scene) } else { Default::default() };
        let mut notes = done.notes;
        if let Some(skewed) = done.skewed {
            if undone_on_error {
                response = IpcResponse::error(format!("{skewed}. Scale all three axes by the same factor, or detach it first (set_parent without parent_id)"));
            } else {
                notes.push(skewed);
            }
        }
        if response.ok && !done.moved.is_empty() {
            if response.data.is_null() {
                response.data = json!({});
            }
            response.data["also_moved"] = match done.moved.len() {
                0..=50 => json!(done.moved),
                many => json!(format!("{many} parts that move with them")),
            };
        }
        if !notes.is_empty() {
            if response.data.is_null() {
                response.data = json!({});
            }
            let mut warnings = response.data["warnings"].as_array().cloned().unwrap_or_default();
            warnings.extend(notes.into_iter().map(Value::from));
            response.data["warnings"] = warnings.into();
        }
        scene.carry_anchor(if kept { &scene_before.objects } else { &[] });
        if response.ok
            && undone_on_error
            && let Err(e) = check_changed_parts(scene, &scene_before)
        {
            response = IpcResponse::error(e);
        }
        if !response.ok && (undone_on_error || crashed) {
            *scene = scene_before;
            *history = history_before;
            created.iter().for_each(|path| crate::project::take_back_file(path));
            added.iter().for_each(|asset| crate::library::take_back_asset(asset));
            if let Some((cam, sh, wf, gr)) = view_before {
                *camera = cam;
                *shading = sh;
                *show_wireframe = wf;
                *show_grid = gr;
            }
        } else if req.tool == "batch" {
            let done = response.data["results"].as_array().into_iter().flatten().filter(|r| r["ok"] == true).count();
            // Joining the steps replaces the open/new project snapshot with the start
            // of the batch. Keep the view that belonged to that scene as well.
            if scene.project_generation != scene_before.project_generation {
                scene_before.last_camera = view_before.map(|(cam, ..)| cam);
            }
            history.join_since(history_before, format!("Batch of {done} commands"), &scene_before);
        }
    }
    if !is_read_only(&req.tool) {
        // Some commands replace meshes or edit them without bumping their versions.
        ui_state.target_sections = None;
        if response.ok {
            ui_state.scene_dirty_for_disk = true;
            ui_state.last_error = None;
        }
    }
    if !response.ok {
        ui_state.last_error = Some(response.message.clone());
    }
    response
}

/// Puts the project that is being saved in the library too. Returns what to say about both, and what the
/// answer says about the library. Nothing that goes wrong there keeps the project from being saved.
fn keep_in_library(scene: &mut Scene, asset: Option<&str>, ui_state: &mut UiState) -> (String, Value) {
    use crate::library::{self, Keep, Kept};
    let keep = match asset {
        Some("none") => return ("Project saved".into(), json!({ "status": "left alone" })),
        Some("new") => Keep::New,
        Some(asset) => Keep::As(asset),
        None => Keep::Save,
    };
    let kept = library::keep_project(&library::root(), scene, keep);
    ui_state.library.scanned = None;
    let kept = match kept {
        Ok(kept) => kept,
        Err(e) => {
            let said = format!("Project saved, but not in the library: {e}");
            ui_state.last_error = Some(said.clone());
            return (said, json!({ "status": "failed", "error": e }));
        }
    };
    if let Some(info) = kept.without_picture()
        && let Ok(picture) = library::render_project_thumbnail(info, scene)
    {
        ui_state.forget_picture(&picture);
    }
    let about = |status: &str, info: &library::AssetInfo| {
        json!({ "status": status, "asset": info.reference(), "collections": info.collections })
    };
    match &kept {
        Kept::Nothing => ("Project saved".into(), json!({ "status": "nothing to add" })),
        Kept::Same(info) => (format!("Project saved. Already current in the library · {}", info.destination()), about("unchanged", info)),
        Kept::Updated(info) => (format!("Project saved and updated in the library · {}", info.destination()), about("updated", info)),
        Kept::Added(info) => {
            let place = match info.collections.first() {
                Some(place) => format!("Project saved, and added to {} in the library", place.replace('/', " › ")),
                None => "Project saved, and added to the library. It is not in a collection yet".into(),
            };
            (place, about("added", info))
        }
        Kept::Which(assets) => (
            format!(
                "Project saved. The library already has '{}', which was not changed. Say which asset the project is",
                assets[0].name
            ),
            json!({
                "status": "which asset",
                "candidates": assets.iter().map(|a| about("", a)["asset"].clone()).collect::<Vec<_>>(),
                "next": "Call save_project again with library_asset: one of the candidates to replace it, or \"new\" to add one more.",
            }),
        ),
    }
}

/// The assets that projects in a batch were added to the library as.
fn added_projects(batch: &Value) -> Vec<String> {
    let results = batch["results"].as_array().into_iter().flatten().map(|r| &r["data"]["library"]);
    results.filter(|l| l["status"] == "added").filter_map(|l| l["asset"].as_str().map(String::from)).collect()
}

/// The new project files among the results of a batch.
fn created_files(batch: &Value) -> Vec<String> {
    let results = batch["results"].as_array().into_iter().flatten().filter(|r| r["data"]["created"] == true);
    results.filter_map(|r| r["data"]["path"].as_str().map(String::from)).collect()
}

/// Refuses a result that could be saved but not opened again. Parts whose geometry is still the
/// one in `before` are only checked for their placement, so this stays cheap in long batches.
fn check_changed_parts(scene: &Scene, before: &Scene) -> Result<(), String> {
    scene.objects.iter().try_for_each(|o| o.check_placement())?;
    let known: std::collections::HashMap<_, _> =
        before.objects.iter().map(|o| (o.id, o.mesh.geometry_stamp())).collect();
    let changed = |o: &&crate::scene::SceneObject| known.get(&o.id) != Some(&o.mesh.geometry_stamp());
    let mut edited = Scene::empty();
    edited.objects = scene.objects.iter().filter(changed).cloned().collect();
    edited.validate()
}

/// The `shading`, `wireframe_overlay` and `show_grid` arguments, or what is set now.
fn view_args(
    args: &Value,
    shading: ViewportShading,
    wireframe: bool,
    grid: bool,
) -> Result<(ViewportShading, bool, bool), String> {
    let shading = match args["shading"].as_str().map(|s| s.trim().to_lowercase()).as_deref() {
        None => shading,
        Some("lit" | "studio") => ViewportShading::StudioLit,
        Some("clay" | "sculpt") => ViewportShading::SculptClay,
        Some("wire" | "wireframe") => ViewportShading::WireframeOnly,
        Some(other) => return Err(format!("Unknown shading '{other}'. Use lit, clay or wireframe.")),
    };
    Ok((
        shading,
        args["wireframe_overlay"].as_bool().unwrap_or(wireframe),
        args["show_grid"].as_bool().unwrap_or(grid),
    ))
}

/// Executes an MCP tool command against the scene and state.
#[allow(clippy::too_many_arguments)]
fn dispatch(
    req: &IpcRequest,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    history: &mut UndoHistory,
    ui_state: &mut UiState,
    shading: &mut ViewportShading,
    show_wireframe: &mut bool,
    show_grid: &mut bool,
) -> IpcResponse {
    let args = &req.args;
    if let Some(response) = crate::library_feedback::dispatch(req, scene) {
        return response;
    }
    if scene
        .revisions
        .iter()
        .any(|r| r.status == crate::review::RevisionStatus::ReadyForReview)
        && (is_geometry_tool(&req.tool)
            || matches!(
                req.tool.as_str(),
                "undo" | "redo" | "open_project" | "new_project"
            ))
    {
        return IpcResponse::error(
            "Accept or revert the pending revision before changing geometry",
        );
    }
    if scene.preview_revision.is_some()
        && (!is_read_only(&req.tool) || req.tool == "export_model")
        && !matches!(
            req.tool.as_str(),
            "accept_revision"
                | "revert_revision"
                | "request_changes"
                | "cancel_revision"
                | "preview_revision"
        )
    {
        return IpcResponse::error("Return to the live scene before editing");
    }
    if scene
        .revisions
        .iter()
        .any(|r| r.status == crate::review::RevisionStatus::InProgress)
        && matches!(
            req.tool.as_str(),
            "undo" | "redo" | "open_project" | "new_project"
        )
    {
        return IpcResponse::error("Finish or cancel the active revision first");
    }

    match req.tool.as_str() {
        #[cfg(test)]
        "crash_halfway" => {
            history.record("Crash", scene);
            scene.objects.clear();
            scene.comments.clear();
            panic!("a tool with a mistake in it");
        }
        "save_project" => {
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(String::from)
                .or_else(|| scene.project_path.clone());
            let created = path.is_none();
            let path = match path {
                Some(path) if path.trim().is_empty() => return IpcResponse::error("Choose a project file path"),
                Some(path) => match crate::project::absolute_path(&path) {
                    Ok(path) => Some(path),
                    Err(e) => return IpcResponse::error(e),
                },
                None => None,
            };
            match args["collection"].as_str().map(crate::library::clean_collection_path) {
                Some(Ok(place)) => scene.library_place = Some(place),
                Some(Err(e)) => return IpcResponse::error(e),
                None => {}
            }
            if let Some(path) = &path {
                let file = crate::project::project_name(Path::new(path));
                if crate::library::is_untitled(&scene.project_name) && !file.is_empty() {
                    scene.project_name = file;
                }
                // Saved as another file it is another project, so it does not replace the asset of this one.
                if scene.project_path.as_deref().is_some_and(|old| !crate::project::same_project(old, path)) {
                    crate::library::untie_project(scene);
                }
            }
            // First, so that the file says which asset the project is.
            let (said, library) = keep_in_library(scene, args["library_asset"].as_str(), ui_state);
            let saved = match path {
                None => crate::project::create_file(scene, camera),
                Some(path) => {
                    // The projects folder is only made when the first project goes there.
                    let projects = crate::project::projects_dir();
                    if Path::new(&path).parent() == Some(&projects) {
                        let _ = std::fs::create_dir_all(&projects);
                    }
                    scene.project_path = Some(path.clone());
                    crate::project::save(Path::new(&path), scene, camera).map(|()| path)
                }
            };
            match saved {
                Ok(path) => {
                    crate::project::remember_recent(&crate::project::projects_dir(), &path);
                    if args["thumbnail"].as_bool().unwrap_or(false) {
                        let _ = crate::project::render_thumbnail(scene, camera, Path::new(&path));
                    }
                    ui_state.status_message = said.clone();
                    IpcResponse::success(said, json!({"path": path, "created": created, "library": library}))
                }
                Err(e) => {
                    if library["status"] == "added" {
                        crate::library::take_back_asset(library["asset"].as_str().unwrap_or_default());
                    }
                    IpcResponse::error(e)
                }
            }
        }
        "open_project" => {
            let Some(path) = args.get("path").and_then(|v| v.as_str()) else {
                return IpcResponse::error("Missing project path");
            };
            let path = match crate::project::absolute_path(path) {
                Ok(p) => p,
                Err(e) => return IpcResponse::error(e),
            };
            let source = if args
                .get("recover")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                crate::project::autosave_path(Path::new(&path))
            } else {
                Path::new(&path).to_path_buf()
            };
            if args["save_current"].as_bool().unwrap_or(false)
                && !args["recover"].as_bool().unwrap_or(false)
                && scene
                    .project_path
                    .as_deref()
                    .is_some_and(|current| crate::project::same_project(current, &path))
            {
                return IpcResponse::success("That project is already open", json!({"path":path}));
            }
            match crate::project::load(&source) {
                Ok(mut project) => {
                    if args["save_current"].as_bool().unwrap_or(false) {
                        // Leaving a project from the GUI keeps it: nothing to confirm or lose.
                        let thumbnail = args["thumbnail"].as_bool().unwrap_or(false);
                        if let Err(e) = crate::project::save_before_switching(scene, camera, thumbnail) {
                            return IpcResponse::error(format!("Could not save the current project first: {e}"));
                        }
                    }
                    crate::project::remember_recent(&crate::project::projects_dir(), &path);
                    scene.last_camera = Some(camera.clone());
                    history.record("Open project", scene);
                    project.scene.project_path = Some(path.clone());
                    project.scene.project_generation = scene.project_generation + 1;
                    *scene = project.scene;
                    *camera = project.camera;
                    reset_project_ui(ui_state);
                    ui_state.status_message = format!("Opened {path}");
                    IpcResponse::success("Project opened", json!({"path":path}))
                }
                Err(e) => IpcResponse::error(e),
            }
        }
        "new_project" => {
            let asset = match &args["asset"] {
                Value::Null => None,
                Value::String(reference) => {
                    match crate::library::open_asset(&crate::library::root(), reference) {
                        Ok((_, asset)) => Some(asset),
                        Err(e) => return IpcResponse::error(e),
                    }
                }
                _ => return IpcResponse::error("asset must be a library asset reference"),
            };
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .or_else(|| asset.as_ref().map(|asset| asset.name.as_str()))
                .unwrap_or_default();
            let place = match args["collection"].as_str().map(crate::library::clean_collection_path).transpose() {
                Ok(place) => place,
                Err(e) => return IpcResponse::error(e),
            };
            let save = args["save"].as_bool().unwrap_or(false);
            let filename = if save {
                match crate::project::clean_project_name(name) {
                    Ok(name) => Some(name),
                    Err(e) => return IpcResponse::error(e),
                }
            } else {
                None
            };
            if args["save_current"].as_bool().unwrap_or(false) {
                let thumbnail = args["thumbnail"].as_bool().unwrap_or(false);
                if let Err(e) = crate::project::save_before_switching(scene, camera, thumbnail) {
                    return IpcResponse::error(format!("Could not save the current project first: {e}"));
                }
            }
            let mut next = scene.new_project(name);
            next.library_place = place;
            let mut next_camera = OrbitCamera {
                aspect: camera.aspect,
                ..OrbitCamera::default()
            };
            if let Some(asset) = asset {
                crate::library::insert_asset(&mut next, &asset, Vec3::ZERO, 0.0, 1.0);
                next.library_asset = Some(asset.id).filter(|id| !id.is_empty());
                crate::ui::frame_all(&next, &mut next_camera);
            }
            if let Some(filename) = filename {
                match crate::project::create_project(
                    &crate::project::projects_dir(),
                    &filename,
                    &next,
                    &next_camera,
                ) {
                    Ok(path) => next.project_path = Some(path),
                    Err(e) => return IpcResponse::error(format!("Could not create the new project: {e}")),
                }
            }
            scene.last_camera = Some(camera.clone());
            history.record("New project", scene);
            let previous = std::mem::replace(scene, next);
            *camera = next_camera;
            reset_project_ui(ui_state);
            ui_state.status_message = format!("Started {}", scene.project_name);
            IpcResponse::success(
                if save {
                    "Started a new project in the projects folder. Undo restores the previous one."
                } else {
                    "Started a new, unsaved project. Undo restores the previous one."
                },
                json!({
                    "project_name": scene.project_name,
                    "project_path": scene.project_path,
                    "previous_project_name": previous.project_name,
                    "previous_project_path": previous.project_path,
                }),
            )
        }
        "begin_revision" => {
            let label = args
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("Agent revision")
                .to_string();
            let before = scene.clone();
            let ids = |key: &str| args.get(key).and_then(|v| v.as_array()).into_iter().flatten().filter_map(|v| v.as_u64());
            let comments = args.get("comment_id").and_then(|v| v.as_u64()).into_iter().chain(ids("comment_ids"));
            match scene.begin_revision(label, comments) {
                Ok(id) => {
                    history.record("Agent revision", &before);
                    IpcResponse::success("Revision started", json!({"revision_id":id}))
                }
                Err(e) => IpcResponse::error(e),
            }
        }
        "finish_revision" => {
            let id = match open_revision(scene, args) {
                Ok(id) => id,
                Err(e) => return IpcResponse::error(e),
            };
            let screenshots = args
                .get("screenshots")
                .and_then(|v| v.as_array())
                .map(|v| {
                    v.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            let mut replies = Vec::new();
            for r in args.get("replies").and_then(|v| v.as_array()).into_iter().flatten() {
                match (r["comment_id"].as_u64(), r["text"].as_str()) {
                    (Some(id), Some(text)) => replies.push((id, text.to_string())),
                    _ => return IpcResponse::error("Each of `replies` needs a `comment_id` and a `text`"),
                }
            }
            match scene.finish_revision_with(
                id,
                args.get("summary")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .into(),
                screenshots,
                replies,
            ) {
                Ok(()) => {
                    // Say so when the finished model is heavy for a game, while it is cheap to fix.
                    let weight = crate::agent_tools::weight_report(scene, None);
                    let warnings: Vec<String> = weight["warnings"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|w| w.as_str().map(String::from))
                        .collect();
                    let message = if warnings.is_empty() {
                        "Ready for review".to_string()
                    } else {
                        format!("Ready for review. Weight warning: {}", warnings.join(" "))
                    };
                    IpcResponse::success(message, json!({"revision_id":id, "weight": weight}))
                }
                Err(e) => IpcResponse::error(e),
            }
        }
        "accept_revision" | "revert_revision" | "cancel_revision" => {
            // A verdict always names its revision: `tool_check` asks for it.
            let id = match open_revision(scene, args) {
                Ok(id) => id,
                Err(e) => return IpcResponse::error(e),
            };
            if let Some(r) = scene.revisions.iter().find(|r| r.id == id) {
                if req.tool == "cancel_revision" && r.status == crate::review::RevisionStatus::ReadyForReview {
                    return IpcResponse::error(
                        "Only an in-progress revision can be cancelled; use revert_revision for a finished one",
                    );
                }
                if req.tool == "revert_revision" && r.status == crate::review::RevisionStatus::InProgress {
                    return IpcResponse::error(
                        "Finish the revision before reverting it, or use cancel_revision",
                    );
                }
            }
            let before = scene.clone();
            match scene.review_revision(id, req.tool == "accept_revision") {
                Ok(()) => {
                    ui_state.request_changes_for = None;
                    ui_state.request_notes.clear();
                    let r = scene.revisions.iter().find(|r| r.id == id).unwrap();
                    let (label, answered) = (r.label.clone(), r.comment_ids().collect::<Vec<_>>());
                    // The user threw it away without a word: leave that in the threads, so the
                    // agent sees what became of its work.
                    let by_user = args.get("author").and_then(|v| v.as_str()).is_some_and(crate::scene::is_user);
                    if req.tool == "revert_revision" && by_user {
                        for c in scene.comments.iter_mut().filter(|c| answered.contains(&c.id)) {
                            c.replies.push(crate::scene::CommentReply::new("You", format!("Reverted revision #{id:02} without notes.")));
                        }
                    }
                    if req.tool != "accept_revision" {
                        history.record("Revert revision", &before);
                    }
                    // An agent that waits for the verdict can go on with the next comment.
                    if req.tool != "cancel_revision" {
                        scene.wake_agent();
                    }
                    let done = match req.tool.as_str() {
                        "accept_revision" => "Accepted",
                        "revert_revision" => "Reverted",
                        _ => "Cancelled",
                    };
                    IpcResponse::success(format!("{done} “{label}”"), json!({"revision_id":id}))
                }
                Err(e) => IpcResponse::error(e),
            }
        }
        "preview_revision" => {
            if args.get("live").and_then(|v| v.as_bool()).unwrap_or(false) {
                scene.preview_revision = None;
            } else {
                let Some(id) = args["revision_id"].as_u64() else {
                    return IpcResponse::error("preview_revision needs `revision_id`, or live=true to go back to the scene");
                };
                let Some(revision) = scene.revisions.iter().find(|r| r.id == id) else {
                    return IpcResponse::error(crate::review::no_revision(id));
                };
                if !revision.can_compare() {
                    return IpcResponse::error(
                        "That revision's geometry was dropped to keep the project small; only its summary remains",
                    );
                }
                scene.preview_revision = Some((
                    id,
                    args.get("before").and_then(|v| v.as_bool()).unwrap_or(true),
                ));
            }
            IpcResponse::success("Updated comparison", json!({}))
        }
        "get_revisions" => {
            let revisions: Vec<_> = scene.revisions.iter().map(|r| json!({"id":r.id,"label":r.label,"comment_id":r.comment_id,"comment_ids":r.comment_ids().collect::<Vec<_>>(),"status":r.status,"summary":r.summary,"screenshots":r.screenshots,"changed_objects":scene.changed_objects(r.id)})).collect();
            IpcResponse::success("Revision history", json!({"revisions":revisions}))
        }
        // `AgentActivity` shows it; here it is only checked.
        "report_progress" => {
            if args["text"].as_str().is_none_or(|t| t.trim().is_empty()) {
                return IpcResponse::error("Say in `text` what you are doing now");
            }
            if let Some(id) = args["comment_id"].as_u64()
                && scene.comment(id).is_none()
            {
                return IpcResponse::error(format!("There is no comment {id}"));
            }
            match (args["step"].as_u64(), args["steps"].as_u64()) {
                (None, None) => {}
                (Some(step), Some(steps)) if (1..=steps).contains(&step) => {}
                _ => return IpcResponse::error("`step` counts from 1 up to `steps`; give both or neither"),
            }
            IpcResponse::success("Shown to the user if the window is open", json!({}))
        }
        "update_comment" => {
            let id = args.get("comment_id").and_then(|v| v.as_u64()).unwrap_or(0);
            if args.get("status").is_some() && scene.pending_revision_for(id).is_some() {
                return IpcResponse::error(
                    "Use the linked revision to update this comment's review status",
                );
            }
            let author = args.get("author").and_then(|v| v.as_str()).unwrap_or("Agent");
            let reply = args.get("reply").and_then(|v| v.as_str()).filter(|t| !t.trim().is_empty());
            if let Some(status) = args.get("status") {
                let Ok(status) =
                    serde_json::from_value::<crate::scene::CommentStatus>(status.clone())
                else {
                    return IpcResponse::error("Invalid comment status");
                };
                if let Err(e) = scene.set_comment_status(id, status) {
                    return IpcResponse::error(e);
                }
                // The user reopened it; a reply wakes the agent by itself. Drafts stay private.
                let is_draft = scene.comments.iter().find(|c| c.id == id).is_some_and(|c| c.draft);
                if !is_draft
                    && status == crate::scene::CommentStatus::Open
                    && crate::scene::is_user(author)
                    && reply.is_none()
                {
                    scene.wake_agent();
                }
            }
            if let Some(Err(e)) = reply.map(|text| scene.add_reply(id, author, text)) {
                return IpcResponse::error(e);
            }
            let Some(c) = scene.comments.iter().find(|c| c.id == id) else {
                return IpcResponse::error("Comment not found");
            };
            IpcResponse::success("Comment updated", json!({"comment":c}))
        }
        "delete_comment" => {
            let id = args.get("comment_id").and_then(|v| v.as_u64()).unwrap_or(0);
            if scene.pending_revision_for(id).is_some() {
                return IpcResponse::error(
                    "Review the linked revision before deleting its comment",
                );
            }
            if !scene.comments.iter().any(|c| c.id == id) {
                return IpcResponse::error("Comment not found");
            }
            scene.comments.retain(|c| c.id != id);
            if scene.active_comment_id == Some(id) {
                scene.active_comment_id = None;
            }
            IpcResponse::success(format!("Deleted comment #{id:02}"), json!({}))
        }
        "reattach_comment" => {
            let id = args.get("comment_id").and_then(|v| v.as_u64()).unwrap_or(0);
            match scene.reattach_comment(id, ui_state.selection_radius) {
                Ok(()) => IpcResponse::success("Comment reattached", json!({})),
                Err(e) => IpcResponse::error(e),
            }
        }

        "get_scene_info" => {
            let parts = if crate::groups::given(args) {
                match crate::groups::check(scene, args).and_then(|()| crate::groups::parts(scene, args)) {
                    Ok(parts) => parts,
                    Err(e) => return IpcResponse::error(e),
                }
            } else {
                (0..scene.objects.len()).collect()
            };
            let offset = args["offset"].as_u64().unwrap_or(0) as usize;
            let info = summarize_scene(scene, &parts, offset, camera, *shading, *show_wireframe, *show_grid);
            IpcResponse::success("Retrieved scene info", info)
        }

        "clear_scene" => {
            history.record("MCP: Clear Scene", scene);
            scene.objects.clear();
            scene.selected_object = None;
            scene.library_asset = None;
            ui_state.status_message = "Cleared the scene".to_string();
            IpcResponse::success("Cleared all objects from scene", json!({}))
        }

        "add_primitive" => {
            let shape = args
                .get("shape")
                .and_then(|v| v.as_str())
                .unwrap_or("cube")
                .to_lowercase();
            let color = parse_color(&args["color"], [0.78, 0.80, 0.85]);
            let pos = parse_vec3(&args["position"], Vec3::ZERO);
            let rot = parse_vec3(&args["rotation_deg"], Vec3::ZERO);
            let scale = parse_vec3(&args["scale"], Vec3::ONE);
            let voxels = matches!(shape.as_str(), "voxel_sphere" | "voxel");
            let mesh = match crate::generators::primitive(args) {
                Ok(mesh) => mesh,
                Err(_) if voxels => Mesh::default(),
                Err(e) => return IpcResponse::error(e),
            };
            history.record(format!("MCP: Add {shape}"), scene);

            let named = args["name"].as_str();
            let idx = if voxels {
                let number = |key: &str, default: f32| args[key].as_f64().map_or(default, |v| v as f32);
                let radius = number("radius", number("size", 1.8) * 0.55);
                let res = args["subdivisions"].as_u64().unwrap_or(16).clamp(12, 64) as usize;
                // Room around the ball, whatever its size.
                let grid = VoxelGrid::new_sphere(res, radius * 2.525, radius);
                scene.add_voxel_object(named.unwrap_or("Voxel Clay"), grid, color)
            } else {
                let name = match shape.as_str() {
                    "sphere" | "uv_sphere" => "Sphere",
                    "cylinder" => "Cylinder",
                    "plane" | "grid" => "Plane",
                    "torus" => "Torus",
                    _ => "Cube",
                };
                scene.add_mesh_object(named.unwrap_or(name), mesh, color)
            };

            if args["name"].is_null() {
                scene.make_name_free(idx);
            }
            if let Some(obj) = scene.objects.get_mut(idx) {
                obj.transform.translation = pos;
                obj.transform.rotation_deg = rot;
                obj.transform.scale = scale;
                let id = obj.id;
                let name = obj.name.clone();
                if !voxels {
                    crate::parametric::remember(scene, idx, "primitive", args);
                }
                ui_state.status_message = format!("Added '{name}'");
                IpcResponse::success(
                    format!("Added {shape} '{name}' with object_id={id}"),
                    json!({ "object_id": id, "index": idx, "name": name }),
                )
            } else {
                IpcResponse::error("Failed to create object")
            }
        }

        "mirror_object" => {
            let Some(idx) = resolve_object_index(scene, args) else {
                return IpcResponse::error("No matching or active object found");
            };
            let axis = match crate::modeling::axis_index(
                args.get("axis").and_then(|v| v.as_str()).unwrap_or("x"),
            ) {
                Ok(a) => a,
                Err(e) => return IpcResponse::error(e),
            };
            let merge = args.get("merge").and_then(|v| v.as_bool()).unwrap_or(true);
            history.record("MCP: Mirror", scene);
            let mut reflection = Vec3::ONE;
            reflection[axis] = -1.0;
            let reflection = glam::Mat4::from_scale(reflection);
            let labels = scene.objects[idx].textures.iter().map(|t| t.moved(reflection)).collect::<Vec<_>>();
            let mut warnings = Vec::new();
            let id = if merge {
                let obj = &mut scene.objects[idx];
                warnings.extend(missing_labels(obj.add_layers(labels)));
                let half = crate::modeling::add_mirrored_half(&mut obj.mesh, axis);
                let plane = ["X", "Y", "Z"][axis];
                if half.added == 0 {
                    warnings.push(format!(
                        "The part is already symmetric across local {plane} = 0, so no faces were added; use merge=false for a separate copy"
                    ));
                } else if half.crossing + half.crowded > 0 {
                    warnings.push(format!(
                        "The two halves do not join cleanly: {} faces reach across local {plane} = 0, and {} edges have more than two faces now. Undo and cut the part there first (boolean subtract), or make one surface of the result with voxel_remesh",
                        half.crossing, half.crowded
                    ));
                }
                obj.voxel_grid = None;
                obj.id
            } else {
                let mirrored = crate::modeling::mirrored(&scene.objects[idx].mesh, axis);
                scene.selected_object = Some(idx);
                let Some(new_idx) = scene.duplicate_selected() else {
                    return IpcResponse::error("Could not copy the object");
                };
                let src = scene.objects[idx].clone();
                let obj = &mut scene.objects[new_idx];
                obj.name = format!("{} (mirror)", src.name);
                obj.transform = src.transform;
                obj.mesh = mirrored;
                obj.textures = labels;
                obj.voxel_grid = None;
                let id = obj.id;
                scene.make_name_free(new_idx);
                id
            };
            let obj = scene.objects.iter().find(|o| o.id == id).unwrap();
            ui_state.status_message = format!("Mirrored '{}'", obj.name);
            IpcResponse::success(
                format!("Mirrored across local {} into '{}'", ["X", "Y", "Z"][axis], obj.name),
                json!({"object_id": id, "name": obj.name, "faces": obj.mesh.faces.len(), "warnings": warnings}),
            )
        }

        "array_object" => {
            let Some(idx) = resolve_object_index(scene, args) else {
                return IpcResponse::error("No matching or active object found");
            };
            let (count, step) = match crate::agent_tools::array_args(args) {
                Ok(array) => array,
                Err(e) => return IpcResponse::error(e),
            };
            let merge = args.get("merge").and_then(|v| v.as_bool()).unwrap_or(false);
            history.record("MCP: Array", scene);
            let mut ids = vec![scene.objects[idx].id];
            let mut inner_walls = 0;
            if merge {
                let obj = &mut scene.objects[idx];
                // As with separate copies, the steps count from the pivot.
                let pivot = obj.transform.pivot;
                let shifted = |mesh: &mut crate::mesh::Mesh, by: Vec3| {
                    if by != Vec3::ZERO {
                        mesh.positions.iter_mut().for_each(|p| *p += by);
                    }
                };
                let mut source = obj.mesh.clone();
                shifted(&mut source, -pivot);
                (obj.mesh, inner_walls) = match crate::agent_tools::merged_array(&source, obj.transform.scale, count, step) {
                    Ok(array) => array,
                    Err(e) => return IpcResponse::error(e),
                };
                shifted(&mut obj.mesh, pivot);
                obj.voxel_grid = None;
            } else {
                // Copies follow the step along the source object's own axes.
                let src = scene.objects[idx].clone();
                let place = glam::Mat4::from_rotation_translation(
                    src.transform.rotation_quat(),
                    src.transform.translation,
                );
                let mut m = glam::Mat4::IDENTITY;
                for _ in 1..count {
                    m = step * m;
                    let (s, r, t) = (place * m).to_scale_rotation_translation();
                    scene.selected_object = Some(idx);
                    let Some(new_idx) = scene.duplicate_selected() else { break };
                    let obj = &mut scene.objects[new_idx];
                    obj.name = src.name.clone();
                    obj.transform.translation = t;
                    obj.transform.scale = src.transform.scale * s;
                    let (x, y, z) = r.to_euler(glam::EulerRot::XYZ);
                    obj.transform.rotation_deg = Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees());
                    ids.push(obj.id);
                    scene.make_name_free(new_idx);
                    if args["instanced"] == true {
                        crate::links::link(scene, idx, new_idx);
                    }
                }
            }
            let labels = &scene.objects[idx].textures;
            let mut warnings = Vec::new();
            if merge && !labels.is_empty() {
                warnings.push("Only the first copy has the texture layers; use merge=false to have them on every copy");
            }
            ui_state.status_message = format!("Arrayed '{}' ×{count}", scene.objects[idx].name);
            let mut data = json!({"object_ids": ids, "merged": merge, "warnings": warnings});
            let mut message = format!("Created an array of {count}");
            if inner_walls > 0 {
                data["inner_walls_removed"] = json!(inner_walls);
                message += &format!(" and left out {inner_walls} walls between copies that touch");
            }
            IpcResponse::success(message, data)
        }

        "add_lathe" | "add_sweep" => {
            let color = parse_color(&args["color"], [0.78, 0.80, 0.85]);
            let make = if req.tool == "add_lathe" { crate::generators::lathe } else { crate::generators::sweep };
            let mesh = match make(args) {
                Ok(m) => m,
                Err(e) => return IpcResponse::error(e),
            };
            history.record(format!("MCP: {}", req.tool), scene);
            let default_name = if req.tool == "add_lathe" { "Lathe" } else { "Sweep" };
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or(default_name);
            let idx = scene.add_mesh_object(name, mesh, color);
            if args["name"].is_null() {
                scene.make_name_free(idx);
            }
            let obj = &mut scene.objects[idx];
            obj.transform.translation = parse_vec3(&args["position"], Vec3::ZERO);
            obj.transform.rotation_deg = parse_vec3(&args["rotation_deg"], Vec3::ZERO);
            crate::parametric::remember(scene, idx, if req.tool == "add_lathe" { "lathe" } else { "sweep" }, args);
            let obj = &scene.objects[idx];
            ui_state.status_message = format!("Added '{}'", obj.name);
            IpcResponse::success(
                format!("Added '{}' (object_id={})", obj.name, obj.id),
                json!({"object_id": obj.id, "name": obj.name, "vertices": obj.mesh.positions.len(), "faces": obj.mesh.faces.len()}),
            )
        }

        "boolean" => {
            let Some(idx) = resolve_object_index(scene, args) else {
                return IpcResponse::error("No matching or active target object");
            };
            let Some(tool_id) = args.get("tool_object_id").and_then(|v| v.as_u64()) else {
                return IpcResponse::error("Missing 'tool_object_id'");
            };
            let Some(tidx) = scene.objects.iter().position(|o| o.id == tool_id) else {
                return IpcResponse::error("Tool object not found");
            };
            if tidx == idx {
                return IpcResponse::error("Pick two different objects");
            }
            let op = match crate::modeling::BooleanOp::parse(
                args.get("operation").and_then(|v| v.as_str()).unwrap_or("subtract"),
            ) {
                Ok(op) => op,
                Err(e) => return IpcResponse::error(e),
            };
            let target = &scene.objects[idx];
            let tool = &scene.objects[tidx];
            let mesh = match crate::modeling::boolean(
                &target.mesh,
                target.transform.matrix(),
                &tool.mesh,
                tool.transform.matrix(),
                op,
                tool.color,
            ) {
                Ok(m) => m,
                Err(e) => return IpcResponse::error(e),
            };
            let to_target = target.transform.inverse_matrix() * tool.transform.matrix();
            let labels = match op {
                crate::modeling::BooleanOp::Union => tool.textures.iter().map(|t| t.moved(to_target)).collect(),
                _ => Vec::new(),
            };
            history.record("MCP: Boolean", scene);
            let target_id = scene.objects[idx].id;
            let obj = &mut scene.objects[idx];
            let warnings: Vec<String> = missing_labels(obj.add_layers(labels)).into_iter().collect();
            obj.mesh = mesh;
            obj.voxel_grid = None;
            if !args.get("keep_tool").and_then(|v| v.as_bool()).unwrap_or(false) {
                crate::links::before_removal(scene, &[scene.objects[tidx].id].into());
                scene.objects.remove(tidx);
            }
            scene.selected_object = scene.objects.iter().position(|o| o.id == target_id);
            let obj = scene.objects.iter().find(|o| o.id == target_id).unwrap();
            ui_state.status_message = format!("Boolean {:?} on '{}'", op, obj.name);
            IpcResponse::success(
                format!("Applied {:?} to '{}'", op, obj.name),
                json!({"object_id": target_id, "vertices": obj.mesh.positions.len(), "faces": obj.mesh.faces.len(), "warnings": warnings}),
            )
        }

        "transform_object" | "duplicate_object" if groups::given(args) => {
            let done = match req.tool.as_str() {
                "transform_object" => groups::transform(scene, history, args),
                _ => groups::duplicate(scene, history, args),
            };
            let answer = done.unwrap_or_else(IpcResponse::error);
            if answer.ok {
                ui_state.status_message = answer.message.clone();
            }
            answer
        }

        "transform_object" => {
            if !args["pivot"].is_null() {
                return IpcResponse::error(
                    "`pivot` works with several parts. For a single one, pass its id in object_ids: [id]",
                );
            }
            let Some(idx) = resolve_object_index(scene, args) else {
                return IpcResponse::error("No matching or active object found");
            };
            history.record("MCP: Transform Object", scene);
            let obj = &mut scene.objects[idx];

            if !args["position"].is_null() {
                obj.transform.translation =
                    parse_vec3(&args["position"], obj.transform.translation);
            }
            if !args["translate_delta"].is_null() {
                obj.transform.translation += parse_vec3(&args["translate_delta"], Vec3::ZERO);
            }
            if !args["rotation_deg"].is_null() {
                obj.transform.rotation_deg =
                    parse_vec3(&args["rotation_deg"], obj.transform.rotation_deg);
            }
            if !args["rotate_delta_deg"].is_null() {
                obj.transform.rotation_deg += parse_vec3(&args["rotate_delta_deg"], Vec3::ZERO);
            }
            if !args["scale"].is_null() {
                obj.transform.scale = parse_vec3(&args["scale"], obj.transform.scale);
            }
            if let Some(new_name) = args.get("new_name").and_then(|v| v.as_str()) {
                obj.name = new_name.to_string();
            }
            if let Some(vis) = args.get("visible").and_then(|v| v.as_bool()) {
                obj.visible = vis;
            }

            let data = json!({
                "object_id": obj.id,
                "name": obj.name,
                "position": obj.transform.translation.to_array(),
                "rotation_deg": obj.transform.rotation_deg.to_array(),
                "scale": obj.transform.scale.to_array(),
            });
            ui_state.status_message = format!("Moved or resized '{}'", obj.name);
            IpcResponse::success(format!("Updated transform for '{}'", obj.name), data)
        }

        "set_material" | "texture_and_bake" => {
            let parts = match groups::parts(scene, args) {
                Ok(parts) => parts,
                Err(e) => return IpcResponse::error(e),
            };
            history.record("MCP: Set Material & Texture", scene);
            for &i in &parts {
                if let Err(e) = change_look(&mut scene.objects[i], args) {
                    return IpcResponse::error(e);
                }
            }
            if groups::given(args) {
                let answer = groups::painted(scene, args, &parts);
                ui_state.status_message = answer.message.clone();
                return answer;
            }
            let obj = &scene.objects[parts[0]];
            ui_state.status_message = format!("Changed the look of '{}'", obj.name);

            IpcResponse::success(
                format!("Updated material & texturing for '{}'", obj.name),
                json!({
                    "object_id": obj.id,
                    "color": obj.color,
                    "roughness": obj.roughness,
                    "metallic": obj.metallic,
                    "flat_shading": obj.flat_shading,
                    "sharp_angle_deg": obj.sharp_angle,
                    "pattern": obj.pattern.label(),
                    "secondary_color": obj.secondary_color,
                    "texture_scale": obj.texture_scale,
                    "emission_color": obj.emission_color,
                    "emission_strength": obj.emission_strength,
                }),
            )
        }

        "clear_selection" => {
            let faces: usize = scene.objects.iter().map(|o| o.mesh.selected_faces.len()).sum();
            let had_object = scene.selected_object.is_some();
            scene.clear_all_selections();
            scene.selected_object = None;
            scene.active_comment_id = None;
            ui_state.hover_preview_faces.clear();
            ui_state.hover_preview_obj_id = None;
            ui_state.status_message = "Selection cleared".into();
            IpcResponse::success(
                "Cleared the selection",
                json!({"cleared_faces": faces, "had_selected_object": had_object}),
            )
        }

        "select_object" => {
            let Some(idx) = resolve_object_index(scene, args) else {
                return IpcResponse::error("Object not found");
            };
            scene.selected_object = Some(idx);
            let obj = &scene.objects[idx];
            IpcResponse::success(
                format!("Selected object '{}' (id={})", obj.name, obj.id),
                json!({ "object_id": obj.id, "index": idx, "name": obj.name }),
            )
        }

        "duplicate_object" => {
            if let Some(idx) = resolve_object_index(scene, args).filter(|&idx| idx < scene.objects.len()) {
                history.record("MCP: Duplicate Object", scene);
                let new_idx = scene.add_copy(idx, parse_vec3(&args["offset"], Vec3::new(0.6, 0.0, 0.6)));
                scene.selected_object = Some(new_idx);
                let obj = &scene.objects[new_idx];
                IpcResponse::success(
                    format!("Duplicated object as '{}' (id={})", obj.name, obj.id),
                    json!({ "object_id": obj.id, "index": new_idx, "name": obj.name }),
                )
            } else {
                IpcResponse::error("No object selected to duplicate")
            }
        }

        "list_projects" => {
            let dir = crate::project::projects_dir();
            let projects = crate::project::list_projects(&dir);
            IpcResponse::success(
                format!("{} project(s)", projects.len()),
                json!({
                    "projects_folder": dir.to_string_lossy(),
                    "current_project_path": scene.project_path,
                    "projects": projects,
                }),
            )
        }

        "delete_object" if groups::given(args) || args["delete_children"] == true => {
            // Several parts, or a whole "Group/…", as one undo step.
            if !args["object_ids"].is_null()
                && !args["object_ids"].as_array().is_some_and(|ids| !ids.is_empty())
            {
                return IpcResponse::error("object_ids must be a non-empty list of part ids");
            }
            if !args["group"].is_null()
                && !args["group"]
                    .as_str()
                    .is_some_and(|group| !group.trim().trim_end_matches('/').trim().is_empty())
            {
                return IpcResponse::error("group must be a part group name");
            }
            let mut indices = match groups::parts(scene, args) {
                Ok(indices) => indices,
                Err(e) => return IpcResponse::error(e),
            };
            if args["delete_children"] == true {
                let all: Vec<_> = indices.iter().map(|&i| crate::links::with_children(scene, scene.objects[i].id)).collect();
                indices = (0..scene.objects.len()).filter(|&i| all.iter().any(|ids| ids.contains(&scene.objects[i].id))).collect();
            }
            history.record("Delete parts", scene);
            let names: Vec<String> = indices.iter().map(|&i| scene.objects[i].name.clone()).collect();
            let ids: std::collections::HashSet<u64> = indices.iter().map(|&i| scene.objects[i].id).collect();
            let selected = scene.active_object().map(|o| o.id);
            crate::links::before_removal(scene, &ids);
            scene.objects.retain(|o| !ids.contains(&o.id));
            scene.selected_object =
                selected.and_then(|id| scene.objects.iter().position(|o| o.id == id));
            scene.pending_anchor = None;
            let what = match (names.len(), names[0].split_once('/')) {
                (1, _) => format!("'{}'", names[0]),
                (n, Some((group, _))) if names.iter().all(|x| x.starts_with(&format!("{group}/"))) => {
                    format!("'{group}' ({n} parts)")
                }
                (n, _) => format!("{n} parts"),
            };
            IpcResponse::success(format!("Deleted {what}"), json!({ "deleted": names.len() }))
        }

        "delete_object" => {
            if let Some(idx) = resolve_object_index(scene, args) {
                scene.selected_object = Some(idx);
            }
            history.record("MCP: Delete Object", scene);
            if scene.delete_selected_object() {
                IpcResponse::success("Deleted object", json!({}))
            } else {
                IpcResponse::error("No object found to delete")
            }
        }

        "edit_mesh" => {
            let Some(idx) = resolve_object_index(scene, args) else {
                return IpcResponse::error("No active or matching object to edit");
            };
            scene.selected_object = Some(idx);

            let op = args
                .get("operation")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_lowercase();

            history.record(format!("MCP Mesh Edit: {op}"), scene);
            let obj = &mut scene.objects[idx];
            let mut op_detail = String::new();

            // Optional face selection helper before running the operation
            if let Some(face_arr) = args.get("select_faces").and_then(|v| v.as_array()) {
                obj.mesh.selected_faces.clear();
                for val in face_arr {
                    if let Some(fi) = val.as_u64() {
                        let fi = fi as usize;
                        if fi < obj.mesh.faces.len() {
                            obj.mesh.selected_faces.insert(fi);
                        }
                    }
                }
                obj.mesh.bump_version();
            } else if !args["select_faces_by_normal"].is_null() {
                let target_n =
                    parse_vec3(&args["select_faces_by_normal"], Vec3::ZERO).normalize_or_zero();
                if target_n == Vec3::ZERO {
                    return IpcResponse::error(
                        "select_faces_by_normal must be a non-zero [x, y, z] vector",
                    );
                }
                let min_dot = args.get("min_dot").and_then(|v| v.as_f64()).unwrap_or(0.65) as f32;
                obj.mesh.selected_faces.clear();
                for fi in 0..obj.mesh.faces.len() {
                    if obj.mesh.face_normal(fi).dot(target_n) >= min_dot {
                        obj.mesh.selected_faces.insert(fi);
                    }
                }
                obj.mesh.bump_version();
            }

            let stretch = crate::agent_tools::REAL_SIZE_OPS.contains(&op.as_str()).then_some(obj.transform.scale.abs());
            if let Some(scale) = stretch {
                crate::modeling::stretch(&mut obj.mesh, scale);
            }
            match op.as_str() {
                "select_by_normal" => {}
                "select_all" => {
                    obj.mesh.select_all(EditElementMode::Face);
                }
                "clear_selection" => {
                    obj.mesh.clear_selection();
                }
                "extrude" | "extrude_faces" => {
                    let distance = args
                        .get("distance")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.45) as f32;
                    if obj.mesh.selected_faces.is_empty() {
                        return IpcResponse::error(
                            "No faces selected to extrude. Pass `select_faces` or `select_faces_by_normal` (e.g. [0, 1, 0]).",
                        );
                    }
                    if !obj.mesh.extrude_selected_faces(distance) {
                        return IpcResponse::error(
                            "The selection has no open border to extrude from; select a region, not a whole closed part",
                        );
                    }
                    obj.voxel_grid = None;
                }
                "inset" | "inset_faces" => {
                    let factor = args
                        .get("inset_factor")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.28) as f32;
                    let depth = args.get("depth").and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
                    if obj.mesh.selected_faces.is_empty() {
                        return IpcResponse::error(
                            "No faces selected to inset. Pass `select_faces` or `select_faces_by_normal`.",
                        );
                    }
                    obj.mesh.inset_selected_faces(factor, depth);
                    obj.voxel_grid = None;
                }
                "subdivide" | "loop_cut" => {
                    obj.mesh.subdivide_or_loop_cut();
                    obj.voxel_grid = None;
                }
                "translate_selected" => {
                    if obj.mesh.selected_faces.is_empty() {
                        return IpcResponse::error(
                            "No faces selected to translate. Pass `select_faces` or `select_faces_by_normal`.",
                        );
                    }
                    let delta = parse_vec3(&args["delta"], Vec3::ZERO);
                    obj.mesh.translate_selected(delta, EditElementMode::Face);
                    obj.voxel_grid = None;
                }
                "scale_selected" => {
                    if obj.mesh.selected_faces.is_empty() {
                        return IpcResponse::error(
                            "No faces selected to scale. Pass `select_faces` or `select_faces_by_normal`.",
                        );
                    }
                    let scale = parse_vec3(&args["scale"], Vec3::ONE);
                    obj.mesh.scale_selected(scale, EditElementMode::Face);
                    obj.voxel_grid = None;
                }
                "rotate_selected" => {
                    if obj.mesh.selected_faces.is_empty() {
                        return IpcResponse::error(
                            "No faces selected to rotate. Pass `select_faces` or `select_faces_by_normal`.",
                        );
                    }
                    let deg = parse_vec3(&args["rotation_deg"], Vec3::ZERO);
                    let q = Quat::from_euler(
                        glam::EulerRot::XYZ,
                        deg.x.to_radians(),
                        deg.y.to_radians(),
                        deg.z.to_radians(),
                    );
                    obj.mesh.rotate_selected(q, EditElementMode::Face);
                    obj.voxel_grid = None;
                }
                "delete_selected" => {
                    if obj.mesh.selected_faces.is_empty() {
                        return IpcResponse::error(
                            "No faces selected to delete. Pass `select_faces` or `select_faces_by_normal`.",
                        );
                    }
                    obj.mesh.delete_selected(EditElementMode::Face);
                    obj.voxel_grid = None;
                }
                "bevel" | "chamfer" => {
                    let width = args.get("width").and_then(|v| v.as_f64()).unwrap_or(0.05) as f32;
                    if let Err(e) = crate::modeling::bevel_selected(&mut obj.mesh, width) {
                        return IpcResponse::error(e);
                    }
                    obj.voxel_grid = None;
                }
                other => match crate::agent_tools::edit_mesh_op(other, &mut obj.mesh, args) {
                    Some(Ok(detail)) => {
                        if !matches!(other, "invert_selection" | "grow_selection" | "shrink_selection") {
                            obj.voxel_grid = None;
                        }
                        op_detail = detail;
                    }
                    Some(Err(e)) => return IpcResponse::error(e),
                    None => {
                        return IpcResponse::error(format!(
                            "Unknown edit_mesh operation '{other}'. Supported: select_by_normal, select_all, clear_selection, extrude, inset, bevel, subdivide, translate_selected, scale_selected, rotate_selected, delete_selected, {}",
                            crate::agent_tools::EXTRA_EDIT_OPS
                        ));
                    }
                },
            }

            if let Some(scale) = stretch {
                crate::modeling::stretch(&mut obj.mesh, scale.recip());
            }
            ui_state.status_message = format!("Edited '{}' ({op})", obj.name);
            IpcResponse::success(
                if op_detail.is_empty() {
                    format!("Executed mesh edit '{op}' on '{}'", obj.name)
                } else {
                    format!("Executed mesh edit '{op}' on '{}': {op_detail}", obj.name)
                },
                json!({
                    "detail": op_detail,
                    "object_id": obj.id,
                    "vertices": obj.mesh.positions.len(),
                    "faces": obj.mesh.faces.len(),
                    "selected_faces": obj.mesh.selected_faces.len(),
                }),
            )
        }

        "sculpt_stroke" => {
            let Some(idx) = resolve_object_index(scene, args) else {
                return IpcResponse::error("No active or matching object to sculpt");
            };
            scene.selected_object = Some(idx);
            let brush_str = args
                .get("brush")
                .and_then(|v| v.as_str())
                .unwrap_or("draw")
                .to_lowercase();
            let brush = match brush_str.as_str() {
                "draw" | "clay" => SculptBrush::Draw,
                "inflate" => SculptBrush::Inflate,
                "smooth" => SculptBrush::Smooth,
                "flatten" => SculptBrush::Flatten,
                "grab" => SculptBrush::Grab,
                "pinch" => SculptBrush::Pinch,
                "crease" => SculptBrush::Crease,
                other => {
                    return IpcResponse::error(format!(
                        "Unknown brush '{other}'. Use draw, inflate, smooth, flatten, grab, pinch or crease."
                    ));
                }
            };

            let radius = args.get("radius").and_then(|v| v.as_f64()).unwrap_or(0.5) as f32;
            if !radius.is_finite() || radius <= 0.0 {
                return IpcResponse::error("radius must be greater than 0");
            }
            let settings = SculptSettings {
                brush,
                radius,
                strength: args
                    .get("strength")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.45) as f32,
                invert: args
                    .get("invert")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                symmetry_x: args
                    .get("symmetry_x")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                symmetry_y: args
                    .get("symmetry_y")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                symmetry_z: args
                    .get("symmetry_z")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                dyntopo_enabled: args
                    .get("dyntopo")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                dyntopo_detail_size: args
                    .get("detail_size")
                    .and_then(|v| v.as_f64())
                    .map_or(radius * 0.3, |v| v as f32),
                voxel_remesh_resolution: 32,
            };

            let point = parse_vec3(&args["point"], Vec3::new(0.0, 1.0, 0.0));
            let grab_delta = parse_vec3(&args["grab_delta"], Vec3::ZERO);
            let points: Vec<Vec3> = match args.get("points").and_then(|v| v.as_array()) {
                Some(points) => points.iter().map(|p| parse_vec3(p, point)).collect(),
                None => vec![point],
            };

            let mut mesh = scene.objects[idx].mesh.clone();
            let mut missed = 0;
            let mut farthest = 0.0f32;
            for &p in &points {
                let Some((distance, facing)) = crate::voxel::surface_normal_at(&mesh, p) else {
                    return IpcResponse::error(format!("'{}' has no faces to sculpt", scene.objects[idx].name));
                };
                // Push along the surface under the brush unless told otherwise.
                let normal = parse_vec3(&args["normal"], facing);
                if apply_sculpt_stroke(&mut mesh, p, normal, grab_delta, &settings) == 0 {
                    missed += 1;
                    farthest = farthest.max(distance);
                }
            }
            let hint = if farthest >= radius {
                format!("the surface is up to {farthest:.3} away and the radius is {radius}; points are in the part's local space")
            } else {
                "there are no vertices within the radius; set dyntopo to add them, or use a larger radius".to_string()
            };
            if missed == points.len() {
                return IpcResponse::error(format!("The brush did not reach '{}': {hint}", scene.objects[idx].name));
            }
            let warnings: Vec<String> = (missed > 0)
                .then(|| format!("{missed} of {} points did nothing: {hint}", points.len()))
                .into_iter()
                .collect();

            history.record("MCP: Sculpt Stroke", scene);
            let obj = &mut scene.objects[idx];
            obj.mesh = mesh;
            obj.voxel_grid = None;

            ui_state.status_message = format!("Sculpted '{}' with {:?}", obj.name, brush);
            IpcResponse::success(
                format!("Applied {:?} sculpt stroke on '{}'", brush, obj.name),
                json!({
                    "object_id": obj.id,
                    "vertices": obj.mesh.positions.len(),
                    "faces": obj.mesh.faces.len(),
                    "warnings": warnings,
                }),
            )
        }

        "voxel_brush" => {
            let Some(idx) = resolve_object_index(scene, args) else {
                return IpcResponse::error("No active or matching object for voxel brush");
            };
            // A mesh part becomes voxels first; nothing changes when that is not possible.
            let mut warnings = Vec::new();
            let mut converted = None;
            if scene.objects[idx].voxel_grid.is_none() {
                let resolution = args.get("resolution").and_then(|v| v.as_u64()).unwrap_or(48) as usize;
                match VoxelGrid::from_mesh(&scene.objects[idx].mesh, resolution) {
                    Ok((grid, lost)) => {
                        warnings.extend(lost_detail_warning(lost, grid.voxel_size));
                        converted = Some(grid);
                    }
                    Err(e) => {
                        return IpcResponse::error(format!(
                            "Could not turn '{}' into voxels: {e}",
                            scene.objects[idx].name
                        ));
                    }
                }
            }
            let was_mesh = converted.is_some();
            scene.selected_object = Some(idx);
            history.record("MCP: Voxel Brush", scene);

            let op_str = args
                .get("operation")
                .and_then(|v| v.as_str())
                .unwrap_or("add_sphere")
                .to_lowercase();
            let op = match op_str.as_str() {
                "add_sphere" => VoxelBrushOp::AddSphere,
                "subtract_sphere" | "carve_sphere" => VoxelBrushOp::SubtractSphere,
                "add_box" => VoxelBrushOp::AddBox,
                "subtract_box" | "carve_box" => VoxelBrushOp::SubtractBox,
                "smooth" | "smooth_field" => VoxelBrushOp::SmoothField,
                "paint" | "paint_color" => VoxelBrushOp::PaintColor,
                other => {
                    return IpcResponse::error(format!(
                        "Unknown voxel_brush operation '{other}'. Use add_sphere, subtract_sphere, add_box, subtract_box, smooth_field or paint_color."
                    ));
                }
            };

            let center = parse_vec3(&args["center"], Vec3::ZERO);
            let radius = args.get("radius").and_then(|v| v.as_f64()).unwrap_or(0.5) as f32;
            let color = parse_color(&args["color"], [0.85, 0.65, 0.45]);
            let sym_x = args
                .get("symmetry_x")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let obj = &mut scene.objects[idx];
            if converted.is_some() {
                obj.voxel_grid = converted;
            }
            let mut complete = true;
            if let Some(grid) = &mut obj.voxel_grid {
                if let Some(mode_str) = args.get("meshing_mode").and_then(|v| v.as_str()) {
                    grid.meshing_mode = match mode_str.trim().to_lowercase().as_str() {
                        "smooth" => VoxelMeshingMode::SmoothSurfaceNets,
                        "blocky" => VoxelMeshingMode::BlockyVoxels,
                        other => {
                            return IpcResponse::error(format!(
                                "Unknown meshing_mode '{other}'. Use smooth or blocky."
                            ));
                        }
                    };
                }
                if let Some(centers) = args.get("centers").and_then(|v| v.as_array()) {
                    for c_val in centers {
                        let c = parse_vec3(c_val, center);
                        complete &= grid.apply_brush(op, c, radius, color, sym_x);
                    }
                } else {
                    complete &= grid.apply_brush(op, center, radius, color, sym_x);
                }
            }
            obj.rebuild_voxel_mesh();
            if obj.mesh.faces.is_empty() {
                return IpcResponse::error(format!("That would leave nothing of '{}'; use delete_object to remove it", obj.name));
            }
            if !complete {
                warnings.push(
                    "The shape reaches past the largest voxel grid allowed and was cut off there; add a separate part for it".into(),
                );
            }

            ui_state.status_message = format!("Applied voxel {:?} to '{}'", op, obj.name);
            IpcResponse::success(
                format!("Applied voxel {:?} to '{}'", op, obj.name),
                json!({
                    "object_id": obj.id,
                    "vertices": obj.mesh.positions.len(),
                    "faces": obj.mesh.faces.len(),
                    "converted_from_mesh": was_mesh,
                    "warnings": warnings,
                }),
            )
        }

        "voxel_remesh" => {
            let Some(idx) = resolve_object_index(scene, args) else {
                return IpcResponse::error("No active or matching object to remesh");
            };
            let res = (args.get("resolution").and_then(|v| v.as_u64()).unwrap_or(32) as usize)
                .clamp(12, VoxelGrid::MAX_RESOLUTION);
            let remeshed = match voxel_remesh(&scene.objects[idx].mesh, res) {
                Ok(remeshed) => remeshed,
                Err(e) => {
                    return IpcResponse::error(format!(
                        "Could not remesh '{}': {e}",
                        scene.objects[idx].name
                    ));
                }
            };
            let warnings: Vec<String> =
                lost_detail_warning(remeshed.lost, remeshed.voxel_size).into_iter().collect();
            let voxel_size = remeshed.voxel_size;
            scene.selected_object = Some(idx);
            history.record("MCP: Voxel Remesh", scene);

            let obj = &mut scene.objects[idx];
            obj.mesh = remeshed.mesh;
            obj.voxel_grid = None;
            // The steps of the grid are not edges of the shape.
            obj.sharp_angle = 180.0;

            ui_state.status_message = format!("Rebuilt '{}' from voxels at {}³", obj.name, res);
            IpcResponse::success(
                format!("Voxel-remeshed '{}' at resolution {}", obj.name, res),
                json!({
                    "object_id": obj.id,
                    "vertices": obj.mesh.positions.len(),
                    "faces": obj.mesh.faces.len(),
                    "voxel_size": voxel_size,
                    "warnings": warnings,
                }),
            )
        }

        "set_camera_and_viewport" => {
            // Read every option first, so a wrong one leaves the view as it is.
            let view = match view_args(args, *shading, *show_wireframe, *show_grid) {
                Ok(view) => view,
                Err(e) => return IpcResponse::error(e),
            };
            let preset = args["preset"].as_str().map(|s| s.trim().to_lowercase());
            if let Some(other) =
                preset.as_deref().filter(|p| !matches!(*p, "front" | "right" | "top"))
            {
                return IpcResponse::error(format!("Unknown preset '{other}'. Use front, right or top."));
            }
            let mode = match args["mode"].as_str().map(|s| s.trim().to_lowercase()).as_deref() {
                None => scene.mode,
                Some("object") => InteractionMode::Object,
                Some("edit" | "edit_mesh" | "face") => InteractionMode::EditMesh(EditElementMode::Face),
                Some("vertex") => InteractionMode::EditMesh(EditElementMode::Vertex),
                Some("edge") => InteractionMode::EditMesh(EditElementMode::Edge),
                Some("sculpt") => InteractionMode::Sculpt,
                Some("voxel") => InteractionMode::Voxel,
                Some(other) => {
                    return IpcResponse::error(format!(
                        "Unknown mode '{other}'. Use object, edit_mesh, sculpt or voxel."
                    ));
                }
            };
            if !args["target"].is_null() {
                camera.target = parse_vec3(&args["target"], camera.target);
            }
            if let Some(d) = args.get("distance").and_then(|v| v.as_f64()) {
                camera.distance =
                    (d as f32).clamp(crate::camera::MIN_DISTANCE, crate::camera::MAX_DISTANCE);
            }
            if let Some(yaw) = args.get("yaw_deg").and_then(|v| v.as_f64()) {
                camera.yaw = (yaw as f32).to_radians();
            }
            if let Some(pitch) = args.get("pitch_deg").and_then(|v| v.as_f64()) {
                let max_p = std::f32::consts::FRAC_PI_2 - 0.02;
                camera.pitch = (pitch as f32).to_radians().clamp(-max_p, max_p);
            }
            if let Some(ortho) = args.get("orthographic").and_then(|v| v.as_bool()) {
                camera.orthographic = ortho;
            }
            if !args["eye"].is_null() {
                let eye = parse_vec3(&args["eye"], camera.eye());
                let look_at = if args["look_at"].is_null() {
                    eye + camera.forward() * camera.distance
                } else {
                    parse_vec3(&args["look_at"], camera.target)
                };
                if (eye - look_at).length() < 1e-4 {
                    return IpcResponse::error("eye and look_at must be different points");
                }
                camera.look_from(eye, look_at);
            } else if !args["look_at"].is_null() {
                let eye = camera.eye();
                let look_at = parse_vec3(&args["look_at"], camera.target);
                if (eye - look_at).length() < 1e-4 {
                    return IpcResponse::error("eye and look_at must be different points");
                }
                camera.look_from(eye, look_at);
            }
            match preset.as_deref() {
                Some("front") => camera.set_view_front(),
                Some("right") => camera.set_view_right(),
                Some("top") => camera.set_view_top(),
                _ => {}
            }
            (*shading, *show_wireframe, *show_grid) = view;
            scene.mode = mode;

            let mut view = describe_view(camera, *shading, *show_wireframe, *show_grid);
            view["mode"] = json!(scene.mode.label());
            IpcResponse::success("Updated camera and viewport settings", view)
        }

        "set_lighting" => {
            let mut next = scene.lighting.clone();
            let mut changed = false;
            if let Some(preset) = args.get("preset").and_then(|v| v.as_str()) {
                next = match crate::scene::LightingSettings::preset(preset) {
                    Ok(p) => p,
                    Err(e) => return IpcResponse::error(e),
                };
                changed = true;
            }
            if !args["key_direction"].is_null() {
                let d = parse_vec3(&args["key_direction"], Vec3::ZERO);
                if !d.is_finite() || d.length_squared() < 1e-6 {
                    return IpcResponse::error("key_direction must be a finite non-zero vector");
                }
                next.key_direction = d.normalize().to_array();
                changed = true;
            }
            if !args["key_color"].is_null() {
                next.key_color = parse_color(&args["key_color"], next.key_color);
                changed = true;
            }
            if let Some(v) = args.get("key_intensity").and_then(|v| v.as_f64()) {
                next.key_intensity = (v as f32).clamp(0.0, 4.0);
                changed = true;
            }
            if !args["fill_color"].is_null() {
                next.fill_color = parse_color(&args["fill_color"], next.fill_color);
                changed = true;
            }
            if let Some(v) = args.get("fill_intensity").and_then(|v| v.as_f64()) {
                next.fill_intensity = (v as f32).clamp(0.0, 2.0);
                changed = true;
            }
            if let Some(v) = args.get("ambient_intensity").and_then(|v| v.as_f64()) {
                next.ambient_intensity = (v as f32).clamp(0.0, 2.0);
                changed = true;
            }
            if let Some(v) = args.get("exposure").and_then(|v| v.as_f64()) {
                next.exposure = (v as f32).clamp(0.25, 4.0);
                changed = true;
            }
            if let Some(v) = args.get("shadows").and_then(|v| v.as_bool()) {
                next.shadows = v;
                changed = true;
            }
            if let Some(v) = args.get("shadow_strength").and_then(|v| v.as_f64()) {
                next.shadow_strength = (v as f32).clamp(0.0, 1.0);
                changed = true;
            }
            if let Some(v) = args.get("show_backfaces").and_then(|v| v.as_bool()) {
                next.show_backfaces = v;
                changed = true;
            }
            if !changed {
                return IpcResponse::error("Nothing to change. Pass a lighting preset or setting.");
            }
            history.record("Adjust lighting", scene);
            scene.lighting = next;
            let l = &scene.lighting;
            IpcResponse::success(
                "Updated scene lighting",
                json!({
                    "key_direction": l.key_direction,
                    "key_color": l.key_color,
                    "key_intensity": l.key_intensity,
                    "fill_color": l.fill_color,
                    "fill_intensity": l.fill_intensity,
                    "ambient_intensity": l.ambient_intensity,
                    "exposure": l.exposure,
                    "shadows": l.shadows,
                    "shadow_strength": l.shadow_strength,
                    "show_backfaces": l.show_backfaces,
                }),
            )
        }

        "undo" | "redo" => {
            let undo = req.tool == "undo";
            if undo && let Some(id) = args["history_id"].as_u64()
                && history.undo_id() != Some(id)
            {
                return IpcResponse::error("The action is no longer the latest undo step");
            }
            // History pushes the scene we leave onto the opposite stack. Capture the
            // live camera there even if the last autosave predates the user's orbit.
            let generation = scene.project_generation;
            let previous = scene.last_camera.replace(camera.clone());
            let label = if undo { history.undo(scene) } else { history.redo(scene) };
            if scene.project_generation == generation {
                scene.last_camera = previous;
            } else {
                if let Some(view) = &scene.last_camera {
                    *camera = OrbitCamera { aspect: camera.aspect, ..view.clone() };
                }
                scene.clip_plane = None;
                reset_project_ui(ui_state);
            }
            let Some(label) = label else {
                return IpcResponse::error(format!("Nothing to {}", req.tool));
            };
            let (verb, key) = if undo { ("Undid", "undone") } else { ("Redid", "redone") };
            ui_state.status_message = format!("{verb}: {label}");
            IpcResponse::success(format!("{verb} action: {label}"), json!({ (key): label }))
        }

        "export_model" => {
            let Some(raw_path) = args.get("path").and_then(|v| v.as_str()) else {
                return IpcResponse::error("Missing 'path' argument for export_model");
            };
            let path_str = crate::project::expand_home(raw_path);
            let path = Path::new(&path_str);
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("obj")
                .to_lowercase();
            if !matches!(ext.as_str(), "glb" | "obj" | "stl") {
                return IpcResponse::error(format!(
                    "Cannot write {}: the path must end in .glb, .obj or .stl{}",
                    path.display(),
                    if ext == "gltf" { " (.glb is the same format in one file)" } else { "" }
                ));
            }
            // Chosen parts, or everything visible.
            let has_subset = ["object_ids", "names", "group"].iter().any(|k| !args[*k].is_null())
                || args["selection"].as_bool().unwrap_or(false);
            if args["all"].as_bool() == Some(false) && !has_subset {
                return IpcResponse::error(
                    "Set selection: true or pass object_ids, names or group when all is false",
                );
            }
            let chosen = args["all"].as_bool() == Some(true) || has_subset;
            let indices = if chosen {
                match crate::library::parts_from_args(scene, args) {
                    Ok(indices) => indices,
                    Err(e) => return IpcResponse::error(e),
                }
            } else {
                crate::library::visible_parts(scene)
            };
            let parts: Vec<&crate::scene::SceneObject> =
                indices.iter().map(|&i| &scene.objects[i]).collect();
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Model");
            // Inside a Godot project the file is written the way Godot's importer needs it.
            let options = crate::gltf::GltfOptions {
                root_name: stem.to_string(),
                godot: crate::gltf::godot_resource_path(path).is_some(),
                ..Default::default()
            };
            let options = match options.with_args(args) {
                Ok(options) => options,
                Err(e) => return IpcResponse::error(e),
            };
            if ext != "glb" {
                let glb_only = [
                    ("merge", options.merge),
                    ("collision", options.collision != crate::gltf::Collision::None),
                    ("max_triangles", options.max_triangles.is_some()),
                    ("bake_texture", options.bake_texture.is_some()),
                ];
                if let Some((option, _)) = glb_only.iter().find(|(_, used)| *used) {
                    return IpcResponse::error(format!(
                        "`{option}` only works for .glb files; leave it out or export a .glb"
                    ));
                }
                let report = match io::export_plain(&parts, path, &options) {
                    Ok(report) => report,
                    Err(e) => return IpcResponse::error(e),
                };
                let mut message = format!(
                    "Exported {} part(s) to {} ({} triangles)",
                    report.parts,
                    path.display(),
                    report.triangles
                );
                if let Some(warning) = report.warnings.first() {
                    message.push_str(&format!(" · {warning}"));
                }
                ui_state.status_message = message.clone();
                return IpcResponse::success(
                    message,
                    json!({
                        "path": path_str,
                        "parts": report.parts,
                        "triangles": report.triangles,
                        "size": report.size,
                        "warnings": report.warnings,
                    }),
                );
            }
            let report = match crate::gltf::export_glb(&parts, path, &options) {
                Ok(report) => report,
                Err(e) => return IpcResponse::error(e),
            };
            let mut data = report.to_json();
            data["path"] = json!(path_str);
            let mut message = format!(
                "Exported {} part(s) to {} ({} triangles, {} material(s))",
                report.parts,
                path.display(),
                report.triangles,
                report.materials
            );
            if report.textures > 0 {
                message.push_str(&format!(", {} px texture", report.texture_size));
            }
            if let Some((_, res)) = crate::gltf::godot_resource_path(path) {
                data["godot_path"] = json!(res);
                message.push_str(&format!(" · {res}"));
            }
            if let Some(warning) = report.warnings.first() {
                message.push_str(&format!(" · {warning}"));
            }
            ui_state.status_message = message.clone();
            IpcResponse::success(message, data)
        }

        "import_model" => {
            let Some(raw_path) = args.get("path").and_then(|v| v.as_str()) else {
                return IpcResponse::error("Missing 'path' argument for import_model");
            };
            let path_str = crate::project::expand_home(raw_path);
            let path = Path::new(&path_str);
            let scale = args["scale"].as_f64().unwrap_or(1.0) as f32;
            if !(scale.is_finite() && scale > 0.0) {
                return IpcResponse::error("Scale must be a positive number");
            }
            let io::Import { mut parts, warnings } = match io::import_file(path) {
                Ok(import) => import,
                Err(e) => return IpcResponse::error(e),
            };
            if args["merge"].as_bool().unwrap_or(false) && parts.len() > 1 {
                parts = vec![io::join(&parts)];
            }
            for part in &mut parts {
                part.transform.translation *= scale;
                part.transform.scale *= scale;
                if let Err(e) = part.check_placement() {
                    return IpcResponse::error(e);
                }
            }
            let name = args["name"].as_str().or_else(|| path.file_stem().and_then(|s| s.to_str()));
            let name = name.map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Imported Model");
            history.record("MCP: Import Model", scene);
            let indices = crate::library::add_parts(scene, name, parts);
            let parts: Vec<&crate::scene::SceneObject> = indices.iter().map(|&i| &scene.objects[i]).collect();
            let count = |of: fn(&Mesh) -> usize| parts.iter().map(|p| of(&p.mesh)).sum::<usize>();
            let mut message = match parts[..] {
                [part] => format!("Imported '{}' from {}", part.name, path.display()),
                _ => {
                    let group = parts[0].name.split('/').next().unwrap_or(name);
                    format!("Imported {} parts as '{group}/…' from {}", parts.len(), path.display())
                }
            };
            for warning in &warnings {
                message.push_str(&format!(" · {warning}"));
            }
            ui_state.status_message = message.clone();
            IpcResponse::success(
                message,
                json!({
                    "object_id": parts[0].id,
                    "name": parts[0].name,
                    "vertices": count(|m| m.positions.len()),
                    "faces": count(|m| m.faces.len()),
                    "parts": parts.iter().map(|p| json!({
                        "object_id": p.id,
                        "name": p.name,
                        "faces": p.mesh.faces.len(),
                    })).collect::<Vec<_>>(),
                    "warnings": warnings,
                }),
            )
        }

        "capture_studio" => {
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(crate::project::expand_home)
                .unwrap_or_else(|| {
                    std::env::temp_dir()
                        .join("anima_engine.png")
                        .to_string_lossy()
                        .into_owned()
                });
            let width = args
                .get("width")
                .and_then(|v| v.as_u64())
                .unwrap_or(1440)
                .clamp(1100, 2560) as u32;
            let height = args
                .get("height")
                .and_then(|v| v.as_u64())
                .unwrap_or(960)
                .clamp(700, 1600) as u32;
            let tab = args.get("tab").and_then(|v| v.as_u64()).unwrap_or(0).min(1) as usize;
            // Optional before/after wipe of a revision.
            let mut compare_scene = None;
            let mut split = None;
            if let Some(rid) = args.get("compare_revision").and_then(|v| v.as_u64()) {
                if !scene.revisions.iter().any(|r| r.id == rid && r.can_compare()) {
                    return IpcResponse::error("Revision not found or has no geometry to compare");
                }
                let mut s = scene.clone();
                s.preview_revision = Some((rid, false));
                compare_scene = Some(s);
                split = Some(args.get("split").and_then(|v| v.as_f64()).unwrap_or(0.5).clamp(0.02, 0.98) as f32);
            }
            match crate::renderer::render_headless(
                camera,
                compare_scene.as_ref().unwrap_or(scene),
                *shading,
                *show_wireframe,
                *show_grid,
                width,
                height,
                Path::new(&path),
                Some(tab),
                split,
            ) {
                Ok(()) => IpcResponse::success(
                    "Studio captured",
                    json!({"path":path,"width":width,"height":height}),
                ),
                Err(e) => IpcResponse::error(e),
            }
        }
        "capture_viewport" => {
            let path_str = args
                .get("path")
                .and_then(|v| v.as_str())
                .map(crate::project::expand_home)
                .unwrap_or_else(|| {
                    std::env::temp_dir()
                        .join("rust_modeler_viewport.png")
                        .to_string_lossy()
                        .into_owned()
                });
            let width = args.get("width").and_then(|v| v.as_u64()).unwrap_or(960) as u32;
            let height = args.get("height").and_then(|v| v.as_u64()).unwrap_or(640) as u32;

            let mut snap_cam = camera.clone();
            snap_cam.aspect = width as f32 / height.max(1) as f32;
            // frame=scene|selection|object|comment aims the camera at that region first.
            match crate::agent_tools::frame_bounds(scene, args) {
                Ok(Some(bounds)) => crate::agent_tools::frame_camera(
                    &mut snap_cam,
                    bounds,
                    args.get("padding").and_then(|v| v.as_f64()).unwrap_or(1.25) as f32,
                ),
                Ok(None) => {}
                Err(e) => return IpcResponse::error(e),
            }
            if !args["target"].is_null() {
                snap_cam.target = parse_vec3(&args["target"], snap_cam.target);
            }
            if let Some(d) = args.get("distance").and_then(|v| v.as_f64()) {
                snap_cam.distance =
                    (d as f32).clamp(crate::camera::MIN_DISTANCE, crate::camera::MAX_DISTANCE);
            }
            if let Some(yaw) = args.get("yaw_deg").and_then(|v| v.as_f64()) {
                snap_cam.yaw = (yaw as f32).to_radians();
            }
            if let Some(pitch) = args.get("pitch_deg").and_then(|v| v.as_f64()) {
                let max_p = std::f32::consts::FRAC_PI_2 - 0.02;
                snap_cam.pitch = (pitch as f32).to_radians().clamp(-max_p, max_p);
            }

            let (shading, wireframe, grid) = match view_args(args, *shading, *show_wireframe, *show_grid) {
                Ok(view) => view,
                Err(e) => return IpcResponse::error(e),
            };
            let path = Path::new(&path_str);
            match render_scene_headless_to_png(
                &snap_cam,
                scene,
                shading,
                wireframe,
                grid,
                width,
                height,
                path,
            ) {
                Ok(()) => {
                    ui_state.status_message =
                        format!("Captured viewport screenshot to {}", path.display());
                    IpcResponse::success(
                        format!(
                            "Rendered {}x{} viewport screenshot to {}",
                            width,
                            height,
                            path.display()
                        ),
                        json!({
                            "path": path_str,
                            "width": width,
                            "height": height,
                        }),
                    )
                }
                Err(e) => IpcResponse::error(e),
            }
        }

        "get_comments" => {
            ui_state.agent.read_comments(scene);
            let include_resolved = args
                .get("include_resolved")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let include_drafts = args
                .get("include_drafts")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let wanted = |c: &&SpatialComment| (include_resolved || !c.resolved) && (include_drafts || !c.draft);
            let mut comments: Vec<Value> =
                scene.comments.iter().filter(wanted).map(|c| comment_for_agent(scene, c)).collect();
            let on_library = crate::library_feedback::for_agent(scene.library.comments.iter().filter(wanted));
            let listed = on_library.len();
            comments.extend(on_library);

            let mut data = json!({
                "count": comments.len(),
                "comments": comments,
                "feedback_batch": scene.batch(),
                "drafts_pending": scene.draft_count(),
                "last_review": scene.last_review(),
            });
            crate::library_feedback::explain(&mut data, listed, &scene.library);
            IpcResponse::success(format!("Retrieved {} comment(s)", data["count"]), data)
        }

        "get_feedback_state" => {
            let open = scene
                .every_comment()
                .filter(|c| {
                    !c.draft
                        && !c.resolved
                        && (c.status == crate::scene::CommentStatus::Open || c.awaits_agent())
                })
                .count();
            IpcResponse::success(
                "Feedback state",
                json!({
                    "feedback_batch": scene.batch(),
                    "open_comments": open,
                    "drafts_pending": scene.draft_count(),
                    // No revision can begin until the user has decided about this one.
                    "review_pending": scene.revisions.iter().find(|r| r.status == crate::review::RevisionStatus::ReadyForReview).map(|r| &r.label),
                    "revision_pending": scene.revisions.iter().any(|r| matches!(r.status, crate::review::RevisionStatus::InProgress | crate::review::RevisionStatus::ReadyForReview)),
                }),
            )
        }

        "wait_for_feedback" => {
            // Blocking waits are handled by the MCP/CLI client so the GUI never stalls.
            IpcResponse::error("wait_for_feedback must be called through the MCP server or --cmd")
        }

        "send_comments" => {
            let n = match scene.library.send(None) {
                Ok(on_library) => on_library + scene.send_drafts(),
                Err(e) => return IpcResponse::error(e),
            };
            IpcResponse::success(
                format!("Sent {n} comment(s) to the agent"),
                json!({"sent": n, "feedback_batch": scene.batch()}),
            )
        }

        "request_changes" => {
            let id = args.get("revision_id").and_then(|v| v.as_u64()).unwrap_or(0);
            let notes = args.get("notes").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let before = scene.clone();
            match scene.request_revision_changes(id, notes) {
                Ok(()) => {
                    if ui_state.request_changes_for == Some(id) {
                        ui_state.request_changes_for = None;
                        ui_state.request_notes.clear();
                    }
                    history.record("Request changes", &before);
                    IpcResponse::success(
                        "Revision reverted; the comment is open again with your notes",
                        json!({"revision_id": id, "feedback_batch": scene.batch()}),
                    )
                }
                Err(e) => IpcResponse::error(e),
            }
        }

        "add_comment" => {
            let Some(comment_text) = args.get("comment").and_then(|v| v.as_str()) else {
                return IpcResponse::error("Missing 'comment' string argument");
            };
            let force_general = args
                .get("is_general")
                .or_else(|| args.get("general"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            if force_general {
                let added = scene.add_general_comment(comment_text);
                ui_state.status_message = format!("Added General Comment #{}", added.id);
                return IpcResponse::success(
                    format!("Added General Scene Comment #{}", added.id),
                    json!({
                        "comment_id": added.id,
                        "is_general": true,
                        "object_id": 0,
                        "object_name": added.object_name,
                    }),
                );
            }

            if let Some(idx) = resolve_object_index(scene, args) {
                scene.selected_object = Some(idx);
            }
            let radius = args
                .get("radius")
                .and_then(|v| v.as_f64())
                .unwrap_or(ui_state.selection_radius as f64) as f32;

            if !args["local_point"].is_null() {
                if let Some(obj) = scene.active_object_mut() {
                    let lp = parse_vec3(&args["local_point"], Vec3::ZERO);
                    let avg_scale = ((obj.transform.scale.x.abs()
                        + obj.transform.scale.y.abs()
                        + obj.transform.scale.z.abs())
                        / 3.0)
                        .max(0.01);
                    obj.mesh
                        .select_faces_in_sphere(lp, radius / avg_scale, None, false, false);
                    let wp = obj.transform.matrix().transform_point3(lp);
                    let oid = obj.id;
                    scene.pending_anchor = Some((oid, wp, lp, Vec3::Y));
                }
            }

            if let Some(added) = scene.add_comment_for_selection(comment_text, radius) {
                ui_state.status_message =
                    format!("Added Comment #{} on '{}'", added.id, added.object_name);
                IpcResponse::success(
                    format!(
                        "Added Comment #{} on '{}' ({} faces)",
                        added.id,
                        added.object_name,
                        added.selected_faces.len()
                    ),
                    json!({
                        "comment_id": added.id,
                        "is_general": false,
                        "object_id": added.object_id,
                        "object_name": added.object_name,
                        "world_anchor": added.world_anchor.to_array(),
                        "local_anchor": added.local_anchor.to_array(),
                        "selected_faces_count": added.selected_faces.len(),
                        "local_bounds_min": added.local_bounds_min.to_array(),
                        "local_bounds_max": added.local_bounds_max.to_array(),
                    }),
                )
            } else {
                // Fall back to a general scene comment when no object is selected
                let added = scene.add_general_comment(comment_text);
                ui_state.status_message = format!("Added General Comment #{}", added.id);
                IpcResponse::success(
                    format!("Added General Scene Comment #{}", added.id),
                    json!({
                        "comment_id": added.id,
                        "is_general": true,
                        "object_id": 0,
                        "object_name": added.object_name,
                    }),
                )
            }
        }

        "select_comment_region" | "focus_comment" => {
            let Some(cid) = args
                .get("comment_id")
                .or_else(|| args.get("id"))
                .and_then(|v| v.as_u64())
            else {
                return IpcResponse::error("Missing 'comment_id' integer argument");
            };
            if let Some(wp) = scene.focus_comment(cid) {
                if args
                    .get("focus_camera")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true)
                {
                    camera.target = wp;
                }
                let comment = scene.comments.iter().find(|c| c.id == cid).map(|c| comment_for_agent(scene, c));
                ui_state.status_message = format!("AI focused Comment #{cid}");
                IpcResponse::success(
                    format!(
                        "Selected object and restored highlighted face region for Comment #{cid}"
                    ),
                    json!({
                        "comment_id": cid,
                        "world_anchor": wp.to_array(),
                        "comment": comment,
                    }),
                )
            } else {
                IpcResponse::error(format!(
                    "Comment #{cid} could not be focused; it may need reattachment"
                ))
            }
        }

        "resolve_comment" => {
            let Some(cid) = args
                .get("comment_id")
                .or_else(|| args.get("id"))
                .and_then(|v| v.as_u64())
            else {
                return IpcResponse::error("Missing 'comment_id' integer argument");
            };
            let resolved = args
                .get("resolved")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let reply = args
                .get("reply")
                .or_else(|| args.get("agent_reply"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            if scene.pending_revision_for(cid).is_some() {
                return IpcResponse::error(
                    "Submit and review the linked revision instead of resolving its comment directly",
                );
            }
            if let Some(c) = scene.comments.iter_mut().find(|c| c.id == cid) {
                c.resolved = resolved;
                c.status = if resolved {
                    crate::scene::CommentStatus::Accepted
                } else {
                    crate::scene::CommentStatus::Open
                };
                if let Some(r) = reply {
                    c.answer(&r);
                }
                let updated = c.clone();
                // Clear face highlight if resolved
                if resolved {
                    if !updated.targets.is_empty() {
                        for t in &updated.targets {
                            if let Some(obj) =
                                scene.objects.iter_mut().find(|o| o.id == t.object_id)
                            {
                                obj.mesh.clear_selection();
                            }
                        }
                    } else if let Some(obj) =
                        scene.objects.iter_mut().find(|o| o.id == updated.object_id)
                    {
                        obj.mesh.clear_selection();
                    }
                    scene.pending_anchor = None;
                    if updated.volume.is_some() && scene.active_comment_id == Some(cid) {
                        scene.selection_volume = None;
                    }
                }
                ui_state.status_message = format!(
                    "AI {} Comment #{cid}",
                    if resolved { "resolved" } else { "updated" }
                );
                IpcResponse::success(
                    format!("Updated Comment #{cid} (resolved={resolved})"),
                    json!({
                        "comment_id": updated.id,
                        "object_id": updated.object_id,
                        "resolved": updated.resolved,
                        "agent_reply": updated.agent_reply,
                    }),
                )
            } else {
                IpcResponse::error(format!("Comment #{cid} not found"))
            }
        }

        other => crate::agent_tools::dispatch(
            req,
            scene,
            camera,
            history,
            ui_state,
            shading,
            show_wireframe,
            show_grid,
        )
        .or_else(|| crate::library::dispatch(req, scene, history, ui_state))
        .unwrap_or_else(|| IpcResponse::error(crate::tool_check::unknown_tool(other))),
    }
}

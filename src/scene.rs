use crate::camera::Ray;
use crate::mesh::{EditElementMode, Mesh, RayHit, Shared};
use crate::voxel::VoxelGrid;
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InteractionMode {
    Object,
    EditMesh(EditElementMode),
    Sculpt,
    Voxel,
}

impl InteractionMode {
    pub fn label(&self) -> &'static str {
        match self {
            InteractionMode::Object => "Pin & Region Select",
            InteractionMode::EditMesh(_) => "Paint Section (Brush)",
            InteractionMode::Sculpt => "Sculpt Mode (AI)",
            InteractionMode::Voxel => "Voxel Mode (AI)",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation_deg: Vec3,
    pub scale: Vec3,
    /// Local-space pivot point around which rotation and scale occur.
    #[serde(default)]
    pub pivot: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation_deg: Vec3::ZERO,
            scale: Vec3::ONE,
            pivot: Vec3::ZERO,
        }
    }
}

impl Transform {
    pub fn rotation_quat(&self) -> Quat {
        Quat::from_euler(
            EulerRot::XYZ,
            self.rotation_deg.x.to_radians(),
            self.rotation_deg.y.to_radians(),
            self.rotation_deg.z.to_radians(),
        )
    }

    pub fn matrix(&self) -> Mat4 {
        let base = Mat4::from_scale_rotation_translation(self.scale, self.rotation_quat(), self.translation);
        if self.pivot == Vec3::ZERO {
            base
        } else {
            base * Mat4::from_translation(-self.pivot)
        }
    }

    pub fn inverse_matrix(&self) -> Mat4 {
        self.matrix().inverse()
    }

    pub fn transform_ray_to_local(&self, world_ray: &Ray) -> Ray {
        let inv = self.inverse_matrix();
        let local_origin = inv.transform_point3(world_ray.origin);
        let local_dir = inv.transform_vector3(world_ray.direction);
        Ray::new(local_origin, local_dir)
    }

    /// Reconstruct a `Transform` from a matrix `m` while preserving the given `pivot`.
    pub fn from_matrix_with_pivot(m: Mat4, pivot: Vec3) -> Self {
        let adjusted = if pivot == Vec3::ZERO {
            m
        } else {
            m * Mat4::from_translation(pivot)
        };
        let (scale, rot, translation) = adjusted.to_scale_rotation_translation();
        let (rx, ry, rz) = rot.to_euler(EulerRot::XYZ);
        Self {
            translation,
            rotation_deg: Vec3::new(rx.to_degrees(), ry.to_degrees(), rz.to_degrees()),
            scale,
            pivot,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ProceduralPattern {
    #[default]
    None,
    Checker,
    Bricks,
    StoneBlocks,
    WoodGrain,
    MarbleVeins,
    HexGrid,
    RuneCircuit,
}

impl ProceduralPattern {
    pub fn label(&self) -> &'static str {
        match self {
            ProceduralPattern::None => "Solid / Vertex Color",
            ProceduralPattern::Checker => "Checker Tiles",
            ProceduralPattern::Bricks => "Masonry Bricks",
            ProceduralPattern::StoneBlocks => "Ashlar Stone Blocks",
            ProceduralPattern::WoodGrain => "Wood Grain",
            ProceduralPattern::MarbleVeins => "Veined Marble",
            ProceduralPattern::HexGrid => "Arcane Hex Grid",
            ProceduralPattern::RuneCircuit => "Rune Circuit Lines",
        }
    }

    pub fn shader_id(&self) -> f32 {
        match self {
            ProceduralPattern::None => 0.0,
            ProceduralPattern::Checker => 1.0,
            ProceduralPattern::Bricks => 2.0,
            ProceduralPattern::StoneBlocks => 3.0,
            ProceduralPattern::WoodGrain => 4.0,
            ProceduralPattern::MarbleVeins => 5.0,
            ProceduralPattern::HexGrid => 6.0,
            ProceduralPattern::RuneCircuit => 7.0,
        }
    }

    pub fn from_name(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "checker" | "tiles" | "checkerboard" => ProceduralPattern::Checker,
            "brick" | "bricks" | "masonry" => ProceduralPattern::Bricks,
            "stone" | "stone_blocks" | "ashlar" | "cobble" => ProceduralPattern::StoneBlocks,
            "wood" | "wood_grain" | "timber" => ProceduralPattern::WoodGrain,
            "marble" | "marble_veins" | "veins" => ProceduralPattern::MarbleVeins,
            "hex" | "hex_grid" | "hexagon" => ProceduralPattern::HexGrid,
            "rune" | "circuit" | "rune_circuit" | "tech" => ProceduralPattern::RuneCircuit,
            _ => ProceduralPattern::None,
        }
    }

    pub fn all() -> &'static [ProceduralPattern] {
        &[
            ProceduralPattern::None,
            ProceduralPattern::Checker,
            ProceduralPattern::Bricks,
            ProceduralPattern::StoneBlocks,
            ProceduralPattern::WoodGrain,
            ProceduralPattern::MarbleVeins,
            ProceduralPattern::HexGrid,
            ProceduralPattern::RuneCircuit,
        ]
    }
}

fn default_secondary_color() -> [f32; 3] {
    [0.25, 0.25, 0.28]
}

fn default_texture_scale() -> f32 {
    2.5
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SceneObject {
    pub id: u64,
    pub name: String,
    pub visible: bool,
    pub locked: bool,
    pub transform: Transform,
    pub mesh: Mesh,
    pub voxel_grid: Option<VoxelGrid>,
    pub color: [f32; 3],
    pub roughness: f32,
    pub metallic: f32,
    pub flat_shading: bool,
    #[serde(default)]
    pub pattern: ProceduralPattern,
    #[serde(default = "default_secondary_color")]
    pub secondary_color: [f32; 3],
    #[serde(default = "default_texture_scale")]
    pub texture_scale: f32,
    #[serde(default)]
    pub emission_color: [f32; 3],
    #[serde(default)]
    pub emission_strength: f32,
    /// Images projected onto the part (titles, labels, signs), lowest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub textures: Vec<crate::texture::TextureLayer>,
    /// Optional parent object ID for hierarchical transforms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<u64>,
    /// Optional master object ID when this part is a linked mesh instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_of: Option<u64>,
}

/// Compute the world transform matrix of `obj` within `objects`, walking its `parent_id` chain
/// safely (cycle-guarded). Fast path when `parent_id` is `None`.
pub fn world_matrix_in(objects: &[SceneObject], obj: &SceneObject) -> Mat4 {
    let Some(mut pid) = obj.parent_id else {
        return obj.transform.matrix();
    };
    let mut chain = vec![obj.transform.matrix()];
    let mut visited = [0u64; 64];
    visited[0] = obj.id;
    let mut depth = 1usize;
    while depth < 64 {
        if visited[..depth].contains(&pid) {
            break;
        }
        let Some(parent) = objects.iter().find(|o| o.id == pid) else {
            break;
        };
        chain.push(parent.transform.matrix());
        visited[depth] = parent.id;
        depth += 1;
        match parent.parent_id {
            Some(next) => pid = next,
            None => break,
        }
    }
    let mut acc = Mat4::IDENTITY;
    for m in chain.into_iter().rev() {
        acc *= m;
    }
    acc
}

/// Same as `world_matrix_in`, for slices of `&SceneObject` (used by glTF export & baking).
pub fn world_matrix_in_refs(objects: &[&SceneObject], obj: &SceneObject) -> Mat4 {
    let Some(mut pid) = obj.parent_id else {
        return obj.transform.matrix();
    };
    let mut chain = vec![obj.transform.matrix()];
    let mut visited = [0u64; 64];
    visited[0] = obj.id;
    let mut depth = 1usize;
    while depth < 64 {
        if visited[..depth].contains(&pid) {
            break;
        }
        let Some(parent) = objects.iter().copied().find(|o| o.id == pid) else {
            break;
        };
        chain.push(parent.transform.matrix());
        visited[depth] = parent.id;
        depth += 1;
        match parent.parent_id {
            Some(next) => pid = next,
            None => break,
        }
    }
    let mut acc = Mat4::IDENTITY;
    for m in chain.into_iter().rev() {
        acc *= m;
    }
    acc
}

/// Whether `obj` and all of its ancestors are visible.
pub fn is_visible_in(objects: &[SceneObject], obj: &SceneObject) -> bool {
    if !obj.visible {
        return false;
    }
    let Some(mut pid) = obj.parent_id else {
        return true;
    };
    let mut visited = [0u64; 64];
    visited[0] = obj.id;
    let mut depth = 1usize;
    while depth < 64 {
        if visited[..depth].contains(&pid) {
            break;
        }
        let Some(parent) = objects.iter().find(|o| o.id == pid) else {
            break;
        };
        if !parent.visible {
            return false;
        }
        visited[depth] = parent.id;
        depth += 1;
        match parent.parent_id {
            Some(next) => pid = next,
            None => break,
        }
    }
    true
}

impl SceneObject {
    pub fn new_mesh(id: u64, name: impl Into<String>, mesh: Mesh, color: [f32; 3]) -> Self {
        Self {
            id,
            name: name.into(),
            visible: true,
            locked: false,
            transform: Transform::default(),
            mesh,
            voxel_grid: None,
            color,
            roughness: 0.45,
            metallic: 0.05,
            flat_shading: false,
            pattern: ProceduralPattern::None,
            secondary_color: [color[0] * 0.45, color[1] * 0.45, color[2] * 0.48],
            texture_scale: 2.5,
            emission_color: color,
            emission_strength: 0.0,
            textures: Vec::new(),
            parent_id: None,
            instance_of: None,
        }
    }

    pub fn new_voxel(id: u64, name: impl Into<String>, grid: VoxelGrid, color: [f32; 3]) -> Self {
        let mesh = grid.extract_mesh();
        Self {
            id,
            name: name.into(),
            visible: true,
            locked: false,
            transform: Transform::default(),
            mesh,
            voxel_grid: Some(grid),
            color,
            roughness: 0.55,
            metallic: 0.0,
            flat_shading: false,
            pattern: ProceduralPattern::None,
            secondary_color: [color[0] * 0.45, color[1] * 0.45, color[2] * 0.48],
            texture_scale: 2.5,
            emission_color: color,
            emission_strength: 0.0,
            textures: Vec::new(),
            parent_id: None,
            instance_of: None,
        }
    }

    pub fn rebuild_voxel_mesh(&mut self) {
        if let Some(grid) = &self.voxel_grid {
            self.mesh = grid.extract_mesh();
        }
    }
}

#[derive(Clone, Debug)]
pub struct WorldRayHit {
    pub object_idx: usize,
    pub world_point: Vec3,
    pub world_normal: Vec3,
    pub local_hit: RayHit,
    pub world_distance: f32,
}

/// A world-space box the user places to mark a region. Unlike face indices it survives
/// topology changes and can mark empty space ("add something here").
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SelectionVolume {
    pub center: Vec3,
    pub half_extents: Vec3,
    #[serde(default)]
    pub label: String,
}

impl SelectionVolume {
    pub const MIN_HALF: f32 = 0.005;

    pub fn new(center: Vec3, half_extents: Vec3) -> Self {
        Self {
            center,
            half_extents: half_extents.abs().max(Vec3::splat(Self::MIN_HALF)),
            label: String::new(),
        }
    }

    pub fn from_min_max(a: Vec3, b: Vec3) -> Self {
        let (min, max) = (a.min(b), a.max(b));
        Self::new((min + max) * 0.5, (max - min) * 0.5)
    }

    pub fn min(&self) -> Vec3 {
        self.center - self.half_extents
    }

    pub fn max(&self) -> Vec3 {
        self.center + self.half_extents
    }

    pub fn contains(&self, p: Vec3) -> bool {
        p.cmpge(self.min()).all() && p.cmple(self.max()).all()
    }

    pub fn corners(&self) -> [Vec3; 8] {
        let (a, b) = (self.min(), self.max());
        [
            Vec3::new(a.x, a.y, a.z),
            Vec3::new(b.x, a.y, a.z),
            Vec3::new(b.x, a.y, b.z),
            Vec3::new(a.x, a.y, b.z),
            Vec3::new(a.x, b.y, a.z),
            Vec3::new(b.x, b.y, a.z),
            Vec3::new(b.x, b.y, b.z),
            Vec3::new(a.x, b.y, b.z),
        ]
    }

    /// Corner index pairs of the 12 edges.
    pub const EDGES: [(usize, usize); 12] = [
        (0, 1), (1, 2), (2, 3), (3, 0),
        (4, 5), (5, 6), (6, 7), (7, 4),
        (0, 4), (1, 5), (2, 6), (3, 7),
    ];

    /// Centre of the face on `axis` (0..3), on the positive or negative side.
    pub fn face_handle(&self, axis: usize, positive: bool) -> Vec3 {
        let mut p = self.center;
        p[axis] += if positive { self.half_extents[axis] } else { -self.half_extents[axis] };
        p
    }

    /// Move one face along its axis to `value`, keeping the opposite face in place.
    pub fn move_face(&mut self, axis: usize, positive: bool, value: f32) {
        let (mut lo, mut hi) = (self.min()[axis], self.max()[axis]);
        if positive {
            hi = value.max(lo + 2.0 * Self::MIN_HALF);
        } else {
            lo = value.min(hi - 2.0 * Self::MIN_HALF);
        }
        self.center[axis] = (lo + hi) * 0.5;
        self.half_extents[axis] = (hi - lo) * 0.5;
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommentTargetSection {
    /// Name the user gave this region (e.g. "left tower roof"); empty when unnamed.
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub topology_hash: Option<u64>,
    #[serde(default)]
    pub face_signatures: Vec<u64>,
    pub object_id: u64,
    pub object_name: String,
    pub world_anchor: Vec3,
    pub local_anchor: Vec3,
    pub surface_normal: Vec3,
    pub selected_faces: Vec<usize>,
    pub local_bounds_min: Vec3,
    pub local_bounds_max: Vec3,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommentStatus {
    #[default]
    Open,
    InProgress,
    ReadyForReview,
    Accepted,
}
impl CommentStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "Open",
            Self::InProgress => "In progress",
            Self::ReadyForReview => "Ready for review",
            Self::Accepted => "Accepted",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommentReply {
    pub author: String,
    pub text: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedSelection {
    pub name: String,
    pub targets: Vec<CommentTargetSection>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedView {
    pub name: String,
    pub camera: crate::camera::OrbitCamera,
}
fn default_project_name() -> String {
    "Untitled project".into()
}
fn default_units() -> String {
    "m".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SpatialComment {
    #[serde(default)]
    pub status: CommentStatus,
    #[serde(default)]
    pub replies: Vec<CommentReply>,
    pub id: u64,
    #[serde(default)]
    pub is_general: bool,
    pub object_id: u64,
    pub object_name: String,
    pub world_anchor: Vec3,
    pub local_anchor: Vec3,
    pub surface_normal: Vec3,
    pub selection_radius: f32,
    pub selected_faces: Vec<usize>,
    pub local_bounds_min: Vec3,
    pub local_bounds_max: Vec3,
    #[serde(default)]
    pub targets: Shared<Vec<CommentTargetSection>>,
    /// World-space box marking the region. When present the comment follows the box, so it
    /// never needs reattachment and may cover empty space.
    #[serde(default)]
    pub volume: Option<SelectionVolume>,
    pub comment: String,
    pub resolved: bool,
    pub agent_reply: Option<String>,
    /// Still being written by the user; hidden from agents until sent.
    #[serde(default)]
    pub draft: bool,
    /// Reference images (absolute paths) the user attached for the agent.
    #[serde(default)]
    pub attachments: Vec<String>,
}

fn default_next_comment_id() -> u64 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scene {
    #[serde(default = "default_project_name")]
    pub project_name: String,
    #[serde(default)]
    pub project_path: Option<String>,
    #[serde(default)]
    pub last_camera: Option<crate::camera::OrbitCamera>,
    #[serde(default = "default_units")]
    pub units: String,
    #[serde(default)]
    pub revisions: Vec<crate::review::Revision>,
    #[serde(default = "default_next_comment_id")]
    pub next_revision_id: u64,
    #[serde(default)]
    pub saved_selections: Vec<SavedSelection>,
    #[serde(default)]
    pub saved_views: Vec<SavedView>,
    /// Incremented each time the user sends comments to the agent (`wait_for_feedback`).
    #[serde(default)]
    pub feedback_batch: u64,
    #[serde(skip)]
    pub preview_revision: Option<(u64, bool)>,
    #[serde(skip)]
    pub highlight_changes: bool,
    #[serde(skip)]
    pub clip_plane: Option<[f32; 4]>,
    /// Identifies which project this in-memory scene belongs to. Bumped whenever a different
    /// project replaces the scene, so undo can tell "same project, earlier state" apart from
    /// "a different project" even when neither has a file path yet.
    #[serde(skip)]
    pub project_generation: u64,
    pub objects: Vec<SceneObject>,
    pub selected_object: Option<usize>,
    pub next_id: u64,
    pub mode: InteractionMode,
    #[serde(default)]
    pub comments: Vec<SpatialComment>,
    #[serde(default = "default_next_comment_id")]
    pub next_comment_id: u64,
    #[serde(default)]
    pub active_comment_id: Option<u64>,
    /// Tracks the latest clicked/painted surface anchor `(object_id, world_point, local_point, world_normal)`
    #[serde(default)]
    pub pending_anchor: Option<(u64, Vec3, Vec3, Vec3)>,
    /// The 3D box selector, when placed.
    #[serde(default)]
    pub selection_volume: Option<SelectionVolume>,
    /// Names for the current selection's regions, keyed by (object id, lowest face index).
    #[serde(skip)]
    pub region_labels: std::collections::HashMap<(u64, usize), String>,
    #[serde(skip)]
    comment_cache: CommentCache,
}

/// Where a comment currently sits on the model, resolved from its stored targets.
#[derive(Debug)]
pub struct CommentGeometry {
    pub needs_reattachment: bool,
    /// World-space point the comment's badge is drawn at.
    pub anchor: Vec3,
    /// World anchor and surface normal of each target, in `SpatialComment::targets` order.
    pub pins: Vec<(Vec3, Vec3)>,
}

/// Per-comment `CommentGeometry`, keyed by comment id with a stamp of what it was derived from.
/// Resolving a comment walks every targeted face, and the viewport asks for it every frame.
#[derive(Default)]
struct CommentCache(std::sync::Mutex<std::collections::HashMap<u64, (u64, std::sync::Arc<CommentGeometry>)>>);

impl Clone for CommentCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for CommentCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CommentCache")
    }
}

impl Default for Scene {
    fn default() -> Self {
        let mut scene = Self {
            project_name: "Untitled project".into(),
            project_path: None,
            last_camera: None,
            units: default_units(),
            revisions: Vec::new(),
            next_revision_id: 1,
            saved_selections: Vec::new(),
            saved_views: Vec::new(),
            feedback_batch: 0,
            preview_revision: None,
            highlight_changes: false,
            clip_plane: None,
            project_generation: 0,
            objects: Vec::new(),
            selected_object: None,
            next_id: 1,
            mode: InteractionMode::Object,
            comments: Vec::new(),
            next_comment_id: 1,
            active_comment_id: None,
            pending_anchor: None,
            selection_volume: None,
            region_labels: Default::default(),
            comment_cache: Default::default(),
        };
        // Start with a high-detail Sculpt/Voxel Sphere and a Reference Cube or single default sculptable sphere
        let grid = VoxelGrid::new_sphere(32, 3.2, 1.15);
        scene.add_voxel_object("Voxel Clay Sphere", grid, [0.85, 0.72, 0.62]);
        scene
    }
}

impl Scene {
    /// Prepare a blank project for switching, with a separate undo history generation.
    pub fn new_project(&self, name: &str) -> Scene {
        let mut fresh = Scene::empty();
        let name = name.trim();
        if !name.is_empty() {
            fresh.project_name = name.to_string();
        }
        fresh.project_generation = self.project_generation + 1;
        fresh
    }

    pub fn empty() -> Self {
        // Avoid constructing the default voxel object for display snapshots.
        Self {
            project_name: "Untitled project".into(),
            project_path: None,
            last_camera: None,
            units: default_units(),
            revisions: Vec::new(),
            next_revision_id: 1,
            saved_selections: Vec::new(),
            saved_views: Vec::new(),
            feedback_batch: 0,
            preview_revision: None,
            highlight_changes: false,
            clip_plane: None,
            project_generation: 0,
            objects: Vec::new(),
            selected_object: None,
            next_id: 1,
            mode: InteractionMode::Object,
            comments: Vec::new(),
            next_comment_id: 1,
            active_comment_id: None,
            pending_anchor: None,
            selection_volume: None,
            region_labels: Default::default(),
            comment_cache: Default::default(),
        }
    }

    pub fn validate(&mut self) -> Result<(), String> {
        fn check(objects: &[SceneObject]) -> Result<(), String> {
            let mut ids = std::collections::HashSet::new();
            for o in objects {
                if !ids.insert(o.id) {
                    return Err("Duplicate object IDs in project".into());
                }
                if o.mesh.positions.iter().any(|p| !p.is_finite())
                    || o.mesh
                        .faces
                        .iter()
                        .any(|f| f.len() < 3 || f.iter().any(|&v| v >= o.mesh.positions.len()))
                {
                    return Err(format!("Invalid mesh in '{}'", o.name));
                }
                if let Some(grid) = &o.voxel_grid {
                    let count = grid.dims.iter().try_fold(1usize, |n, &d| {
                        if (2..=512).contains(&d) {
                            n.checked_mul(d)
                        } else {
                            None
                        }
                    });
                    if count != Some(grid.sdf.len())
                        || grid.sdf.len() != grid.colors.len()
                        || !grid.voxel_size.is_finite()
                        || grid.voxel_size <= 0.0
                    {
                        return Err("Invalid voxel grid".into());
                    }
                }
                if o.textures.len() > crate::texture::MAX_LAYERS {
                    return Err(format!("Too many texture layers on '{}'", o.name));
                }
                for layer in &o.textures {
                    layer.validate()?;
                }
                if !o.transform.rotation_deg.is_finite()
                    || !o.transform.translation.is_finite()
                    || !o.transform.scale.is_finite()
                    || o.transform.scale.abs().min_element() < 1e-8
                {
                    return Err("Invalid object transform".into());
                }
            }
            Ok(())
        }
        check(&self.objects)?;
        for r in &self.revisions {
            check(&r.before)?;
            if let Some(after) = &r.after {
                check(after)?;
            }
        }
        self.selected_object = self.selected_object.filter(|&i| i < self.objects.len());
        self.next_id = self.next_id.max(
            self.objects
                .iter()
                .map(|o| o.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1),
        );
        self.next_comment_id = self.next_comment_id.max(
            self.comments
                .iter()
                .map(|c| c.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1),
        );
        self.next_revision_id = self.next_revision_id.max(
            self.revisions
                .iter()
                .map(|r| r.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1),
        );
        for o in &mut self.objects {
            o.mesh.selected_faces.retain(|&i| i < o.mesh.faces.len());
            o.mesh.recalculate_normals();
        }
        for c in &mut self.comments {
            if c.resolved {
                c.status = CommentStatus::Accepted;
            }
        }
        // Migrates full-scene revision snapshots from older projects.
        self.sync_instances();
        self.prune_revision_geometry();
        Ok(())
    }

    /// Unsent comments the user is still writing.
    pub fn draft_count(&self) -> usize {
        self.comments.iter().filter(|c| c.draft && !c.resolved).count()
    }

    /// Release all draft comments to the agent as one batch. Returns how many were sent.
    pub fn send_drafts(&mut self) -> usize {
        self.publish_drafts(None)
    }

    /// Publish just one comment without exposing any other unfinished feedback.
    pub fn send_draft(&mut self, id: u64) -> bool {
        self.publish_drafts(Some(id)) == 1
    }

    fn publish_drafts(&mut self, only: Option<u64>) -> usize {
        let mut sent = 0;
        for c in &mut self.comments {
            if c.draft && !c.resolved && only.is_none_or(|id| id == c.id) {
                c.draft = false;
                sent += 1;
            }
        }
        if sent > 0 {
            self.feedback_batch += 1;
        }
        sent
    }

    pub fn set_comment_status(&mut self, id: u64, status: CommentStatus) -> Result<(), String> {
        let c = self
            .comments
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or("Comment not found")?;
        c.status = status;
        c.resolved = status == CommentStatus::Accepted;
        Ok(())
    }

    pub fn unit_factor(&self) -> f32 {
        match self.units.as_str() {
            "mm" => 1000.0,
            "cm" => 100.0,
            "in" => 39.37008,
            _ => 1.0,
        }
    }

    pub fn target_faces(&self, target: &CommentTargetSection) -> Option<Vec<usize>> {
        let obj = self.objects.iter().find(|o| o.id == target.object_id)?;
        Self::target_faces_on(obj, target).map(|faces| faces.into_owned())
    }

    /// Faces of `obj` that `target` refers to now; borrowed when the stored indices still apply.
    fn target_faces_on<'a>(
        obj: &SceneObject,
        target: &'a CommentTargetSection,
    ) -> Option<std::borrow::Cow<'a, [usize]>> {
        use std::borrow::Cow;
        if target.selected_faces.is_empty() {
            return Some(Cow::Borrowed(&[]));
        }
        if target.topology_hash == Some(obj.mesh.topology_hash())
            && target
                .selected_faces
                .iter()
                .all(|&i| i < obj.mesh.faces.len())
        {
            return Some(Cow::Borrowed(&target.selected_faces));
        }
        if target.face_signatures.len() != target.selected_faces.len() {
            return None;
        }
        obj.mesh
            .remap_face_signatures(&target.face_signatures)
            .map(Cow::Owned)
    }

    /// Resolved position of `comment` on the current geometry, cached until the comment's
    /// targets or any part's geometry or transform change. Selection changes do not affect it.
    pub fn comment_geometry(&self, comment: &SpatialComment) -> std::sync::Arc<CommentGeometry> {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        let bits = |v: Vec3| v.to_array().map(f32::to_bits);
        comment.is_general.hash(&mut h);
        bits(comment.world_anchor).hash(&mut h);
        comment.volume.as_ref().map(|v| bits(v.center)).hash(&mut h);
        comment.targets.generation().hash(&mut h);
        for o in &self.objects {
            o.id.hash(&mut h);
            o.mesh.geometry_stamp().hash(&mut h);
            self.world_matrix_of(o).to_cols_array().map(f32::to_bits).hash(&mut h);
        }
        let stamp = h.finish();

        let mut cache = self.comment_cache.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((key, geometry)) = cache.get(&comment.id) {
            if *key == stamp {
                return geometry.clone();
            }
        }
        let geometry = std::sync::Arc::new(self.compute_comment_geometry(comment));
        if cache.len() > self.comments.len() + 8 {
            cache.retain(|id, _| self.comments.iter().any(|c| c.id == *id));
        }
        cache.insert(comment.id, (stamp, geometry.clone()));
        geometry
    }

    fn compute_comment_geometry(&self, comment: &SpatialComment) -> CommentGeometry {
        let by_id: std::collections::HashMap<u64, &SceneObject> =
            self.objects.iter().map(|o| (o.id, o)).collect();
        let mut missing = false;
        let mut anchor_sum = Vec3::ZERO;
        let mut resolved_count = 0;
        let mut pins = Vec::with_capacity(comment.targets.len());
        for t in &comment.targets {
            let resolved = by_id
                .get(&t.object_id)
                .and_then(|obj| Self::target_faces_on(obj, t).map(|faces| (*obj, faces)));
            let Some((obj, faces)) = resolved else {
                missing = true;
                pins.push((t.world_anchor, t.surface_normal));
                continue;
            };
            let model = self.world_matrix_of(obj);
            let (local, normal) = if faces.is_empty() {
                (t.local_anchor, t.surface_normal)
            } else {
                let mut center = Vec3::ZERO;
                let mut normal = Vec3::ZERO;
                for &fi in faces.iter() {
                    center += obj.mesh.face_center(fi);
                    normal += obj.mesh.face_normal(fi);
                }
                let normal = model
                    .inverse()
                    .transpose()
                    .transform_vector3(normal.normalize_or_zero())
                    .normalize_or_zero();
                (center / faces.len() as f32, normal)
            };
            let world = model.transform_point3(local);
            anchor_sum += world;
            resolved_count += 1;
            pins.push((world, normal));
        }
        let anchor = if resolved_count == 0 {
            comment.volume.as_ref().map_or(comment.world_anchor, |v| v.center)
        } else {
            anchor_sum / resolved_count as f32
        };
        CommentGeometry {
            needs_reattachment: !comment.is_general
                && comment.volume.is_none()
                && (comment.targets.is_empty() || missing),
            anchor,
            pins,
        }
    }

    pub fn refreshed_target(&self, target: &CommentTargetSection) -> Option<CommentTargetSection> {
        let faces = self.target_faces(target)?;
        let object = self.objects.iter().find(|o| o.id == target.object_id)?;
        let mut result = target.clone();
        result.topology_hash = Some(object.mesh.topology_hash());
        result.face_signatures = faces
            .iter()
            .map(|&i| object.mesh.face_signature(i))
            .collect();
        if !faces.is_empty() {
            let mut min = Vec3::splat(f32::MAX);
            let mut max = Vec3::splat(f32::MIN);
            let mut center = Vec3::ZERO;
            let mut normal = Vec3::ZERO;
            for &fi in &faces {
                center += object.mesh.face_center(fi);
                normal += object.mesh.face_normal(fi);
                for &vi in &object.mesh.faces[fi] {
                    min = min.min(object.mesh.positions[vi]);
                    max = max.max(object.mesh.positions[vi]);
                }
            }
            result.local_anchor = center / faces.len() as f32;
            result.local_bounds_min = min;
            result.local_bounds_max = max;
            result.surface_normal = object
                .transform
                .matrix()
                .inverse()
                .transpose()
                .transform_vector3(normal.normalize_or_zero())
                .normalize_or_zero();
        }
        result.world_anchor = object
            .transform
            .matrix()
            .transform_point3(result.local_anchor);
        result.object_name = object.name.clone();
        result.selected_faces = faces;
        Some(result)
    }

    pub fn comment_needs_reattachment(&self, comment: &SpatialComment) -> bool {
        // Cheap answers first; only a comment with face targets needs resolving.
        !comment.is_general
            && comment.volume.is_none()
            && (comment.targets.is_empty() || self.comment_geometry(comment).needs_reattachment)
    }

    pub fn reattach_comment(&mut self, id: u64, radius: f32) -> Result<(), String> {
        let targets = self.collect_current_target_sections(radius);
        let first = targets
            .first()
            .ok_or("Select a replacement region first")?
            .clone();
        let c = self
            .comments
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or("Comment not found")?;
        c.is_general = false;
        c.object_id = first.object_id;
        c.object_name = first.object_name.clone();
        c.local_anchor = first.local_anchor;
        c.world_anchor = first.world_anchor;
        c.surface_normal = first.surface_normal;
        c.selected_faces = first.selected_faces.clone();
        c.local_bounds_min = first.local_bounds_min;
        c.local_bounds_max = first.local_bounds_max;
        c.targets = targets.into();
        Ok(())
    }

    pub fn current_comment_anchor(&self, comment: &SpatialComment) -> Vec3 {
        if comment.targets.is_empty() {
            comment.volume.as_ref().map_or(comment.world_anchor, |v| v.center)
        } else {
            self.comment_geometry(comment).anchor
        }
    }

    pub fn restore_targets(&mut self, targets: &[CommentTargetSection]) -> Result<(), String> {
        let selections: Option<Vec<_>> = targets
            .iter()
            .map(|t| self.target_faces(t).map(|faces| (t.object_id, faces)))
            .collect();
        let selections = selections
            .ok_or("Geometry changed: select the intended region and reattach this comment")?;
        self.clear_all_selections();
        self.selected_object = None;
        for (id, faces) in selections {
            if let Some(i) = self.objects.iter().position(|o| o.id == id) {
                self.selected_object = Some(i);
                self.objects[i].visible = true;
                self.objects[i].mesh.selected_faces.extend(faces);
                self.objects[i].mesh.bump_version();
            }
        }
        Ok(())
    }

    pub fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn add_mesh_object(
        &mut self,
        name: impl Into<String>,
        mesh: Mesh,
        color: [f32; 3],
    ) -> usize {
        let id = self.alloc_id();
        let obj = SceneObject::new_mesh(id, name, mesh, color);
        self.objects.push(obj);
        let idx = self.objects.len() - 1;
        self.selected_object = Some(idx);
        idx
    }

    pub fn add_voxel_object(
        &mut self,
        name: impl Into<String>,
        grid: VoxelGrid,
        color: [f32; 3],
    ) -> usize {
        let id = self.alloc_id();
        let obj = SceneObject::new_voxel(id, name, grid, color);
        self.objects.push(obj);
        let idx = self.objects.len() - 1;
        self.selected_object = Some(idx);
        idx
    }

    pub fn active_object(&self) -> Option<&SceneObject> {
        self.selected_object.and_then(|i| self.objects.get(i))
    }

    pub fn active_object_mut(&mut self) -> Option<&mut SceneObject> {
        self.selected_object.and_then(|i| self.objects.get_mut(i))
    }

    pub fn duplicate_selected(&mut self) -> Option<usize> {
        let idx = self.selected_object?;
        let mut clone = self.objects.get(idx)?.clone();
        clone.id = self.alloc_id();
        clone.name = format!("{} Copy", clone.name);
        clone.transform.translation += Vec3::new(0.6, 0.0, 0.6);
        self.objects.push(clone);
        let new_idx = self.objects.len() - 1;
        self.selected_object = Some(new_idx);
        Some(new_idx)
    }

    pub fn delete_selected_object(&mut self) -> bool {
        let Some(idx) = self.selected_object else {
            return false;
        };
        if idx >= self.objects.len() {
            return false;
        }
        let id = self.objects[idx].id;
        let remove: std::collections::HashSet<u64> = [id].into_iter().collect();
        self.detach_before_delete(&remove);
        self.objects.remove(idx);
        if self.objects.is_empty() {
            self.selected_object = None;
        } else {
            self.selected_object = Some(idx.min(self.objects.len() - 1));
        }
        true
    }

    /// World transform matrix for an object (incorporating parent hierarchy and pivot).
    pub fn world_matrix_of(&self, obj: &SceneObject) -> Mat4 {
        world_matrix_in(&self.objects, obj)
    }

    pub fn world_matrix(&self, id: u64) -> Mat4 {
        self.objects
            .iter()
            .find(|o| o.id == id)
            .map(|o| self.world_matrix_of(o))
            .unwrap_or(Mat4::IDENTITY)
    }

    pub fn world_inverse_matrix_of(&self, obj: &SceneObject) -> Mat4 {
        self.world_matrix_of(obj).inverse()
    }

    pub fn transform_ray_to_object(&self, obj: &SceneObject, world_ray: &Ray) -> Ray {
        let inv = self.world_inverse_matrix_of(obj);
        Ray::new(
            inv.transform_point3(world_ray.origin),
            inv.transform_vector3(world_ray.direction),
        )
    }

    pub fn is_effectively_visible(&self, obj: &SceneObject) -> bool {
        is_visible_in(&self.objects, obj)
    }

    /// Returns true if `candidate_id` is `ancestor_id` or a descendant of `ancestor_id`.
    pub fn is_descendant(&self, candidate_id: u64, ancestor_id: u64) -> bool {
        let mut cur = Some(candidate_id);
        for _ in 0..64 {
            let Some(id) = cur else { return false };
            if id == ancestor_id {
                return true;
            }
            cur = self.objects.iter().find(|o| o.id == id).and_then(|o| o.parent_id);
        }
        false
    }

    /// Attach `child_id` to `parent_id` (or `None` to unparent). Rejects cycles.
    /// When `keep_world_transform` is true, updates the child's local transform so it does not move.
    pub fn set_parent(
        &mut self,
        child_id: u64,
        parent_id: Option<u64>,
        keep_world_transform: bool,
    ) -> Result<(), String> {
        let Some(cidx) = self.objects.iter().position(|o| o.id == child_id) else {
            return Err(format!("Object {child_id} not found"));
        };
        if let Some(pid) = parent_id {
            if !self.objects.iter().any(|o| o.id == pid) {
                return Err(format!("Parent object {pid} not found"));
            }
            if self.is_descendant(pid, child_id) {
                return Err("Cannot parent an object to itself or one of its descendants".into());
            }
        }
        if keep_world_transform {
            let old_world = self.world_matrix_of(&self.objects[cidx]);
            let parent_world = parent_id
                .map(|pid| self.world_matrix(pid))
                .unwrap_or(Mat4::IDENTITY);
            let local = parent_world.inverse() * old_world;
            let pivot = self.objects[cidx].transform.pivot;
            self.objects[cidx].transform = Transform::from_matrix_with_pivot(local, pivot);
        }
        self.objects[cidx].parent_id = parent_id;
        Ok(())
    }

    /// Set an object's local-space pivot. When `keep_world_position` is true, shifts `translation`
    /// so the part stays visually in the same place while rotating/scaling about the new pivot.
    pub fn set_pivot(
        &mut self,
        object_id: u64,
        new_pivot: Vec3,
        keep_world_position: bool,
    ) -> Result<(), String> {
        if !new_pivot.is_finite() {
            return Err("pivot must be a finite [x, y, z] triple".into());
        }
        let Some(idx) = self.objects.iter().position(|o| o.id == object_id) else {
            return Err(format!("Object {object_id} not found"));
        };
        let obj = &mut self.objects[idx];
        if keep_world_position {
            let old_local = obj.transform.matrix();
            obj.transform = Transform::from_matrix_with_pivot(old_local, new_pivot);
        } else {
            obj.transform.pivot = new_pivot;
        }
        Ok(())
    }

    /// Synchronize every linked mesh instance (`instance_of: Some(master_id)`) with its master's
    /// `Arc`-backed geometry buffers (zero-copy!). Clears dangling links if a master is missing.
    pub fn sync_instances(&mut self) {
        let mut updates: Vec<(usize, Option<Mesh>)> = Vec::new();
        for (i, obj) in self.objects.iter().enumerate() {
            let Some(mid) = obj.instance_of else { continue };
            if mid == obj.id {
                updates.push((i, None));
                continue;
            }
            let Some(master) = self.objects.iter().find(|o| o.id == mid) else {
                updates.push((i, None));
                continue;
            };
            if obj.mesh.geometry_stamp() != master.mesh.geometry_stamp()
                || obj.mesh.faces.len() != master.mesh.faces.len()
                || obj.mesh.positions.len() != master.mesh.positions.len()
            {
                updates.push((i, Some(master.mesh.clone())));
            }
        }
        for (i, mesh_opt) in updates {
            let obj = &mut self.objects[i];
            match mesh_opt {
                Some(mut m) => {
                    if m.faces.len() == obj.mesh.faces.len() {
                        m.selected_faces = obj.mesh.selected_faces.clone();
                    } else {
                        m.selected_faces.clear();
                    }
                    m.selected_vertices.clear();
                    m.selected_edges.clear();
                    obj.mesh = m;
                    obj.mesh.bump_version();
                    obj.voxel_grid = None;
                }
                None => {
                    obj.instance_of = None;
                }
            }
        }
    }

    /// Cleanly detach hierarchy children and promote linked instances before deleting `remove_ids`.
    pub fn detach_before_delete(&mut self, remove_ids: &std::collections::HashSet<u64>) {
        let mut reparents: Vec<(u64, Option<u64>)> = Vec::new();
        for o in &self.objects {
            if remove_ids.contains(&o.id) {
                continue;
            }
            if let Some(mut pid) = o.parent_id {
                if remove_ids.contains(&pid) {
                    let mut next_parent = None;
                    for _ in 0..64 {
                        let Some(p) = self.objects.iter().find(|x| x.id == pid) else {
                            break;
                        };
                        if !remove_ids.contains(&p.id) {
                            next_parent = Some(p.id);
                            break;
                        }
                        match p.parent_id {
                            Some(gp) => pid = gp,
                            None => break,
                        }
                    }
                    reparents.push((o.id, next_parent));
                }
            }
        }
        for (cid, new_pid) in reparents {
            let _ = self.set_parent(cid, new_pid, true);
        }

        let mut promotions: std::collections::HashMap<u64, u64> = std::collections::HashMap::new();
        for o in &self.objects {
            if remove_ids.contains(&o.id) {
                continue;
            }
            if let Some(mid) = o.instance_of {
                if remove_ids.contains(&mid) {
                    promotions.entry(mid).or_insert(o.id);
                }
            }
        }
        for o in &mut self.objects {
            if remove_ids.contains(&o.id) {
                continue;
            }
            if let Some(mid) = o.instance_of {
                if let Some(&promoted) = promotions.get(&mid) {
                    o.instance_of = if o.id == promoted { None } else { Some(promoted) };
                }
            }
        }
    }

    /// Raycast against all visible objects in the scene and return the closest hit in world space.
    pub fn raycast(&self, world_ray: &Ray) -> Option<WorldRayHit> {
        let mut best: Option<WorldRayHit> = None;

        for (i, obj) in self.objects.iter().enumerate() {
            if !self.is_effectively_visible(obj) {
                continue;
            }
            let model = self.world_matrix_of(obj);
            let inv = model.inverse();
            let local_ray = Ray::new(
                inv.transform_point3(world_ray.origin),
                inv.transform_vector3(world_ray.direction),
            );
            if let Some(local_hit) = obj.mesh.ray_intersect_filtered(&local_ray, |p| {
                self.clip_plane.is_none_or(|plane| {
                    let world = model.transform_point3(p);
                    Vec3::from_array([plane[0], plane[1], plane[2]]).dot(world) + plane[3] >= 0.0
                })
            }) {
                let world_pt = model.transform_point3(local_hit.point);
                let normal_mat = inv.transpose();
                let world_n = normal_mat
                    .transform_vector3(local_hit.normal)
                    .normalize_or_zero();
                let world_dist = (world_pt - world_ray.origin).length();

                if best
                    .as_ref()
                    .map_or(true, |b| world_dist < b.world_distance)
                {
                    best = Some(WorldRayHit {
                        object_idx: i,
                        world_point: world_pt,
                        world_normal: world_n,
                        local_hit,
                        world_distance: world_dist,
                    });
                }
            }
        }

        best
    }

    /// Raycast specifically against the currently selected object.
    pub fn raycast_active(&self, world_ray: &Ray) -> Option<WorldRayHit> {
        let idx = self.selected_object?;
        let obj = self.objects.get(idx)?;
        if !self.is_effectively_visible(obj) {
            return None;
        }
        let model = self.world_matrix_of(obj);
        let inv = model.inverse();
        let local_ray = Ray::new(
            inv.transform_point3(world_ray.origin),
            inv.transform_vector3(world_ray.direction),
        );
        let local_hit = obj.mesh.ray_intersect_filtered(&local_ray, |p| {
            self.clip_plane.is_none_or(|plane| {
                let world = model.transform_point3(p);
                Vec3::from_array([plane[0], plane[1], plane[2]]).dot(world) + plane[3] >= 0.0
            })
        })?;
        let world_pt = model.transform_point3(local_hit.point);
        let normal_mat = inv.transpose();
        let world_n = normal_mat
            .transform_vector3(local_hit.normal)
            .normalize_or_zero();
        let world_dist = (world_pt - world_ray.origin).length();

        Some(WorldRayHit {
            object_idx: idx,
            world_point: world_pt,
            world_normal: world_n,
            local_hit,
            world_distance: world_dist,
        })
    }

    /// Discard derived mesh data after a command invalidates the renderer cache.
    pub fn invalidate_mesh_caches(&self) {
        for obj in &self.objects {
            obj.mesh.invalidate_caches();
        }
    }

    /// Clears face/vertex/edge selections across all objects in the scene.
    pub fn clear_all_selections(&mut self) {
        for obj in &mut self.objects {
            if !obj.mesh.selected_faces.is_empty()
                || !obj.mesh.selected_vertices.is_empty()
                || !obj.mesh.selected_edges.is_empty()
            {
                obj.mesh.clear_selection();
            }
        }
        self.pending_anchor = None;
        self.region_labels.clear();
    }

    /// Faces of `obj` whose centre lies inside the world box `min`..`max`, in ascending order.
    fn object_faces_in_box(obj: &SceneObject, model: Mat4, visible: bool, min: Vec3, max: Vec3) -> Vec<usize> {
        if !visible {
            return Vec::new();
        }
        let (lo, hi) = obj.mesh.bounds();
        let mut wmin = Vec3::splat(f32::MAX);
        let mut wmax = Vec3::splat(f32::MIN);
        for i in 0..8 {
            let c = Vec3::new(
                if i & 1 == 0 { lo.x } else { hi.x },
                if i & 2 == 0 { lo.y } else { hi.y },
                if i & 4 == 0 { lo.z } else { hi.z },
            );
            let w = model.transform_point3(c);
            wmin = wmin.min(w);
            wmax = wmax.max(w);
        }
        // Parts whose bounds miss the box entirely.
        if wmin.cmpgt(max).any() || wmax.cmplt(min).any() {
            return Vec::new();
        }
        let faces = &obj.mesh.faces;
        // Parts wholly inside the box need no per-face test.
        if wmin.cmpge(min).all() && wmax.cmple(max).all() {
            return (0..faces.len()).filter(|&fi| faces[fi].len() >= 3).collect();
        }
        (0..faces.len())
            .filter(|&fi| {
                if faces[fi].len() < 3 {
                    return false;
                }
                let c = model.transform_point3(obj.mesh.face_center(fi));
                c.cmpge(min).all() && c.cmple(max).all()
            })
            .collect()
    }

    /// Faces of every visible part whose centre lies inside `volume`, per object index.
    pub fn faces_in_volume(
        &self,
        volume: &SelectionVolume,
    ) -> std::collections::HashMap<usize, std::collections::HashSet<usize>> {
        let (min, max) = (volume.min(), volume.max());
        let mut hits = std::collections::HashMap::new();
        for (oi, obj) in self.objects.iter().enumerate() {
            let model = self.world_matrix_of(obj);
            let vis = self.is_effectively_visible(obj);
            let faces = Self::object_faces_in_box(obj, model, vis, min, max);
            if !faces.is_empty() {
                hits.insert(oi, faces.into_iter().collect());
            }
        }
        hits
    }

    /// Make the face selection exactly the faces inside the 3D box selector.
    /// Returns (faces, parts) selected.
    ///
    /// Runs on every frame of a handle drag, so parts whose selection does not change are left
    /// alone: touching a mesh's selection invalidates its GPU buffers and cached adjacency.
    pub fn apply_volume_selection(&mut self) -> (usize, usize) {
        let Some(volume) = self.selection_volume.clone() else {
            return (0, 0);
        };
        let (min, max) = (volume.min(), volume.max());
        self.region_labels.clear();
        let mut faces = 0;
        let mut parts = 0;
        let mut best: Option<(usize, usize)> = None;
        let mats: Vec<(Mat4, bool)> = self
            .objects
            .iter()
            .map(|o| (self.world_matrix_of(o), self.is_effectively_visible(o)))
            .collect();
        for (oi, obj) in self.objects.iter_mut().enumerate() {
            let inside = Self::object_faces_in_box(obj, mats[oi].0, mats[oi].1, min, max);
            let current = &obj.mesh.selected_faces;
            // A part that is already selected whole and still wholly inside needs no lookups.
            let whole = inside.len() == obj.mesh.faces.len();
            if inside.len() != current.len()
                || (!whole && !inside.iter().all(|fi| current.contains(fi)))
            {
                obj.mesh.selected_vertices.clear();
                obj.mesh.selected_edges.clear();
                obj.mesh.selected_faces = inside.iter().copied().collect();
                obj.mesh.bump_version();
            }
            if inside.is_empty() {
                continue;
            }
            faces += inside.len();
            parts += 1;
            if best.is_none_or(|(n, _)| inside.len() > n) {
                best = Some((inside.len(), oi));
            }
        }
        self.selected_object = best.map(|(_, oi)| oi);
        self.pending_anchor = None;
        (faces, parts)
    }

    /// Targets of a comment as they stand now: refreshed indices where the stored faces can
    /// still be found, otherwise (for comments with a box) whatever lies inside the box.
    pub fn resolved_targets(&self, comment: &SpatialComment) -> Vec<CommentTargetSection> {
        let refreshed: Option<Vec<_>> = comment
            .targets
            .iter()
            .map(|t| self.refreshed_target(t))
            .collect();
        match (refreshed, &comment.volume) {
            (Some(list), _) => list,
            (None, Some(volume)) => {
                let mut out = Vec::new();
                let mut hits: Vec<_> = self.faces_in_volume(volume).into_iter().collect();
                hits.sort_by_key(|(oi, _)| *oi);
                for (oi, faces) in hits {
                    let obj = &self.objects[oi];
                    let mut probe = obj.mesh.clone();
                    probe.selected_faces = faces;
                    for group in probe.selected_components() {
                        out.push(self.section_for_faces(obj, group, String::new()));
                    }
                }
                out
            }
            (None, None) => comment.targets.to_vec(),
        }
    }

    fn section_for_faces(
        &self,
        obj: &SceneObject,
        selected_faces: Vec<usize>,
        label: String,
    ) -> CommentTargetSection {
        let model = self.world_matrix_of(obj);
        let mut min = Vec3::splat(f32::MAX);
        let mut max = Vec3::splat(f32::MIN);
        let mut center = Vec3::ZERO;
        let mut normal = Vec3::ZERO;
        for &fi in &selected_faces {
            center += obj.mesh.face_center(fi);
            normal += obj.mesh.face_normal(fi);
            for &vi in &obj.mesh.faces[fi] {
                min = min.min(obj.mesh.positions[vi]);
                max = max.max(obj.mesh.positions[vi]);
            }
        }
        center /= selected_faces.len().max(1) as f32;
        CommentTargetSection {
            label,
            topology_hash: Some(obj.mesh.topology_hash()),
            face_signatures: selected_faces
                .iter()
                .map(|&i| obj.mesh.face_signature(i))
                .collect(),
            object_id: obj.id,
            object_name: obj.name.clone(),
            world_anchor: model.transform_point3(center),
            local_anchor: center,
            surface_normal: model
                .inverse()
                .transpose()
                .transform_vector3(normal.normalize_or_zero())
                .normalize_or_zero(),
            selected_faces,
            local_bounds_min: min,
            local_bounds_max: max,
        }
    }

    /// Returns true if any object has selected faces or if `selected_object` is set.
    pub fn has_any_selection(&self) -> bool {
        self.selected_object.is_some()
            || self
                .objects
                .iter()
                .any(|o| !o.mesh.selected_faces.is_empty())
    }

    /// Collects a `CommentTargetSection` for every object that currently has `selected_faces`
    /// (or falls back to the active object if no specific faces are highlighted).
    pub fn collect_current_target_sections(
        &self,
        selection_radius: f32,
    ) -> Vec<CommentTargetSection> {
        let mut sections = Vec::new();

        for obj in &self.objects {
            if obj.mesh.selected_faces.is_empty() {
                continue;
            }
            let model = self.world_matrix_of(obj);
            let normal_mat = model.inverse().transpose();
            // Hashes the whole mesh, so once per part rather than once per region.
            let topology_hash = Some(obj.mesh.topology_hash());
            for selected_faces in obj.mesh.selected_components() {
                let mut min = Vec3::splat(f32::MAX);
                let mut max = Vec3::splat(f32::MIN);
                let mut center = Vec3::ZERO;
                let mut normal = Vec3::ZERO;
                for &fi in &selected_faces {
                    center += obj.mesh.face_center(fi);
                    normal += obj.mesh.face_normal(fi);
                    for &vi in &obj.mesh.faces[fi] {
                        min = min.min(obj.mesh.positions[vi]);
                        max = max.max(obj.mesh.positions[vi]);
                    }
                }
                center /= selected_faces.len() as f32;
                sections.push(CommentTargetSection {
                    label: selected_faces
                        .first()
                        .and_then(|&f| self.region_labels.get(&(obj.id, f)))
                        .cloned()
                        .unwrap_or_default(),
                    topology_hash,
                    face_signatures: selected_faces
                        .iter()
                        .map(|&i| obj.mesh.face_signature(i))
                        .collect(),
                    object_id: obj.id,
                    object_name: obj.name.clone(),
                    world_anchor: model.transform_point3(center),
                    local_anchor: center,
                    surface_normal: normal_mat
                        .transform_vector3(normal.normalize_or_zero())
                        .normalize_or_zero(),
                    selected_faces,
                    local_bounds_min: min,
                    local_bounds_max: max,
                });
            }
        }

        if sections.is_empty() {
            if let Some(obj) = self.active_object() {
                let model = self.world_matrix_of(obj);
                let normal_mat = model.inverse().transpose();
                let (min_p, max_p) = obj.mesh.bounds();
                let (local_anchor, local_normal, b_min, b_max) =
                    if let Some((anchor_obj_id, _wp, lp, wn)) = self.pending_anchor {
                        if anchor_obj_id == obj.id {
                            (
                                lp,
                                model
                                    .inverse()
                                    .transform_vector3(wn)
                                    .normalize_or_zero(),
                                (lp - Vec3::splat(selection_radius)).max(min_p),
                                (lp + Vec3::splat(selection_radius)).min(max_p),
                            )
                        } else {
                            ((min_p + max_p) * 0.5, Vec3::Y, min_p, max_p)
                        }
                    } else {
                        ((min_p + max_p) * 0.5, Vec3::Y, min_p, max_p)
                    };
                let world_anchor = if let Some((anchor_obj_id, wp, _lp, _wn)) = self.pending_anchor
                {
                    if anchor_obj_id == obj.id {
                        wp
                    } else {
                        model.transform_point3(local_anchor)
                    }
                } else {
                    model.transform_point3(local_anchor)
                };
                let surface_normal = normal_mat
                    .transform_vector3(local_normal)
                    .normalize_or_zero();
                sections.push(CommentTargetSection {
                    label: String::new(),
                    topology_hash: Some(obj.mesh.topology_hash()),
                    face_signatures: Vec::new(),
                    object_id: obj.id,
                    object_name: obj.name.clone(),
                    world_anchor,
                    local_anchor,
                    surface_normal,
                    selected_faces: Vec::new(),
                    local_bounds_min: b_min,
                    local_bounds_max: b_max,
                });
            }
        }

        sections
    }

    /// Creates a new `SpatialComment` attached to all currently selected sections/objects.
    pub fn add_comment_for_selection(
        &mut self,
        comment_text: impl Into<String>,
        selection_radius: f32,
    ) -> Option<SpatialComment> {
        let has_faces = self.objects.iter().any(|o| !o.mesh.selected_faces.is_empty());
        if let (false, Some(volume)) = (has_faces, self.selection_volume.clone()) {
            // The box covers no geometry: a comment about that space itself.
            let cid = self.next_comment_id.max(1);
            self.next_comment_id = cid + 1;
            let item = SpatialComment {
                status: CommentStatus::Open,
                replies: Vec::new(),
                id: cid,
                is_general: false,
                object_id: 0,
                object_name: if volume.label.is_empty() {
                    "Empty space".to_string()
                } else {
                    volume.label.clone()
                },
                world_anchor: volume.center,
                local_anchor: volume.center,
                surface_normal: Vec3::Y,
                selection_radius,
                selected_faces: Vec::new(),
                local_bounds_min: volume.min(),
                local_bounds_max: volume.max(),
                targets: Shared::default(),
                volume: Some(volume),
                comment: comment_text.into(),
                resolved: false,
                agent_reply: None,
                draft: false,
                attachments: Vec::new(),
            };
            self.comments.push(item.clone());
            self.active_comment_id = Some(cid);
            return Some(item);
        }
        let targets = self.collect_current_target_sections(selection_radius);
        let first = targets.first()?.clone();

        let (obj_id, obj_name, world_anchor, surface_normal) = if targets.len() == 1 {
            (
                first.object_id,
                first.object_name.clone(),
                first.world_anchor,
                first.surface_normal,
            )
        } else {
            let names: Vec<&str> = targets.iter().map(|t| t.object_name.as_str()).collect();
            let combined_name = format!("{} Parts ({})", targets.len(), names.join(", "));
            let avg_world = targets
                .iter()
                .fold(Vec3::ZERO, |acc, t| acc + t.world_anchor)
                / (targets.len() as f32);
            let avg_norm = targets
                .iter()
                .fold(Vec3::ZERO, |acc, t| acc + t.surface_normal)
                .normalize_or_zero();
            (
                first.object_id,
                combined_name,
                avg_world,
                if avg_norm.length_squared() > 1e-4 {
                    avg_norm
                } else {
                    Vec3::Y
                },
            )
        };

        let cid = self.next_comment_id.max(1);
        self.next_comment_id = cid + 1;

        let item = SpatialComment {
            status: CommentStatus::Open,
            replies: Vec::new(),
            id: cid,
            is_general: false,
            object_id: obj_id,
            object_name: obj_name,
            world_anchor,
            local_anchor: first.local_anchor,
            surface_normal,
            selection_radius,
            selected_faces: first.selected_faces.clone(),
            local_bounds_min: first.local_bounds_min,
            local_bounds_max: first.local_bounds_max,
            targets: targets.into(),
            volume: self.selection_volume.clone(),
            comment: comment_text.into(),
            resolved: false,
            agent_reply: None,
            draft: false,
            attachments: Vec::new(),
        };

        self.comments.push(item.clone());
        self.active_comment_id = Some(cid);
        Some(item)
    }

    /// Creates a general scene-wide comment not tied to a specific 3D surface pin or object section.
    pub fn add_general_comment(&mut self, comment_text: impl Into<String>) -> SpatialComment {
        let cid = self.next_comment_id.max(1);
        self.next_comment_id = cid + 1;

        let item = SpatialComment {
            status: CommentStatus::Open,
            replies: Vec::new(),
            id: cid,
            is_general: true,
            object_id: 0,
            object_name: "General Scene".to_string(),
            world_anchor: Vec3::ZERO,
            local_anchor: Vec3::ZERO,
            surface_normal: Vec3::Y,
            selection_radius: 0.0,
            selected_faces: Vec::new(),
            local_bounds_min: Vec3::ZERO,
            local_bounds_max: Vec3::ZERO,
            targets: Shared::default(),
            volume: None,
            comment: comment_text.into(),
            resolved: false,
            agent_reply: None,
            draft: false,
            attachments: Vec::new(),
        };

        self.comments.push(item.clone());
        self.active_comment_id = Some(cid);
        item
    }

    /// Selects the object(s) and restores all highlighted face regions associated with comment `comment_id`.
    pub fn focus_comment(&mut self, comment_id: u64) -> Option<Vec3> {
        let comment = self.comments.iter().find(|c| c.id == comment_id)?.clone();
        if comment.is_general {
            self.active_comment_id = Some(comment_id);
            return Some(Vec3::ZERO);
        }
        if let Some(volume) = &comment.volume {
            // The box is the source of truth: reselect whatever is inside it now.
            self.selection_volume = Some(volume.clone());
            if comment.targets.is_empty() || self.restore_targets(&comment.targets).is_err() {
                self.apply_volume_selection();
            }
            self.active_comment_id = Some(comment_id);
            return Some(volume.center);
        }
        self.restore_targets(&comment.targets).ok()?;
        self.selection_volume = None;
        let anchor = self.current_comment_anchor(&comment);
        self.active_comment_id = Some(comment_id);
        if let Some(first) = comment.targets.first() {
            self.pending_anchor = Some((
                first.object_id,
                anchor,
                first.local_anchor,
                first.surface_normal,
            ));
        }
        Some(anchor)
    }
}

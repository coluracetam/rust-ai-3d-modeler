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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    /// Where the pivot is in the world.
    pub translation: Vec3,
    pub rotation_deg: Vec3,
    pub scale: Vec3,
    /// The point of the part, in its own space, that it turns and scales around.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pivot: Vec3,
}

fn is_zero(v: &Vec3) -> bool {
    *v == Vec3::ZERO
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
        let matrix = Mat4::from_scale_rotation_translation(self.scale, self.rotation_quat(), self.translation);
        if self.pivot == Vec3::ZERO { matrix } else { matrix * Mat4::from_translation(-self.pivot) }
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

    pub fn parse(s: &str) -> Result<Self, String> {
        Ok(match s.trim().to_lowercase().as_str() {
            "" | "none" | "solid" | "plain" => ProceduralPattern::None,
            "checker" | "tiles" | "checkerboard" => ProceduralPattern::Checker,
            "brick" | "bricks" | "masonry" => ProceduralPattern::Bricks,
            "stone" | "stone_blocks" | "ashlar" | "cobble" => ProceduralPattern::StoneBlocks,
            "wood" | "wood_grain" | "timber" => ProceduralPattern::WoodGrain,
            "marble" | "marble_veins" | "veins" => ProceduralPattern::MarbleVeins,
            "hex" | "hex_grid" | "hexagon" => ProceduralPattern::HexGrid,
            "rune" | "circuit" | "rune_circuit" | "tech" => ProceduralPattern::RuneCircuit,
            other => {
                return Err(format!(
                    "Unknown pattern '{other}'. Use none, checker, bricks, stone_blocks, wood_grain, marble, hex_grid or rune_circuit."
                ));
            }
        })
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

fn default_sharp_angle() -> f32 {
    crate::mesh::DEFAULT_SHARP_ANGLE
}

fn default_texture_scale() -> f32 {
    2.5
}

/// Ties a part to the library asset it is a copy of, or was last saved as.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AssetLink {
    /// The asset's id, which stays the same when it is renamed or moved.
    pub asset: String,
    /// The same number on every part of one copy, so two copies of an asset are told apart.
    pub copy: u64,
    /// Parts added to the copy's group belong to it too.
    #[serde(default)]
    pub whole_group: bool,
    /// The part's rotation in the asset, which tells how far the copy has been turned since.
    #[serde(default)]
    pub rotation_deg: Vec3,
}

impl AssetLink {
    pub fn same_copy(&self, other: &AssetLink) -> bool {
        self.copy == other.copy && self.asset == other.asset
    }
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
    /// Edges where the surface turns by more than this many degrees are drawn sharp; at 180 the
    /// whole part is smooth.
    #[serde(default = "default_sharp_angle")]
    pub sharp_angle: f32,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<AssetLink>,
    /// How the mesh is made, for parts whose sizes can still be changed (see `parametric`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<crate::parametric::PartRecipe>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modifiers: Vec<crate::parametric::Modifier>,
    #[serde(default, skip_serializing_if = "crate::parametric::Made::is_empty")]
    pub made: crate::parametric::Made,
    /// The part it moves with (see `links`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<u64>,
    /// It is hidden because that part is, and comes back with it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden_with_parent: bool,
    /// The first of the linked copies that share one shape, for the others.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_of: Option<u64>,
    #[serde(skip)]
    pub seen: crate::links::Seen,
}

/// Smallest scale a part can have on an axis; below it the part cannot be placed or picked.
const MIN_SCALE: f32 = 1e-8;
/// What a scale of 0 becomes when an older file is opened: thin enough to look flat.
const FLAT_SCALE: f32 = 0.001;

impl SceneObject {
    /// The vertex colour that shows as `color`: vertex colours multiply the part's own colour.
    pub fn vertex_color(&self, color: [f32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|i| color[i] / self.color[i].max(0.02))
    }

    /// Whether the position, rotation and scale can be saved and opened again.
    pub fn check_placement(&self) -> Result<(), String> {
        let t = &self.transform;
        if !t.rotation_deg.is_finite() || !t.translation.is_finite() || !t.scale.is_finite() || !t.pivot.is_finite() {
            return Err(format!("The position, rotation or scale of '{}' is not a finite number", self.name));
        }
        if t.scale.abs().min_element() < MIN_SCALE {
            return Err(format!(
                "The scale of '{}' is 0 on an axis, which leaves no shape. Use a small value such as {FLAT_SCALE} to flatten it",
                self.name
            ));
        }
        Ok(())
    }

    /// Adds the layers of a part that was joined to this one. Returns the names of those that do
    /// not fit; layers in the same place as one already here are not needed.
    pub fn add_layers(&mut self, layers: Vec<crate::texture::TextureLayer>) -> Vec<String> {
        let mut left_out = Vec::new();
        for mut layer in layers {
            if self.textures.iter().any(|t| t.same_place(&layer)) {
                continue;
            }
            if self.textures.len() >= crate::texture::MAX_LAYERS {
                left_out.push(layer.name);
                continue;
            }
            let base = layer.name.clone();
            let mut number = 1;
            while self.textures.iter().any(|t| t.name.eq_ignore_ascii_case(&layer.name)) {
                number += 1;
                layer.name = format!("{base} {number}");
            }
            self.textures.push(layer);
        }
        left_out
    }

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
            sharp_angle: default_sharp_angle(),
            pattern: ProceduralPattern::None,
            secondary_color: [color[0] * 0.45, color[1] * 0.45, color[2] * 0.48],
            texture_scale: 2.5,
            emission_color: color,
            emission_strength: 0.0,
            textures: Vec::new(),
            library: None,
            recipe: None,
            modifiers: Vec::new(),
            made: Default::default(),
            parent_id: None,
            hidden_with_parent: false,
            instance_of: None,
            seen: Default::default(),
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
            sharp_angle: default_sharp_angle(),
            pattern: ProceduralPattern::None,
            secondary_color: [color[0] * 0.45, color[1] * 0.45, color[2] * 0.48],
            texture_scale: 2.5,
            emission_color: color,
            emission_strength: 0.0,
            textures: Vec::new(),
            library: None,
            recipe: None,
            modifiers: Vec::new(),
            made: Default::default(),
            parent_id: None,
            hidden_with_parent: false,
            instance_of: None,
            seen: Default::default(),
        }
    }

    /// How to shade the part: the angle beyond which its edges are sharp, or None for flat faces.
    /// Smooth voxel surfaces have no edges of their own, only the grid's, so they stay smooth.
    pub fn smoothing(&self) -> Option<f32> {
        let voxels = self
            .voxel_grid
            .as_ref()
            .is_some_and(|g| g.meshing_mode == crate::voxel::VoxelMeshingMode::SmoothSurfaceNets);
        (!self.flat_shading).then_some(if voxels { 180.0 } else { self.sharp_angle })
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
    /// On a comment's box: parts that were inside it but not picked when the comment was written,
    /// so they are not taken for something new later. `None` in projects from before this was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_out: Option<Vec<u64>>,
}

impl SelectionVolume {
    pub const MIN_HALF: f32 = 0.005;

    pub fn new(center: Vec3, half_extents: Vec3) -> Self {
        Self {
            center,
            half_extents: half_extents.abs().max(Vec3::splat(Self::MIN_HALF)),
            label: String::new(),
            left_out: None,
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommentReply {
    pub author: String,
    pub text: String,
    /// When it was written, in seconds since 1970 (0 in older projects).
    #[serde(default)]
    pub at: u64,
}

impl CommentReply {
    pub fn new(author: impl Into<String>, text: impl Into<String>) -> Self {
        Self { author: author.into(), text: text.into(), at: now_seconds() }
    }

    pub fn by_user(&self) -> bool {
        is_user(&self.author)
    }
}

impl SpatialComment {
    /// A comment without a place in the scene.
    pub fn general(id: u64, text: impl Into<String>) -> Self {
        Self {
            status: CommentStatus::Open,
            replies: Vec::new(),
            id,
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
            comment: text.into(),
            resolved: false,
            agent_reply: None,
            draft: false,
            at: now_seconds(),
            attachments: Vec::new(),
            library: None,
        }
    }

    pub fn set_status(&mut self, status: CommentStatus) {
        self.status = status;
        self.resolved = status == CommentStatus::Accepted;
    }

    /// Adds a message to the thread. What the user writes reopens a comment that was already done.
    /// Says whether an agent has to hear of it.
    pub fn reply(&mut self, author: &str, text: &str) -> bool {
        self.replies.push(CommentReply::new(author, text));
        if !is_user(author) {
            return false;
        }
        if self.resolved {
            self.set_status(CommentStatus::Open);
        }
        !self.draft
    }

    /// The next move is the agent's: this was sent, and the last word in it is the user's.
    pub fn awaits_agent(&self) -> bool {
        !self.draft
            && !self.resolved
            && self.replies.last().map_or(self.agent_reply.is_none(), CommentReply::by_user)
    }

    /// When the last message was written or sent (0 in older projects).
    pub fn last_word_at(&self) -> u64 {
        self.replies.last().map_or(0, |r| r.at).max(self.at)
    }

    /// Add the agent's account of its work to the thread. `agent_reply` keeps the latest one.
    pub fn answer(&mut self, text: &str) {
        self.agent_reply = Some(text.to_string());
        if !text.trim().is_empty() {
            self.replies.push(CommentReply::new("Agent", text));
        }
    }
}

/// Whether a message was written by the person at the window rather than by an agent.
pub fn is_user(author: &str) -> bool {
    author.eq_ignore_ascii_case("user") || author.eq_ignore_ascii_case("you")
}

pub fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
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
/// 'Leg 12' as 'Leg' and 12. Longer numbers belong to the name.
pub(crate) fn split_number(name: &str) -> (&str, Option<u32>) {
    match name.rsplit_once(' ') {
        Some((stem, digits))
            if !stem.trim().is_empty() && digits.len() <= 3 && digits.bytes().all(|b| b.is_ascii_digit()) =>
        {
            (stem, digits.parse().ok())
        }
        _ => (name, None),
    }
}

fn default_project_name() -> String {
    "Untitled project".into()
}
fn default_units() -> String {
    "m".into()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
    /// When it was written, in seconds since 1970 (0 in older projects).
    #[serde(default)]
    pub at: u64,
    /// Reference images (absolute paths) the user attached for the agent.
    #[serde(default)]
    pub attachments: Vec<String>,
    /// The place in the asset library it is about. These comments are kept with the library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<crate::library_feedback::LibraryPlace>,
}

fn default_next_comment_id() -> u64 {
    1
}

fn default_key_dir() -> [f32; 3] {
    [0.6, 0.85, 0.5]
}

fn default_key_color() -> [f32; 3] {
    [0.92, 0.90, 0.86]
}

fn default_fill_color() -> [f32; 3] {
    [0.65, 0.75, 0.90]
}

fn default_fill_intensity() -> f32 {
    0.35
}

fn default_one() -> f32 {
    1.0
}

fn default_true() -> bool {
    true
}

fn default_shadow_strength() -> f32 {
    0.65
}

/// Per-scene studio lighting, tone mapping exposure, shadows, and backface inspection settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LightingSettings {
    #[serde(default = "default_key_dir")]
    pub key_direction: [f32; 3],
    #[serde(default = "default_key_color")]
    pub key_color: [f32; 3],
    #[serde(default = "default_one")]
    pub key_intensity: f32,
    #[serde(default = "default_fill_color")]
    pub fill_color: [f32; 3],
    #[serde(default = "default_fill_intensity")]
    pub fill_intensity: f32,
    #[serde(default = "default_one")]
    pub ambient_intensity: f32,
    #[serde(default = "default_one")]
    pub exposure: f32,
    #[serde(default = "default_true")]
    pub shadows: bool,
    #[serde(default = "default_shadow_strength")]
    pub shadow_strength: f32,
    #[serde(default)]
    pub show_backfaces: bool,
}

impl Default for LightingSettings {
    fn default() -> Self {
        Self {
            key_direction: default_key_dir(),
            key_color: default_key_color(),
            key_intensity: default_one(),
            fill_color: default_fill_color(),
            fill_intensity: default_fill_intensity(),
            ambient_intensity: default_one(),
            exposure: default_one(),
            shadows: default_true(),
            shadow_strength: default_shadow_strength(),
            show_backfaces: false,
        }
    }
}

impl LightingSettings {
    pub fn preset(name: &str) -> Result<Self, String> {
        match name.trim().to_lowercase().as_str() {
            "studio" => Ok(Self::default()),
            "warm" | "sunset" => Ok(Self {
                key_direction: [0.85, 0.45, 0.40],
                key_color: [1.0, 0.78, 0.56],
                key_intensity: 1.25,
                fill_color: [0.45, 0.58, 0.88],
                fill_intensity: 0.32,
                ambient_intensity: 0.9,
                exposure: 1.0,
                shadows: true,
                shadow_strength: 0.7,
                show_backfaces: false,
            }),
            "cool" | "overcast" => Ok(Self {
                key_direction: [0.35, 0.92, 0.35],
                key_color: [0.82, 0.90, 1.0],
                key_intensity: 0.95,
                fill_color: [0.72, 0.82, 0.96],
                fill_intensity: 0.48,
                ambient_intensity: 1.25,
                exposure: 1.0,
                shadows: true,
                shadow_strength: 0.45,
                show_backfaces: false,
            }),
            "dramatic" | "rim" => Ok(Self {
                key_direction: [0.90, 0.45, -0.25],
                key_color: [1.0, 0.95, 0.88],
                key_intensity: 1.45,
                fill_color: [0.42, 0.52, 0.78],
                fill_intensity: 0.16,
                ambient_intensity: 0.55,
                exposure: 1.05,
                shadows: true,
                shadow_strength: 0.85,
                show_backfaces: false,
            }),
            "flat" | "inspection" => Ok(Self {
                key_direction: [0.4, 0.9, 0.5],
                key_color: [0.95, 0.95, 0.95],
                key_intensity: 0.8,
                fill_color: [0.9, 0.9, 0.9],
                fill_intensity: 0.6,
                ambient_intensity: 1.3,
                exposure: 1.0,
                shadows: false,
                shadow_strength: 0.0,
                show_backfaces: false,
            }),
            other => Err(format!(
                "Unknown lighting preset '{other}'. Use studio, warm, cool, dramatic or flat."
            )),
        }
    }

    pub fn normalized_key_dir(&self) -> Vec3 {
        Vec3::from(self.key_direction)
            .try_normalize()
            .unwrap_or_else(|| Vec3::new(0.6, 0.85, 0.5).normalize())
    }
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
    pub lighting: LightingSettings,
    /// The id of the library asset that this whole model is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_asset: Option<String>,
    /// The collection or folder (`Collection/Folder`) a new project goes to when it is first saved to
    /// the library.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library_place: Option<String>,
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
    /// The comments on the asset library, which belong to no project.
    #[serde(skip)]
    pub library: crate::library_feedback::LibraryFeedback,
    #[serde(skip)]
    pub preview_revision: Option<(u64, bool)>,
    #[serde(skip)]
    pub highlight_changes: bool,
    #[serde(skip)]
    pub clip_plane: Option<[f32; 4]>,
    /// Identifies which project this in-memory scene belongs to. Bumped whenever a different
    /// project replaces the scene, so undo can tell "same project, earlier state" apart from
    /// "a different project" even when neither has a file path yet.
    #[serde(default)]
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
            lighting: LightingSettings::default(),
            library_asset: None,
            library_place: None,
            revisions: Vec::new(),
            next_revision_id: 1,
            saved_selections: Vec::new(),
            saved_views: Vec::new(),
            feedback_batch: 0,
            library: Default::default(),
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

    /// Nothing in it that leaving it could lose.
    pub fn is_blank(&self) -> bool {
        self.objects.is_empty()
            && self.comments.is_empty()
            && self.revisions.is_empty()
            && self.saved_selections.is_empty()
            && self.saved_views.is_empty()
    }

    pub fn empty() -> Self {
        // Avoid constructing the default voxel object for display snapshots.
        Self {
            project_name: "Untitled project".into(),
            project_path: None,
            last_camera: None,
            units: default_units(),
            lighting: LightingSettings::default(),
            library_asset: None,
            library_place: None,
            revisions: Vec::new(),
            next_revision_id: 1,
            saved_selections: Vec::new(),
            saved_views: Vec::new(),
            feedback_batch: 0,
            library: Default::default(),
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

    /// Older versions saved parts scaled to nothing on an axis and then refused to open the file.
    fn unflatten_parts(&mut self) {
        let revisions = self.revisions.iter_mut();
        let snapshots = revisions.flat_map(|r| std::iter::once(&mut r.before).chain(r.after.as_mut()));
        for o in std::iter::once(&mut self.objects).chain(snapshots).flatten() {
            let scale = &mut o.transform.scale;
            for axis in 0..3 {
                if scale[axis].abs() < MIN_SCALE {
                    scale[axis] = FLAT_SCALE;
                }
            }
        }
    }

    /// Checks a scene read from a file and repairs what can be repaired.
    pub fn validate(&mut self) -> Result<(), String> {
        self.unflatten_parts();
        fn check(objects: &[SceneObject]) -> Result<(), String> {
            let mut ids = std::collections::HashSet::new();
            for o in objects {
                if !ids.insert(o.id) {
                    return Err("Duplicate object IDs in project".into());
                }
                let base = o.recipe.as_ref().and_then(|recipe| recipe.base_mesh());
                for mesh in std::iter::once(&o.mesh).chain(base) {
                    if mesh.positions.iter().any(|p| !p.is_finite())
                        || mesh.faces.iter().any(|f| f.len() < 3 || f.iter().any(|&v| v >= mesh.positions.len()))
                    {
                        return Err(format!("Invalid mesh in '{}'", o.name));
                    }
                    if mesh.colors.iter().any(|c| c.iter().any(|v| !v.is_finite()))
                        || (!mesh.colors.is_empty() && mesh.colors.len() != mesh.positions.len())
                    {
                        return Err(format!("Invalid vertex colors in '{}'", o.name));
                    }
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
                        || !grid.center.is_finite()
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
                    || !o.transform.pivot.is_finite()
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
            if o.mesh.colors.len() != o.mesh.positions.len() {
                o.mesh.colors = vec![[1.0; 3]; o.mesh.positions.len()].into();
            }
            o.mesh.selected_faces.retain(|&i| i < o.mesh.faces.len());
            o.mesh.recalculate_normals();
        }
        for r in &mut self.revisions {
            for o in &mut r.before {
                if o.mesh.colors.len() != o.mesh.positions.len() {
                    o.mesh.colors = vec![[1.0; 3]; o.mesh.positions.len()].into();
                }
                o.mesh.recalculate_normals();
            }
            if let Some(after) = &mut r.after {
                for o in after {
                    if o.mesh.colors.len() != o.mesh.positions.len() {
                        o.mesh.colors = vec![[1.0; 3]; o.mesh.positions.len()].into();
                    }
                    o.mesh.recalculate_normals();
                }
            }
        }
        for c in &mut self.comments {
            if c.resolved {
                c.status = CommentStatus::Accepted;
            }
        }
        let l = &mut self.lighting;
        if l.key_direction.iter().any(|v| !v.is_finite())
            || l.key_color.iter().any(|v| !v.is_finite())
            || l.fill_color.iter().any(|v| !v.is_finite())
            || !l.key_intensity.is_finite()
            || !l.fill_intensity.is_finite()
            || !l.ambient_intensity.is_finite()
            || !l.exposure.is_finite()
            || !l.shadow_strength.is_finite()
        {
            *l = LightingSettings::default();
        }
        // Migrates full-scene revision snapshots from older projects.
        self.prune_revision_geometry();
        Ok(())
    }

    /// The comments of this project, then those on the library.
    pub fn every_comment(&self) -> impl DoubleEndedIterator<Item = &SpatialComment> {
        self.comments.iter().chain(&self.library.comments)
    }

    pub fn comment(&self, id: u64) -> Option<&SpatialComment> {
        self.every_comment().find(|c| c.id == id)
    }

    /// Grows with everything the user sends, here or about the library.
    pub fn batch(&self) -> u64 {
        self.feedback_batch + self.library.batch
    }

    /// Unsent comments the user is still writing, those on the library included.
    pub fn draft_count(&self) -> usize {
        self.every_comment().filter(|c| c.draft && !c.resolved).count()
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
                c.at = now_seconds();
                sent += 1;
            }
        }
        if sent > 0 {
            self.feedback_batch += 1;
        }
        sent
    }

    /// Tell agents waiting in `wait_for_feedback` that the user has answered.
    pub fn wake_agent(&mut self) {
        self.feedback_batch += 1;
    }

    /// Add a message to a thread. What the user writes goes to the agent at once, and reopens a
    /// comment that was already done.
    pub fn add_reply(&mut self, id: u64, author: &str, text: &str) -> Result<(), String> {
        let c = self.comments.iter_mut().find(|c| c.id == id).ok_or("Comment not found")?;
        if c.reply(author, text) {
            self.wake_agent();
        }
        Ok(())
    }

    pub fn set_comment_status(&mut self, id: u64, status: CommentStatus) -> Result<(), String> {
        let c = self
            .comments
            .iter_mut()
            .find(|c| c.id == id)
            .ok_or("Comment not found")?;
        c.set_status(status);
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
            o.transform.matrix().to_cols_array().map(f32::to_bits).hash(&mut h);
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
        if let Some(volume) = &comment.volume {
            return CommentGeometry {
                needs_reattachment: false,
                anchor: volume.center,
                pins: vec![(volume.center, Vec3::Y)],
            };
        }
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
            let model = obj.transform.matrix();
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
        if !self.comments.iter().any(|c| c.id == id) {
            return Err("Comment not found".into());
        }
        let has_faces = self.objects.iter().any(|o| !o.mesh.selected_faces.is_empty());
        if let (false, Some(volume)) = (has_faces, self.comment_volume()) {
            let c = self.comments.iter_mut().find(|c| c.id == id).unwrap();
            c.is_general = false;
            c.object_id = 0;
            c.object_name = if volume.label.is_empty() {
                "Empty space".to_string()
            } else {
                volume.label.clone()
            };
            c.local_anchor = volume.center;
            c.world_anchor = volume.center;
            c.surface_normal = Vec3::Y;
            c.selected_faces.clear();
            c.local_bounds_min = volume.min();
            c.local_bounds_max = volume.max();
            c.targets = Shared::default();
            c.volume = Some(volume);
            return Ok(());
        }
        let targets = self.collect_current_target_sections(radius);
        let first = targets
            .first()
            .ok_or("Select a replacement region first")?
            .clone();
        let (obj_name, world_anchor, surface_normal) = Self::summarize_targets(&targets);
        let volume = self.comment_volume();
        let c = self.comments.iter_mut().find(|c| c.id == id).unwrap();
        c.is_general = false;
        c.object_id = first.object_id;
        c.object_name = obj_name;
        c.local_anchor = first.local_anchor;
        c.world_anchor = world_anchor;
        c.surface_normal = surface_normal;
        c.selected_faces = first.selected_faces.clone();
        c.local_bounds_min = first.local_bounds_min;
        c.local_bounds_max = first.local_bounds_max;
        c.targets = targets.into();
        c.volume = volume;
        Ok(())
    }

    fn summarize_targets(targets: &[CommentTargetSection]) -> (String, Vec3, Vec3) {
        let first = &targets[0];
        if targets.len() == 1 {
            return (first.object_name.clone(), first.world_anchor, first.surface_normal);
        }
        let names: Vec<&str> = targets.iter().map(|t| t.object_name.as_str()).collect();
        let combined_name = format!("{} Parts ({})", targets.len(), names.join(", "));
        let avg_world =
            targets.iter().fold(Vec3::ZERO, |acc, t| acc + t.world_anchor) / (targets.len() as f32);
        let avg_norm = targets
            .iter()
            .fold(Vec3::ZERO, |acc, t| acc + t.surface_normal)
            .normalize_or_zero();
        (
            combined_name,
            avg_world,
            if avg_norm.length_squared() > 1e-4 { avg_norm } else { Vec3::Y },
        )
    }

    pub fn current_comment_anchor(&self, comment: &SpatialComment) -> Vec3 {
        if let Some(volume) = &comment.volume {
            return volume.center;
        }
        if comment.targets.is_empty() {
            comment.world_anchor
        } else {
            self.comment_geometry(comment).anchor
        }
    }

    pub fn restore_targets(&mut self, targets: &[CommentTargetSection]) -> Result<(), String> {
        if targets.is_empty() {
            return Err("Geometry changed: select the intended region and reattach this comment".into());
        }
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

    /// Numbers a part's name when another part already has it: 'Leg', 'Leg 2', 'Leg 3'. Tools can
    /// only find a part by a name that no other part has.
    pub fn make_name_free(&mut self, idx: usize) {
        let others = self.objects.iter().enumerate().filter(|(i, _)| *i != idx);
        let taken: std::collections::HashSet<String> = others.map(|(_, o)| o.name.to_lowercase()).collect();
        let name = &self.objects[idx].name;
        if taken.contains(&name.to_lowercase()) {
            let (stem, number) = split_number(name);
            let numbered = (number.unwrap_or(1) + 1..).map(|n| format!("{stem} {n}"));
            if let Some(free) = numbered.into_iter().find(|name| !taken.contains(&name.to_lowercase())) {
                self.objects[idx].name = free;
            }
        }
    }

    pub fn duplicate_selected(&mut self) -> Option<usize> {
        let idx = self.selected_object.filter(|&idx| idx < self.objects.len())?;
        let new_idx = self.add_copy(idx, Vec3::new(0.6, 0.0, 0.6));
        self.selected_object = Some(new_idx);
        Some(new_idx)
    }

    /// Adds a copy of a part, moved by `offset`, with a name of its own. Returns its index.
    pub fn add_copy(&mut self, idx: usize, offset: Vec3) -> usize {
        let mut clone = self.objects[idx].clone();
        clone.id = self.alloc_id();
        // A copy of 'Leg Copy' is 'Leg Copy 2'.
        let is_copy = |name: &str| name.ends_with(" Copy") || split_number(name).0.ends_with(" Copy");
        if !is_copy(&clone.name) {
            clone.name = format!("{} Copy", clone.name);
        }
        clone.transform.translation += offset;
        self.objects.push(clone);
        let new_idx = self.objects.len() - 1;
        self.make_name_free(new_idx);
        crate::library::relink_copies(self, &[(idx, new_idx)]);
        crate::links::relink_copies(self, &[(idx, new_idx)]);
        new_idx
    }

    pub fn delete_selected_object(&mut self) -> bool {
        let Some(idx) = self.selected_object else {
            return false;
        };
        if idx >= self.objects.len() {
            return false;
        }
        crate::links::before_removal(self, &[self.objects[idx].id].into());
        self.objects.remove(idx);
        if self.objects.is_empty() {
            self.selected_object = None;
        } else {
            self.selected_object = Some(idx.min(self.objects.len() - 1));
        }
        true
    }

    /// Raycast against all visible objects in the scene and return the closest hit in world space.
    pub fn raycast(&self, world_ray: &Ray) -> Option<WorldRayHit> {
        let mut best: Option<WorldRayHit> = None;

        for (i, obj) in self.objects.iter().enumerate() {
            if !obj.visible {
                continue;
            }
            let local_ray = obj.transform.transform_ray_to_local(world_ray);
            if let Some(local_hit) = obj.mesh.ray_intersect_filtered(&local_ray, |p| {
                self.clip_plane.is_none_or(|plane| {
                    let world = obj.transform.matrix().transform_point3(p);
                    Vec3::from_array([plane[0], plane[1], plane[2]]).dot(world) + plane[3] >= 0.0
                })
            }) {
                let model = obj.transform.matrix();
                let world_pt = model.transform_point3(local_hit.point);
                let normal_mat = model.inverse().transpose();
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
        if !obj.visible {
            return None;
        }
        let local_ray = obj.transform.transform_ray_to_local(world_ray);
        let local_hit = obj.mesh.ray_intersect_filtered(&local_ray, |p| {
            self.clip_plane.is_none_or(|plane| {
                let world = obj.transform.matrix().transform_point3(p);
                Vec3::from_array([plane[0], plane[1], plane[2]]).dot(world) + plane[3] >= 0.0
            })
        })?;
        let model = obj.transform.matrix();
        let world_pt = model.transform_point3(local_hit.point);
        let normal_mat = model.inverse().transpose();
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

    /// Keeps the place the user clicked (`pending_anchor`) on its part when the part has moved,
    /// turned or got another shape since `before`, and forgets it when the part is gone.
    pub fn carry_anchor(&mut self, before: &[SceneObject]) {
        let Some((id, _, mut local, normal)) = self.pending_anchor else { return };
        let Some(now) = self.objects.iter().find(|o| o.id == id) else {
            self.pending_anchor = None;
            return;
        };
        let Some(then) = before.iter().find(|o| o.id == id) else { return };
        let (from, to) = (then.transform.matrix(), now.transform.matrix());
        let reshaped = then.mesh.geometry_stamp() != now.mesh.geometry_stamp();
        if from == to && !reshaped {
            return;
        }
        let mut own = from.transpose().transform_vector3(normal).normalize_or_zero();
        if reshaped {
            let (min, max) = then.mesh.bounds();
            let on_surface = then
                .mesh
                .nearest_surface(local, own)
                .is_some_and(|(point, _)| point.distance(local) <= 0.01 * min.distance(max));
            match now.mesh.nearest_surface(local, own).filter(|_| on_surface) {
                Some(place) => (local, own) = place,
                // It stood for the part as a whole.
                None => {
                    let (min, max) = now.mesh.bounds();
                    local = (min + max) * 0.5;
                    own = to.transpose().transform_vector3(Vec3::Y);
                }
            }
        }
        let normal = to.inverse().transpose().transform_vector3(own).normalize_or_zero();
        self.pending_anchor = Some((id, to.transform_point3(local), local, normal));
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
    fn object_faces_in_box(obj: &SceneObject, min: Vec3, max: Vec3) -> Vec<usize> {
        if !obj.visible {
            return Vec::new();
        }
        Self::any_faces_in_box(obj, min, max)
    }

    /// Like `object_faces_in_box`, for hidden parts too.
    fn any_faces_in_box(obj: &SceneObject, min: Vec3, max: Vec3) -> Vec<usize> {
        let model = obj.transform.matrix();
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
            let faces = Self::object_faces_in_box(obj, min, max);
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
        for (oi, obj) in self.objects.iter_mut().enumerate() {
            let inside = Self::object_faces_in_box(obj, min, max);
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

    /// Targets of a comment as they stand now. The places the user picked keep their names and are
    /// followed through edits. A 3D box also takes in what was built inside it since.
    pub fn resolved_targets(&self, comment: &SpatialComment) -> Vec<CommentTargetSection> {
        let picked = || comment.targets.iter().map(|t| self.refreshed_target(t)).collect::<Option<Vec<_>>>();
        let Some(volume) = &comment.volume else {
            return picked().unwrap_or_else(|| comment.targets.to_vec());
        };
        if volume.left_out.is_none()
            && !comment.targets.is_empty()
            && let Some(places) = picked()
        {
            // An older comment does not say which parts were taken out of its box.
            return places;
        }
        let left_out = volume.left_out.as_deref().unwrap_or_default();
        let (min, max) = (volume.min(), volume.max());
        let mut out = Vec::new();
        for obj in self.objects.iter().filter(|o| !left_out.contains(&o.id)) {
            let places: Vec<_> = comment.targets.iter().filter(|t| t.object_id == obj.id).collect();
            if places.is_empty() {
                let inside = Self::object_faces_in_box(obj, min, max);
                out.extend(self.sections_of(obj, inside));
                continue;
            }
            let inside = Self::any_faces_in_box(obj, min, max);
            let was_inside = |t: &CommentTargetSection| {
                t.world_anchor.cmpge(min).all() && t.world_anchor.cmple(max).all()
            };
            if inside.is_empty() && places.iter().all(|t| was_inside(t)) {
                continue; // Moved out of the box.
            }
            if let Some(found) = places.iter().map(|t| self.refreshed_target(t)).collect::<Option<Vec<_>>>() {
                out.extend(found);
                continue;
            }
            // Rebuilt: what is in the box now, each name on the piece nearest to where it was.
            let mut sections = self.sections_of(obj, inside);
            for place in places.iter().filter(|t| !t.label.is_empty()) {
                let far = |s: &CommentTargetSection| s.local_anchor.distance_squared(place.local_anchor);
                if let Some(nearest) = sections
                    .iter_mut()
                    .filter(|s| s.label.is_empty())
                    .min_by(|a, b| far(a).total_cmp(&far(b)))
                {
                    nearest.label = place.label.clone();
                }
            }
            out.extend(sections);
        }
        out
    }

    /// `faces` of `obj` as one section per connected piece.
    fn sections_of(&self, obj: &SceneObject, faces: Vec<usize>) -> Vec<CommentTargetSection> {
        if faces.is_empty() {
            return Vec::new();
        }
        let mut probe = obj.mesh.clone();
        probe.selected_faces = faces.into_iter().collect();
        let pieces = probe.selected_components();
        pieces.into_iter().map(|piece| self.section_for_faces(obj, piece, String::new())).collect()
    }

    /// The box as a comment keeps it: with the parts inside it that the user did not pick.
    fn comment_volume(&self) -> Option<SelectionVolume> {
        let mut volume = self.selection_volume.clone()?;
        let (min, max) = (volume.min(), volume.max());
        let unpicked = |o: &&SceneObject| {
            o.mesh.selected_faces.is_empty() && !Self::any_faces_in_box(o, min, max).is_empty()
        };
        volume.left_out = Some(self.objects.iter().filter(unpicked).map(|o| o.id).collect());
        Some(volume)
    }

    fn section_for_faces(
        &self,
        obj: &SceneObject,
        selected_faces: Vec<usize>,
        label: String,
    ) -> CommentTargetSection {
        let model = obj.transform.matrix();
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
            let model = obj.transform.matrix();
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
                let model = obj.transform.matrix();
                let normal_mat = model.inverse().transpose();
                let (min_p, max_p) = obj.mesh.bounds();
                let (local_anchor, local_normal, b_min, b_max) =
                    if let Some((anchor_obj_id, _wp, lp, wn)) = self.pending_anchor {
                        if anchor_obj_id == obj.id {
                            (
                                lp,
                                obj.transform
                                    .inverse_matrix()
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
        if let (false, Some(volume)) = (has_faces, self.comment_volume()) {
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
                at: now_seconds(),
                attachments: Vec::new(),
                library: None,
            };
            self.comments.push(item.clone());
            self.active_comment_id = Some(cid);
            return Some(item);
        }
        let targets = self.collect_current_target_sections(selection_radius);
        let first = targets.first()?.clone();
        let (obj_name, world_anchor, surface_normal) = Self::summarize_targets(&targets);
        let obj_id = first.object_id;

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
            volume: self.comment_volume(),
            comment: comment_text.into(),
            resolved: false,
            agent_reply: None,
            draft: false,
            at: now_seconds(),
            attachments: Vec::new(),
            library: None,
        };

        self.comments.push(item.clone());
        self.active_comment_id = Some(cid);
        Some(item)
    }

    /// Creates a general scene-wide comment not tied to a specific 3D surface pin or object section.
    pub fn add_general_comment(&mut self, comment_text: impl Into<String>) -> SpatialComment {
        let cid = self.next_comment_id.max(1);
        self.next_comment_id = cid + 1;

        let item = SpatialComment::general(cid, comment_text);

        self.comments.push(item.clone());
        self.active_comment_id = Some(cid);
        item
    }

    /// Selects the object(s) and restores all highlighted face regions associated with comment `comment_id`.
    pub fn focus_comment(&mut self, comment_id: u64) -> Option<Vec3> {
        let comment = self.comments.iter().find(|c| c.id == comment_id)?.clone();
        if comment.is_general {
            self.clear_all_selections();
            self.selection_volume = None;
            self.selected_object = None;
            self.active_comment_id = Some(comment_id);
            return Some(Vec3::ZERO);
        }
        if let Some(volume) = &comment.volume {
            let places = self.resolved_targets(&comment);
            if places.is_empty() {
                self.clear_all_selections();
                self.selected_object = None;
            } else {
                self.restore_targets(&places).ok()?;
            }
            self.selection_volume = Some(volume.clone());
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

#[cfg(test)]
mod validation_tests {
    use super::*;
    use crate::mesh::Mesh;

    #[test]
    fn validate_repairs_empty_colors_and_rejects_corrupt_colors() {
        // Missing/empty vertex colors are repaired on both live objects and revision snapshots.
        let mut s = Scene::empty();
        s.add_mesh_object("Box", Mesh::cube(1.0), [0.8; 3]);
        let rid = s.begin_revision("Edit".into(), std::iter::empty()).unwrap();
        s.finish_revision(rid, "Done".into(), Vec::new()).unwrap();
        s.objects[0].mesh.colors = Vec::new().into();
        if let Some(b) = s.revisions[0].before.first_mut() {
            b.mesh.colors = Vec::new().into();
        }
        s.validate().unwrap();
        assert_eq!(s.objects[0].mesh.colors.len(), s.objects[0].mesh.positions.len());
        if let Some(b) = s.revisions[0].before.first() {
            assert_eq!(b.mesh.colors.len(), b.mesh.positions.len());
        }
        // Operations that index mesh.colors must succeed after validate().
        crate::modeling_ops::paint_faces(
            &mut s.objects[0].mesh,
            &std::collections::HashSet::from([0]),
            [1.0, 0.0, 0.0],
            1.0,
        );

        // Truncated (non-empty, wrong length) colors are rejected.
        let mut truncated = Scene::empty();
        truncated.add_mesh_object("Broken", Mesh::cube(1.0), [0.8; 3]);
        truncated.objects[0].mesh.colors = vec![[1.0; 3]; 2].into();
        assert!(truncated.validate().is_err());

        // Non-finite colors are rejected.
        let mut nan_col = Scene::empty();
        nan_col.add_mesh_object("NaN", Mesh::cube(1.0), [0.8; 3]);
        nan_col.objects[0].mesh.colors[0] = [f32::NAN, 0.0, 0.0];
        assert!(nan_col.validate().is_err());
    }
}

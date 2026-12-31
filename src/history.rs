use crate::mesh::Shared;
use crate::scene::{AssetLink, Scene, SceneObject};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    id: u64,
    pub label: String,
    pub scene_snapshot: Scene,
}

/// Entries never change once recorded, so copies of the history share them.
#[derive(Clone)]
pub struct UndoHistory {
    pub undo_stack: Vec<Arc<HistoryEntry>>,
    pub redo_stack: Vec<Arc<HistoryEntry>>,
    pub max_entries: usize,
}

impl Default for UndoHistory {
    fn default() -> Self {
        Self {
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            max_entries: 40,
        }
    }
}

impl UndoHistory {
    pub fn record(&mut self, label: impl Into<String>, current_scene: &Scene) {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        if in_revision(current_scene) {
            return;
        }
        if self.undo_stack.len() >= self.max_entries {
            self.undo_stack.remove(0);
        }
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        push(&mut self.undo_stack, id, label.into(), current_scene);
        self.redo_stack.clear();
    }

    /// Makes one step of everything recorded since `earlier`, a copy of this history from when the
    /// scene was `before`. Without this a long batch pushes out every step before it, and the user
    /// cannot get back to the scene they had.
    pub fn join_since(&mut self, earlier: Self, label: impl Into<String>, before: &Scene) {
        let last = earlier.undo_id();
        let added = self.undo_stack.iter().filter(|step| last.is_none_or(|last| step.id > last)).count();
        // Undone by one of the commands, or already pushed out.
        let lost = last.is_some_and(|last| self.undo_stack.iter().all(|step| step.id != last));
        if (added > 1 || (added == 1 && lost)) && !in_revision(before) {
            *self = earlier;
            self.record(label, before);
        }
    }

    pub fn undo(&mut self, current_scene: &mut Scene) -> Option<String> {
        let entry = Arc::unwrap_or_clone(self.undo_stack.pop()?);
        let action_label = entry.label.clone();
        push(&mut self.redo_stack, entry.id, action_label.clone(), current_scene);
        restore(current_scene, entry.scene_snapshot);
        Some(action_label)
    }

    pub fn redo(&mut self, current_scene: &mut Scene) -> Option<String> {
        let entry = Arc::unwrap_or_clone(self.redo_stack.pop()?);
        let action_label = entry.label.clone();
        push(&mut self.undo_stack, entry.id, action_label.clone(), current_scene);
        restore(current_scene, entry.scene_snapshot);
        Some(action_label)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn undo_id(&self) -> Option<u64> {
        self.undo_stack.last().map(|entry| entry.id)
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }
}

/// Edits in a revision are taken back with the revision and are no steps of their own.
fn in_revision(scene: &Scene) -> bool {
    scene.revisions.iter().any(|r| r.status == crate::review::RevisionStatus::InProgress)
}

fn restore(current: &mut Scene, mut restored: Scene) {
    if restored.project_generation == current.project_generation {
        restored.project_path = current.project_path.clone();
        restored.comments = current.comments.clone();
        restored.next_comment_id = current.next_comment_id;
        restored.feedback_batch = restored.feedback_batch.max(current.feedback_batch);
        restored.saved_selections = current.saved_selections.clone();
        restored.saved_views = current.saved_views.clone();
        restored.project_name = current.project_name.clone();
        restored.units = current.units.clone();
        restored.library_place = current.library_place.clone();
        // What was saved to the library stays saved, so the parts still belong to that asset.
        // A cleared scene, or what was built in it since, is another model.
        let ids: HashSet<u64> = current.objects.iter().map(|o| o.id).collect();
        if restored.objects.iter().any(|o| ids.contains(&o.id)) {
            restored.library_asset = current.library_asset.clone().or(restored.library_asset);
        }
        let links: HashMap<u64, &AssetLink> =
            current.objects.iter().filter_map(|o| Some((o.id, o.library.as_ref()?))).collect();
        for part in &mut restored.objects {
            if let Some(link) = links.get(&part.id) {
                part.library = Some((*link).clone());
            }
        }
        use crate::{review::RevisionStatus, scene::CommentStatus};
        let mut statuses = Vec::new();
        for r in &current.revisions {
            if restored.revisions.iter().all(|other| other.id != r.id) {
                statuses.extend(r.comment_ids().map(|id| (id, CommentStatus::Open)));
            }
        }
        for r in &restored.revisions {
            if current
                .revisions
                .iter()
                .find(|other| other.id == r.id)
                .is_none_or(|other| other.status != r.status)
            {
                let status = match r.status {
                    RevisionStatus::Accepted => CommentStatus::Accepted,
                    RevisionStatus::ReadyForReview => CommentStatus::ReadyForReview,
                    RevisionStatus::InProgress => CommentStatus::InProgress,
                    RevisionStatus::Reverted => CommentStatus::Open,
                };
                statuses.extend(r.comment_ids().map(|id| (id, status)));
            }
        }
        for (id, status) in statuses {
            let _ = restored.set_comment_status(id, status);
        }
    }
    restored.next_id = restored.next_id.max(current.next_id);
    restored.next_revision_id = restored.next_revision_id.max(current.next_revision_id);
    restored.preview_revision = None;
    *current = restored;
}

/// Memory one stack may hold on to. The newest step is always kept.
const MAX_BYTES: usize = 128 * 1024 * 1024;

fn push(stack: &mut Vec<Arc<HistoryEntry>>, id: u64, label: String, scene: &Scene) {
    let mut scene_snapshot = scene.clone();
    if let Some(previous) = stack.last() {
        share_unchanged(&mut scene_snapshot, &previous.scene_snapshot);
    }
    stack.push(Arc::new(HistoryEntry { id, label, scene_snapshot }));
    trim_memory(stack);
}

/// Let a snapshot use the arrays of the one before it where a part did not change. Clones of a
/// scene share them already, but without the window every call reads the scene from disk again.
fn share_unchanged(scene: &mut Scene, previous: &Scene) {
    fn share(parts: &mut [SceneObject], previous: &[SceneObject]) {
        let previous: HashMap<u64, &SceneObject> = previous.iter().map(|o| (o.id, o)).collect();
        for part in parts {
            let Some(old) = previous.get(&part.id) else { continue };
            part.mesh.positions.share_with(&old.mesh.positions);
            part.mesh.normals.share_with(&old.mesh.normals);
            part.mesh.colors.share_with(&old.mesh.colors);
            part.mesh.faces.share_with(&old.mesh.faces);
            if let (Some(grid), Some(old)) = (&mut part.voxel_grid, &old.voxel_grid) {
                grid.sdf.share_with(&old.sdf);
                grid.colors.share_with(&old.colors);
            }
            for (layer, old) in part.textures.iter_mut().zip(&old.textures) {
                if !Arc::ptr_eq(&layer.image, &old.image) && layer.image == old.image {
                    layer.image = old.image.clone();
                }
            }
        }
    }
    share(&mut scene.objects, &previous.objects);
    for revision in &mut scene.revisions {
        let Some(old) = previous.revisions.iter().find(|r| r.id == revision.id) else { continue };
        share(&mut revision.before, &old.before);
        if let (Some(after), Some(old)) = (&mut revision.after, &old.after) {
            share(after, old);
        }
    }
}

/// Drop the oldest steps once the stack holds more than `MAX_BYTES`. Steps share the arrays of
/// parts that did not change between them, so each array counts once, for the newest step with it.
fn trim_memory(stack: &mut Vec<Arc<HistoryEntry>>) {
    #[derive(Default)]
    struct Seen {
        arrays: HashSet<u64>,
        images: HashSet<*const crate::texture::TextureImage>,
    }
    impl Seen {
        fn array<T>(&mut self, array: &Shared<Vec<T>>) -> usize {
            if self.arrays.insert(array.generation()) { size_of_val(array.as_slice()) } else { 0 }
        }
        fn parts(&mut self, parts: &[SceneObject]) -> usize {
            parts.iter().map(|o| self.part(o)).sum()
        }
        fn part(&mut self, o: &SceneObject) -> usize {
            let mesh = &o.mesh;
            let faces = match self.array(&mesh.faces) {
                0 => 0,
                lists => lists + mesh.faces.iter().map(|f| size_of_val(f.as_slice())).sum::<usize>(),
            };
            let grid = o.voxel_grid.as_ref().map_or(0, |g| self.array(&g.sdf) + self.array(&g.colors));
            let images: usize = o
                .textures
                .iter()
                .filter(|t| self.images.insert(Arc::as_ptr(&t.image)))
                .map(|t| t.image.rgba.len())
                .sum();
            // Selections are copied with every step.
            let selected = mesh.selected_faces.capacity() * size_of::<usize>();
            self.array(&mesh.positions) + self.array(&mesh.normals) + self.array(&mesh.colors) + faces + grid + images + selected
        }
    }
    let mut seen = Seen::default();
    let mut total = 0usize;
    let mut keep_from = stack.len();
    for (i, entry) in stack.iter().enumerate().rev() {
        let scene = &entry.scene_snapshot;
        total += seen.parts(&scene.objects);
        for revision in &scene.revisions {
            total += seen.parts(&revision.before) + revision.after.as_ref().map_or(0, |after| seen.parts(after));
        }
        if keep_from != stack.len() && total > MAX_BYTES {
            break;
        }
        keep_from = i;
    }
    stack.drain(..keep_from);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;
    use crate::texture::{TextureImage, TextureLayer};
    use crate::voxel::{VoxelBrushOp, VoxelGrid};
    use glam::Vec3;

    fn part(id: u64, mesh: Mesh) -> SceneObject {
        SceneObject::new_mesh(id, format!("Part {id}"), mesh, [0.5; 3])
    }

    /// 90,000 quads, about 8 MB.
    fn dense() -> Mesh {
        const N: usize = 300;
        let positions = (0..=N * (N + 2)).map(|i| Vec3::new((i % (N + 1)) as f32, (i / (N + 1)) as f32, 0.0)).collect();
        let faces = (0..N * N)
            .map(|i| i / N * (N + 1) + i % N)
            .map(|v| vec![v, v + 1, v + N + 2, v + N + 1])
            .collect();
        Mesh::new(positions, faces)
    }

    fn image() -> TextureLayer {
        TextureLayer {
            name: "Label".into(),
            image: Arc::new(TextureImage::new(8, 8, vec![7; 256]).unwrap()),
            origin: Vec3::ZERO,
            u_axis: Vec3::X,
            v_axis: Vec3::NEG_Y,
            depth: 0.1,
            opacity: 1.0,
        }
    }

    fn scene(objects: Vec<SceneObject>) -> Scene {
        let mut scene = Scene::default();
        scene.objects = objects;
        scene
    }

    #[test]
    fn a_dense_part_does_not_use_up_the_undo_steps_of_the_others() {
        let mut scene = scene(vec![part(1, dense()), part(2, Mesh::default())]);
        let mut history = UndoHistory::default();
        for step in 0..60 {
            history.record("Move", &scene);
            scene.objects[1].transform.translation.x = step as f32;
        }
        assert_eq!(history.undo_stack.len(), history.max_entries);
        for step in (19..59).rev() {
            assert!(history.undo(&mut scene).is_some());
            assert_eq!(scene.objects[1].transform.translation.x, step as f32);
        }
        assert_eq!(history.redo_stack.len(), history.max_entries);
    }

    #[test]
    fn steps_that_change_a_dense_part_or_its_image_stay_bounded() {
        let mut scene = scene(vec![part(1, dense())]);
        let mut history = UndoHistory::default();
        for _ in 0..40 {
            history.record("Edit", &scene);
            let mesh = &mut scene.objects[0].mesh;
            mesh.positions[0].z += 1.0;
            mesh.normals[0].z += 1.0;
            mesh.colors[0][0] += 1.0;
            mesh.faces[0].reverse();
        }
        let kept = history.undo_stack.len();
        assert!((10..25).contains(&kept), "{kept} steps");

        let mut history = UndoHistory::default();
        scene.objects[0].textures.push(image());
        for shade in 0..12 {
            history.record("Image", &scene);
            let picture = TextureImage::new(2048, 2048, vec![shade; 2048 * 2048 * 4]).unwrap();
            scene.objects[0].textures[0].image = Arc::new(picture);
        }
        let kept = history.undo_stack.len();
        assert!((5..9).contains(&kept), "{kept} steps with 16 MB images");
    }

    #[test]
    fn a_scene_read_from_disk_again_shares_what_did_not_change() {
        let mut solid = SceneObject::new_voxel(1, "Clay", VoxelGrid::new_sphere(12, 2.0, 0.6), [0.5; 3]);
        solid.textures.push(image());
        let mut history = UndoHistory::default();
        let first = scene(vec![solid]);
        history.record("First", &first);
        let mut second: Scene = serde_json::from_str(&serde_json::to_string(&first).unwrap()).unwrap();
        history.record("Second", &second);
        second.objects[0].mesh.colors[0] = [0.0; 3];
        second.objects[0].voxel_grid.as_mut().unwrap().apply_brush(
            VoxelBrushOp::SubtractSphere,
            Vec3::X * 0.6,
            0.3,
            [0.0; 3],
            false,
        );
        history.record("Third", &second);

        let steps: Vec<_> = history.undo_stack.iter().map(|e| &e.scene_snapshot.objects[0]).collect();
        let arrays = |o: &SceneObject| {
            let grid = o.voxel_grid.as_ref().unwrap();
            [
                o.mesh.positions.generation(),
                o.mesh.normals.generation(),
                o.mesh.faces.generation(),
                grid.colors.generation(),
                Arc::as_ptr(&o.textures[0].image) as u64,
                o.mesh.colors.generation(),
                grid.sdf.generation(),
            ]
        };
        let [a, b, c] = [0, 1, 2].map(|i| arrays(steps[i]));
        assert_eq!(a, b);
        assert_eq!(a[..5], c[..5]);
        assert!(a[5] != c[5] && a[6] != c[6], "a changed array must not be replaced by the old one");
    }

    #[test]
    fn undo_after_first_save_and_save_as_preserves_project_path_and_metadata() {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Keep", Mesh::cube(1.0), [0.8; 3]);
        let mut history = UndoHistory::default();

        // Edit before first save.
        history.record("Add box", &scene);
        scene.add_mesh_object("Extra", Mesh::cube(1.0), [0.5; 3]);

        // Add metadata and save the project for the first time.
        scene.project_name = "Castle".into();
        scene.units = "cm".into();
        let comment_id = scene.add_general_comment("Raise the tower").id;
        scene.project_path = Some("/tmp/castle.spatial.json".into());

        // Undo across the first save keeps the saved path and metadata intact.
        assert!(history.undo(&mut scene).is_some());
        assert_eq!(scene.objects.len(), 1);
        assert_eq!(scene.project_path.as_deref(), Some("/tmp/castle.spatial.json"));
        assert_eq!(scene.project_name, "Castle");
        assert_eq!(scene.units, "cm");
        assert!(scene.comments.iter().any(|c| c.id == comment_id));

        // Save As to a new path, then redo and undo: path must never revert to the old file.
        history.record("Move", &scene);
        scene.objects[0].transform.translation.x = 2.0;
        scene.project_path = Some("/tmp/castle_v2.spatial.json".into());
        assert!(history.undo(&mut scene).is_some());
        assert_eq!(scene.project_path.as_deref(), Some("/tmp/castle_v2.spatial.json"));
        assert_eq!(scene.project_name, "Castle");

        // Switching to a new project bumps project_generation, so undo restores the prior project.
        history.record("New project", &scene);
        scene = scene.new_project("Scratch");
        assert_eq!(scene.project_name, "Scratch");
        assert!(scene.comments.is_empty());
        assert!(history.undo(&mut scene).is_some());
        assert_eq!(scene.project_name, "Castle");
        assert_eq!(scene.project_path.as_deref(), Some("/tmp/castle_v2.spatial.json"));
        assert!(scene.comments.iter().any(|c| c.id == comment_id));
    }
}

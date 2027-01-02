use crate::scene::{CommentStatus, Scene, SceneObject};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevisionStatus {
    InProgress,
    ReadyForReview,
    Accepted,
    Reverted,
}

/// Reviewed revisions older than this many keep only their summary, not geometry.
pub const KEEP_REVIEWED_GEOMETRY: usize = 2;
/// Revision metadata kept in the project (unresolved work is never evicted).
pub const MAX_REVISIONS: usize = 50;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Revision {
    pub id: u64,
    pub label: String,
    pub comment_id: Option<u64>,
    /// Other comments the same work answers, after `comment_id`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub also_answers: Vec<u64>,
    /// When the status last changed, in seconds since 1970 (0 in older projects).
    #[serde(default)]
    pub at: u64,
    pub status: RevisionStatus,
    /// While in progress: every object at the start. Once finished (`partial`), only the
    /// changed objects as they were before the revision.
    pub before: Vec<SceneObject>,
    /// Once finished (`partial`), only the changed objects as they are after the revision.
    pub after: Option<Vec<SceneObject>>,
    #[serde(default)]
    pub screenshots: Vec<String>,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub changed_object_ids: Option<Vec<u64>>,
    /// `before`/`after` hold only changed objects; unchanged ones come from the live scene.
    #[serde(default)]
    pub partial: bool,
    /// Object order before the revision, so a revert restores deleted parts in place.
    #[serde(default)]
    pub object_order: Vec<u64>,
    /// Geometry was dropped to bound project size; only metadata remains.
    #[serde(default)]
    pub geometry_pruned: bool,
    /// The user's notes when they asked for changes instead of accepting.
    #[serde(default)]
    pub change_request: Option<String>,
}

fn hash_floats<H: Hasher>(h: &mut H, it: impl IntoIterator<Item = f32>) {
    for f in it {
        (f + 0.0).to_bits().hash(h);
    }
}

/// Excludes ephemeral selection, visibility and locks from conflict detection.
pub fn object_hash(object: &SceneObject) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    object.id.hash(&mut h);
    object.name.hash(&mut h);
    let t = &object.transform;
    hash_floats(
        &mut h,
        [t.translation, t.rotation_deg, t.scale]
            .iter()
            .flat_map(|v| v.to_array()),
    );
    let m = &object.mesh;
    hash_floats(&mut h, m.positions.iter().flat_map(|v| v.to_array()));
    hash_floats(&mut h, m.normals.iter().flat_map(|v| v.to_array()));
    hash_floats(&mut h, m.colors.iter().flatten().copied());
    m.faces.hash(&mut h);
    if let Some(g) = &object.voxel_grid {
        g.dims.hash(&mut h);
        hash_floats(&mut h, [g.voxel_size]);
        if g.center != glam::Vec3::ZERO {
            hash_floats(&mut h, g.center.to_array());
        }
        hash_floats(&mut h, g.sdf.iter().copied());
        hash_floats(&mut h, g.colors.iter().flatten().copied());
        format!("{:?}", g.meshing_mode).hash(&mut h);
    }
    hash_floats(&mut h, object.color);
    hash_floats(
        &mut h,
        [object.roughness, object.metallic, object.texture_scale, object.emission_strength],
    );
    if object.opacity < 0.999 || object.alpha_mode != crate::scene::AlphaMode::Opaque || object.double_sided {
        hash_floats(&mut h, [object.opacity, object.alpha_cutoff]);
        object.alpha_mode.hash(&mut h);
        object.double_sided.hash(&mut h);
    }
    object.flat_shading.hash(&mut h);
    hash_floats(&mut h, [object.sharp_angle]);
    for layer in &object.textures {
        layer.name.hash(&mut h);
        (layer.image.width, layer.image.height).hash(&mut h);
        layer.image.rgba.hash(&mut h);
        hash_floats(
            &mut h,
            [layer.origin, layer.u_axis, layer.v_axis].iter().flat_map(|v| v.to_array()).chain([layer.depth, layer.opacity]),
        );
    }
    format!("{:?}", object.pattern).hash(&mut h);
    hash_floats(&mut h, object.secondary_color);
    hash_floats(&mut h, object.emission_color);
    crate::parametric::hash_recipe(object, &mut h);
    if t.pivot != glam::Vec3::ZERO {
        hash_floats(&mut h, t.pivot.to_array());
    }
    if object.parent_id.is_some() || object.instance_of.is_some() {
        (object.parent_id, object.instance_of).hash(&mut h);
    }
    h.finish()
}

pub fn objects_match(a: &[SceneObject], b: &[SceneObject]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a.id == b.id && object_hash(a) == object_hash(b))
}

fn by_id(parts: &[SceneObject]) -> HashMap<u64, &SceneObject> {
    parts.iter().map(|part| (part.id, part)).collect()
}

/// Edited and added parts in their new order, then deleted parts in their old order.
fn changes_between(before: &[SceneObject], after: &[SceneObject]) -> Vec<u64> {
    let mut old = by_id(before);
    let mut changed = Vec::new();
    for part in after {
        if old.remove(&part.id).is_none_or(|other| object_hash(other) != object_hash(part)) {
            changed.push(part.id);
        }
    }
    changed.extend(before.iter().filter(|p| old.contains_key(&p.id)).map(|p| p.id));
    changed
}

impl RevisionStatus {
    /// The agent is working on it, or the user has yet to decide.
    pub fn is_pending(self) -> bool {
        matches!(self, Self::InProgress | Self::ReadyForReview)
    }
}

impl Revision {
    /// Every comment this revision answers.
    pub fn comment_ids(&self) -> impl Iterator<Item = u64> + '_ {
        self.comment_id.iter().chain(&self.also_answers).copied()
    }

    pub fn answers(&self, comment: u64) -> bool {
        self.comment_ids().any(|id| id == comment)
    }

    fn link(&mut self, comment: u64) {
        if self.comment_id.is_none() {
            self.comment_id = Some(comment);
        } else if !self.answers(comment) {
            self.also_answers.push(comment);
        }
    }

    /// Replace full snapshots by the changed objects only.
    pub fn compact(&mut self) {
        if self.partial || self.geometry_pruned {
            return;
        }
        let Some(after) = self.after.as_mut() else {
            return;
        };
        let ids = self.changed_object_ids.get_or_insert_with(|| changes_between(&self.before, after));
        let changed: HashSet<_> = ids.iter().copied().collect();
        self.object_order = self.before.iter().map(|o| o.id).collect();
        self.before.retain(|o| changed.contains(&o.id));
        after.retain(|o| changed.contains(&o.id));
        self.partial = true;
    }

    fn changed(&self) -> &[u64] {
        self.changed_object_ids.as_deref().unwrap_or(&[])
    }

    /// Finished revisions can lend their change list to the UI on every frame.
    pub fn changes(&self, live: &[SceneObject]) -> Cow<'_, [u64]> {
        match &self.changed_object_ids {
            Some(ids) => Cow::Borrowed(ids),
            None if self.geometry_pruned => Cow::Borrowed(&[]),
            None => Cow::Owned(changes_between(&self.before, self.after.as_deref().unwrap_or(live))),
        }
    }

    /// The scene objects after this revision, with unchanged parts taken from `live`.
    pub fn after_objects(&self, live: &[SceneObject]) -> Vec<SceneObject> {
        let Some(after) = &self.after else {
            return live.to_vec();
        };
        if !self.partial {
            return after.clone();
        }
        let changed: HashSet<_> = self.changed().iter().copied().collect();
        let mut replacements = by_id(after);
        let mut out = Vec::with_capacity(live.len());
        for part in live {
            if let Some(replacement) = replacements.remove(&part.id) {
                out.push(replacement.clone());
            } else if !changed.contains(&part.id) {
                out.push(part.clone());
            }
        }
        // The revision may have been reverted. Append its missing parts in snapshot order.
        out.extend(after.iter().filter(|p| replacements.contains_key(&p.id)).cloned());
        out
    }

    /// The scene objects before this revision, with unchanged parts taken from `live`.
    pub fn before_objects(&self, live: &[SceneObject]) -> Vec<SceneObject> {
        if !self.partial {
            return self.before.clone();
        }
        let mut available = by_id(live);
        for id in self.changed() {
            available.remove(id);
        }
        available.extend(self.before.iter().map(|p| (p.id, p)));
        let mut out = Vec::with_capacity(self.object_order.len());
        out.extend(self.object_order.iter().filter_map(|id| available.remove(id)).cloned());
        // Unrelated work added later stays visible in its live order.
        out.extend(live.iter().filter(|p| available.contains_key(&p.id)).cloned());
        out
    }

    /// Whether `live` still shows exactly this revision's result for the parts it changed.
    pub fn matches_live(&self, live: &[SceneObject]) -> bool {
        let Some(after) = &self.after else {
            return true;
        };
        if !self.partial {
            return objects_match(live, after);
        }
        let live = by_id(live);
        let after = by_id(after);
        self.changed().iter().all(|id| match (live.get(id), after.get(id)) {
            (Some(l), Some(a)) => object_hash(l) == object_hash(a),
            (None, None) => true,
            _ => false,
        })
    }

    pub fn can_compare(&self) -> bool {
        !self.geometry_pruned
    }
}

pub fn no_revision(id: u64) -> String {
    format!("No revision has the id {id}. get_revisions lists them")
}

impl Scene {
    /// The revision that is being worked on or waits for the user, if it answers this comment.
    pub fn pending_revision_for(&self, comment: u64) -> Option<&Revision> {
        self.revisions.iter().rev().find(|r| r.status.is_pending() && r.answers(comment))
    }

    /// What the user decided about the newest revision, for an agent that waits for it.
    pub fn last_review(&self) -> Option<serde_json::Value> {
        let r = self.revisions.last()?;
        Some(serde_json::json!({
            "revision_id": r.id,
            "status": r.status,
            "comment_ids": r.comment_ids().collect::<Vec<_>>(),
            "change_request": r.change_request,
        }))
    }

    fn check_comments(&self, ids: &[u64]) -> Result<(), String> {
        for &id in ids {
            if crate::library_feedback::is_library(id) {
                return Err(crate::library_feedback::not_in_scene(id));
            }
            let Some(c) = self.comments.iter().find(|c| c.id == id) else {
                return Err(format!("Comment #{id} not found"));
            };
            if c.draft {
                return Err(format!("Comment #{id} is still a draft and has not been sent"));
            }
        }
        Ok(())
    }

    pub fn begin_revision(
        &mut self,
        label: String,
        comment_ids: impl IntoIterator<Item = u64>,
    ) -> Result<u64, String> {
        if self.revisions.iter().any(|r| r.status.is_pending()) {
            return Err("Accept, revert or cancel the current revision first".into());
        }
        let comment_ids: Vec<u64> = comment_ids.into_iter().collect();
        self.check_comments(&comment_ids)?;
        for &id in &comment_ids {
            self.set_comment_status(id, CommentStatus::InProgress)?;
        }
        let id = self.next_revision_id.max(1);
        self.next_revision_id = id + 1;
        // Bound retained history; unresolved work is never evicted.
        while self.revisions.len() >= MAX_REVISIONS {
            let removed = self.revisions.remove(0);
            if self.preview_revision.is_some_and(|(pid, _)| pid == removed.id) {
                self.preview_revision = None;
            }
        }
        let mut revision = Revision {
            id,
            label,
            comment_id: None,
            also_answers: Vec::new(),
            at: crate::scene::now_seconds(),
            status: RevisionStatus::InProgress,
            before: self.objects.clone(),
            after: None,
            screenshots: Vec::new(),
            summary: String::new(),
            changed_object_ids: None,
            partial: false,
            object_order: Vec::new(),
            geometry_pruned: false,
            change_request: None,
        };
        comment_ids.into_iter().for_each(|c| revision.link(c));
        self.revisions.push(revision);
        Ok(id)
    }

    pub fn finish_revision(
        &mut self,
        id: u64,
        summary: String,
        screenshots: Vec<String>,
    ) -> Result<(), String> {
        self.finish_revision_with(id, summary, screenshots, Vec::new())
    }

    /// Submit a revision. `replies` says what was done for single comments, and links comments
    /// that were not named when it began; the others get the summary.
    pub fn finish_revision_with(
        &mut self,
        id: u64,
        summary: String,
        screenshots: Vec<String>,
        replies: Vec<(u64, String)>,
    ) -> Result<(), String> {
        self.check_comments(&replies.iter().map(|r| r.0).collect::<Vec<_>>())?;
        let changed = self.changed_objects(id);
        let revision = self
            .revisions
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or_else(|| no_revision(id))?;
        if revision.status != RevisionStatus::InProgress {
            return Err("Revision is not in progress".into());
        }
        revision.after = Some(self.objects.clone());
        revision.changed_object_ids = Some(changed);
        revision.status = RevisionStatus::ReadyForReview;
        revision.summary = summary.clone();
        revision.screenshots = screenshots;
        revision.at = crate::scene::now_seconds();
        revision.compact();
        replies.iter().for_each(|r| revision.link(r.0));
        let answered: Vec<u64> = revision.comment_ids().collect();
        for cid in answered {
            // A comment deleted while the agent was working has no thread to answer.
            let Some(c) = self.comments.iter_mut().find(|c| c.id == cid) else { continue };
            let own = replies.iter().find(|r| r.0 == cid).map(|r| r.1.trim()).filter(|t| !t.is_empty());
            c.answer(own.unwrap_or(&summary));
            self.set_comment_status(cid, CommentStatus::ReadyForReview)?;
        }
        self.preview_revision = None;
        Ok(())
    }

    pub fn review_revision(&mut self, id: u64, accept: bool) -> Result<(), String> {
        let revision = self
            .revisions
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| no_revision(id))?;
        if !matches!(
            revision.status,
            RevisionStatus::InProgress | RevisionStatus::ReadyForReview
        ) {
            return Err("Revision has already been reviewed".into());
        }
        if accept && revision.status != RevisionStatus::ReadyForReview {
            return Err("Finish the revision before accepting it".into());
        }
        if revision.after.is_some() && !revision.matches_live(&self.objects) {
            return Err(if accept {
                "The scene changed after this revision; accepting it would close comments against different geometry"
            } else {
                "The scene changed after this revision; reverting would overwrite newer work"
            }
            .into());
        }
        let comments: Vec<u64> = revision.comment_ids().collect();
        if !accept && revision.after.is_none() {
            let changed = self.changed_objects(id);
            let r = self.revisions.iter_mut().find(|r| r.id == id).unwrap();
            r.after = Some(self.objects.clone());
            r.changed_object_ids = Some(changed);
        }
        if !accept {
            let kept: std::collections::HashMap<_, _> = self
                .objects
                .iter()
                .map(|o| (o.id, (o.visible, o.locked, o.library.clone())))
                .collect();
            self.objects = self
                .revisions
                .iter()
                .find(|r| r.id == id)
                .unwrap()
                .before_objects(&self.objects);
            for o in &mut self.objects {
                if let Some((visible, locked, library)) = kept.get(&o.id) {
                    o.visible = *visible;
                    o.locked = *locked;
                    o.library.clone_from(library);
                }
            }
            self.clear_all_selections();
            self.selection_volume = None;
            self.selected_object = None;
        }
        let revision = self.revisions.iter_mut().find(|r| r.id == id).unwrap();
        revision.at = crate::scene::now_seconds();
        revision.status = if accept { RevisionStatus::Accepted } else { RevisionStatus::Reverted };
        for cid in comments {
            let status = if accept { CommentStatus::Accepted } else { CommentStatus::Open };
            // The comment may have been deleted since.
            let _ = self.set_comment_status(cid, status);
        }
        self.preview_revision = None;
        self.prune_revision_geometry();
        Ok(())
    }

    /// Ask for changes: revert the revision and reopen its comments with the user's notes.
    pub fn request_revision_changes(&mut self, id: u64, notes: String) -> Result<(), String> {
        let status = self
            .revisions
            .iter()
            .find(|r| r.id == id)
            .ok_or_else(|| no_revision(id))?
            .status;
        if status == RevisionStatus::InProgress {
            return Err("Finish the revision before requesting changes".into());
        }
        self.review_revision(id, false)?;
        let r = self.revisions.iter_mut().find(|r| r.id == id).unwrap();
        let notes = notes.trim().to_string();
        r.change_request = (!notes.is_empty()).then(|| notes.clone());
        let comments: Vec<u64> = r.comment_ids().collect();
        for c in self.comments.iter_mut().filter(|c| !notes.is_empty() && comments.contains(&c.id)) {
            c.replies.push(crate::scene::CommentReply::new("user", notes.as_str()));
        }
        self.wake_agent();
        Ok(())
    }

    /// Shrink old snapshots: finished revisions keep only changed objects, and reviewed
    /// revisions beyond the most recent few keep only metadata.
    pub fn prune_revision_geometry(&mut self) {
        for r in &mut self.revisions {
            if r.status != RevisionStatus::InProgress {
                r.compact();
            }
        }
        let mut kept = 0;
        for r in self.revisions.iter_mut().rev() {
            if !matches!(r.status, RevisionStatus::Accepted | RevisionStatus::Reverted)
                || r.geometry_pruned
            {
                continue;
            }
            if kept < KEEP_REVIEWED_GEOMETRY {
                kept += 1;
                continue;
            }
            r.before.clear();
            r.after = None;
            r.geometry_pruned = true;
        }
        if self
            .preview_revision
            .is_some_and(|(id, _)| self.revisions.iter().any(|r| r.id == id && r.geometry_pruned))
        {
            self.preview_revision = None;
        }
    }

    pub fn changed_objects(&self, id: u64) -> Vec<u64> {
        self.revisions.iter().find(|r| r.id == id)
            .map(|r| r.changes(&self.objects).into_owned())
            .unwrap_or_default()
    }

    /// Read-only scene showing a revision's before or after state, if it still has geometry.
    pub fn revision_view(&self, id: u64, before: bool) -> Option<Scene> {
        let r = self.revisions.iter().find(|r| r.id == id)?;
        if r.geometry_pruned {
            return None;
        }
        let mut objects = if before {
            r.before_objects(&self.objects)
        } else {
            r.after_objects(&self.objects)
        };
        // Follow live visibility toggles on parts that exist in the live scene so the eye icon
        // and Isolate work consistently on both changed and unchanged parts during comparison.
        let live = by_id(&self.objects);
        for o in &mut objects {
            if let Some(live) = live.get(&o.id) {
                o.visible = live.visible;
            }
        }
        let mut display = Scene::empty();
        display.objects = objects;
        // Comparisons show geometry only; selection tint would read as a material change.
        // Leave mesh.version intact so the GPU cache stays warm across review frames
        // (MeshCacheKey tracks has_selected_faces separately).
        for o in &mut display.objects {
            if !o.mesh.selected_faces.is_empty() {
                o.mesh.selected_faces.clear();
            }
        }
        display.clip_plane = self.clip_plane;
        if self.highlight_changes {
            let changed: HashSet<_> = r.changes(&self.objects).iter().copied().collect();
            for o in &mut display.objects {
                if changed.contains(&o.id) {
                    o.color = [0.2, 0.85, 0.7];
                    o.emission_color = o.color;
                    o.emission_strength = 0.15;
                }
            }
        }
        Some(display)
    }

    /// The space the changed parts take up, before and after together, or that of one of them.
    pub fn changed_bounds(&self, id: u64, part: Option<u64>) -> Option<(glam::Vec3, glam::Vec3)> {
        let r = self.revisions.iter().find(|r| r.id == id && !r.geometry_pruned)?;
        // A compact revision already stores both sides of every changed part.
        // Framing one part should not rebuild two entire display scenes.
        if let Some(part) = part && r.partial && !r.changed().contains(&part) {
            return self.objects.iter().find(|o| o.id == part).and_then(crate::agent_tools::world_bounds);
        }
        let changed = (part.is_none() && !r.partial)
            .then(|| r.changes(&self.objects).iter().copied().collect::<HashSet<_>>());
        r.before.iter()
            .chain(r.after.as_deref().unwrap_or(&self.objects))
            .filter(|o| match part {
                Some(id) => o.id == id,
                None => changed.as_ref().is_none_or(|ids| ids.contains(&o.id)),
            })
            .filter_map(crate::agent_tools::world_bounds)
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    pub fn display_scene(&self) -> Cow<'_, Scene> {
        match self
            .preview_revision
            .and_then(|(id, before)| self.revision_view(id, before))
        {
            Some(view) => Cow::Owned(view),
            None => Cow::Borrowed(self),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;
    use glam::Vec3;

    #[test]
    fn mixed_changes_keep_order_and_later_work_on_both_sides() {
        let mut scene = Scene::empty();
        let add = |scene: &mut Scene, x| {
            let i = scene.add_mesh_object("Block", Mesh::cube(1.0), [0.5; 3]);
            scene.objects[i].transform.translation.x = x;
        };
        for x in [100.0, -7.0, 0.0, -3.0] {
            add(&mut scene, x);
        }
        let id = scene.begin_revision("Rebuild".into(), None).unwrap();
        scene.objects.retain(|o| o.id % 2 == 1);
        scene.objects[1].transform.translation.x = 5.0;
        add(&mut scene, 8.0);
        add(&mut scene, 10.0);
        assert_eq!(scene.changed_objects(id), [3, 5, 6, 2, 4]);
        let bounds = (Vec3::new(-7.5, -0.5, -0.5), Vec3::new(10.5, 0.5, 0.5));
        assert_eq!(scene.changed_bounds(id, None), Some(bounds));
        scene.finish_revision(id, "Done".into(), vec![]).unwrap();
        scene.objects[0].visible = false;
        add(&mut scene, 200.0);
        scene.highlight_changes = true;
        let ids = |s: &Scene| s.objects.iter().map(|p| p.id).collect::<Vec<_>>();
        let before = scene.revision_view(id, true).unwrap();
        assert_eq!(ids(&before), [1, 2, 3, 4, 7]);
        assert!(!before.objects[0].visible);
        assert_eq!(before.objects[1].color, [0.2, 0.85, 0.7]);
        assert_eq!(before.objects[4].color, [0.5; 3]);
        assert_eq!(scene.changed_bounds(id, None), Some(bounds));
        scene.review_revision(id, false).unwrap();
        assert_eq!(ids(&scene), ids(&before));
        let after = scene.revision_view(id, false).unwrap();
        assert_eq!(ids(&after), [1, 3, 7, 5, 6]);
        assert_eq!(after.objects[1].transform.translation.x, 5.0);
        assert_eq!(scene.changed_bounds(id, None), Some(bounds));
    }

    /// Run with `cargo test --locked time_split_view -- --ignored --nocapture`.
    #[test]
    #[ignore = "local comparison timing"]
    fn time_split_view() {
        let mut scene = Scene::empty();
        let mesh = Mesh::cube(1.0);
        for i in 0..6000 {
            scene.add_mesh_object(format!("Block {i}"), mesh.clone(), [0.8; 3]);
        }
        let id = scene.begin_revision("Paint".into(), None).unwrap();
        for part in scene.objects.iter_mut().step_by(2) {
            part.color = [0.3; 3];
        }
        scene.finish_revision(id, String::new(), vec![]).unwrap();
        scene.highlight_changes = true;
        let mut times = [std::time::Duration::ZERO; 9];
        for elapsed in &mut times {
            let start = std::time::Instant::now();
            for before in [true, false] {
                let view = std::hint::black_box(scene.revision_view(id, before)).unwrap();
                assert_eq!(view.objects.len(), 6000);
            }
            *elapsed = start.elapsed();
        }
        times.sort_unstable();
        eprintln!("Median time to build both sides of a 6,000-part comparison: {:?}", times[4]);
    }

    #[test]
    fn revision_view_follows_live_visibility_and_revert_clears_selection_volume() {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Body", Mesh::cube(1.0), [0.8; 3]);
        let rid = scene.begin_revision("Stretch".into(), None).unwrap();
        scene.objects[0].transform.scale = Vec3::new(1.0, 2.0, 1.0);
        scene.finish_revision(rid, "Stretched".into(), vec![]).unwrap();

        // Hiding a changed part in the live scene must hide it in both Before and After views.
        scene.objects[0].visible = false;
        assert!(!scene.revision_view(rid, true).unwrap().objects[0].visible);
        assert!(!scene.revision_view(rid, false).unwrap().objects[0].visible);
        scene.objects[0].visible = true;
        assert!(scene.revision_view(rid, true).unwrap().objects[0].visible);
        assert!(scene.revision_view(rid, false).unwrap().objects[0].visible);

        // Reverting a revision clears any active 3D selection volume.
        scene.selection_volume = Some(crate::scene::SelectionVolume::new(Vec3::ZERO, Vec3::ONE));
        scene.review_revision(rid, false).unwrap();
        assert!(scene.selection_volume.is_none());

        // Evicting a previewed revision at MAX_REVISIONS clears dangling preview_revision.
        let mut first_id = None;
        for i in 0..MAX_REVISIONS {
            let id = scene.begin_revision(format!("R{i}"), None).unwrap();
            if first_id.is_none() {
                first_id = Some(id);
            }
            scene.finish_revision(id, "ok".into(), vec![]).unwrap();
            scene.review_revision(id, true).unwrap();
        }
        let oldest = scene.revisions[0].id;
        scene.preview_revision = Some((oldest, true));
        let _ = scene.begin_revision("Overflow".into(), None).unwrap();
        assert!(scene.preview_revision.is_none());
    }
}

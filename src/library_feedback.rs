//! The user's comments on the asset library: on a collection, a folder in one, or an asset.
//!
//! Every project shares the library, so these comments are kept with it, in `comments.json`, and
//! not in a project: they are still there after another one is opened. `Scene::library` is a copy
//! of that file for everything that shows comments or hands them to an agent. Changes go to the
//! file first. Their numbers start at `FIRST_ID`, so a `comment_id` tells which kind is meant.
use crate::ipc::{IpcRequest, IpcResponse};
use crate::library::{self, AssetInfo};
use crate::scene::{CommentStatus, Scene, SpatialComment, is_user, now_seconds};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const FIRST_ID: u64 = 1_000_000;
const FILE: &str = "comments.json";
/// Held while `FILE` is read, changed and written.
const LOCK: &str = "comments.lock";
/// Moves kept for a comment that is being written meanwhile.
const MOVES: usize = 100;
/// Assets listed with one comment; `library_list` has all of them.
const LISTED: usize = 60;

/// What agents have to know about these comments, which their usual way of working does not fit.
const HOW_TO: &str = "Comments with `library` are about the asset library, which every project shares, not about this scene. \
Rename, move, group or delete with the library tools. To change a model: library_insert_asset, edit it, \
library_save_asset with the section, subsection and name in its reference and overwrite: true, then delete_object \
what you inserted. \
A revision covers only the scene, so do not begin one for these: when you are done, call update_comment with \
status ready_for_review and a reply that says what you changed.";

/// The place in the library a comment is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "path", rename_all = "snake_case")]
pub enum LibraryPlace {
    /// A collection, or a folder in one: `Castle game/Props`.
    Collection(String),
    /// `Section/Subsection/Name`.
    Asset(String),
}

impl LibraryPlace {
    pub fn path(&self) -> &str {
        match self {
            Self::Collection(path) | Self::Asset(path) => path,
        }
    }

    /// As people read it. The section of an asset only says where its files are.
    pub fn label(&self) -> String {
        match self {
            Self::Collection(path) => path.replace('/', " › "),
            Self::Asset(path) => path.rsplit('/').next().unwrap_or(path).to_string(),
        }
    }

    /// The asset this is about, if it is one that is still there.
    pub fn asset<'a>(&self, mut assets: impl Iterator<Item = &'a AssetInfo>) -> Option<&'a AssetInfo> {
        match self {
            Self::Asset(path) => assets.find(|a| same(&a.reference(), path)),
            Self::Collection(_) => None,
        }
    }

    /// Whether this is in the library now. Reads its folders.
    pub fn exists(&self) -> bool {
        let root = library::root();
        let sections = library::list(&root);
        match self {
            Self::Asset(_) => self.asset(sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets)).is_some(),
            Self::Collection(path) => library::collections(&root, &sections).iter().any(|c| same(&c.name, path)),
        }
    }

    /// Where this is once `from` has become `to`, if that moved it.
    fn moved(&self, from: &Self, to: &Self) -> Option<Self> {
        match (self, from, to) {
            (Self::Asset(path), Self::Asset(from), Self::Asset(_)) if same(path, from) => Some(to.clone()),
            (Self::Collection(path), Self::Collection(from), Self::Collection(to)) if library::is_within(path, from) => {
                let below = path.split('/').skip(from.split('/').count());
                Some(Self::Collection(std::iter::once(to.as_str()).chain(below).collect::<Vec<_>>().join("/")))
            }
            _ => None,
        }
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

pub fn is_library(comment: u64) -> bool {
    comment >= FIRST_ID
}

/// The number of a comment as the user reads it: `#03` in a project, `L03` in the library.
pub fn tag(comment: u64) -> String {
    match comment.checked_sub(FIRST_ID) {
        Some(n) => format!("L{n:02}"),
        None => format!("#{comment:02}"),
    }
}

/// A place that got another name or was moved. The numbers count up.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Move {
    number: u64,
    from: LibraryPlace,
    to: LibraryPlace,
}

/// Lets nobody else change the comments until the file it returns is dropped: a batch runs beside the
/// window, and other programs use the same library.
fn lock(root: &Path) -> Result<std::fs::File, String> {
    let failed = |e: std::io::Error| format!("Could not lock the comments on the library in {}: {e}", root.display());
    std::fs::create_dir_all(root).map_err(failed)?;
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(root.join(LOCK)).map_err(failed)?;
    file.lock().map_err(failed)?;
    Ok(file)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    last_id: u64,
    #[serde(default)]
    feedback_batch: u64,
    #[serde(default)]
    comments: Vec<SpatialComment>,
    #[serde(default)]
    moves: Vec<Move>,
}

impl Stored {
    fn read(path: &Path) -> Result<Self, String> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("Could not read the comments on the library in {}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("Could not read {}: {e}", path.display())),
        }
    }

    fn write(&self, path: &Path) -> Result<(), String> {
        let folder = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(folder).map_err(|e| format!("Could not create {}: {e}", folder.display()))?;
        let bytes = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        crate::project::atomic_write(path, &bytes, true)
    }

    fn comment(&mut self, id: u64) -> Result<&mut SpatialComment, String> {
        self.comments.iter_mut().find(|c| c.id == id).ok_or_else(|| format!("Comment {} not found", tag(id)))
    }
}

/// The comments on the library as they were last read.
#[derive(Clone, Debug, Default)]
pub struct LibraryFeedback {
    pub comments: Vec<SpatialComment>,
    /// Counts what the user sent, like `Scene::feedback_batch`.
    pub batch: u64,
    /// Why the comments cannot be read. The file is left as it is then.
    pub problem: Option<String>,
    moves: Vec<Move>,
    /// The file that was read, when it was written and its size.
    read: Option<(PathBuf, Option<(std::time::SystemTime, u64)>)>,
}

impl LibraryFeedback {
    /// Reads the file again if it has changed. Looking costs next to nothing.
    pub fn sync(&mut self) {
        let path = library::root().join(FILE);
        let written = std::fs::metadata(&path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        let found = Some((path, written));
        if self.read == found {
            return;
        }
        let read = Stored::read(&found.as_ref().unwrap().0);
        self.problem = read.as_ref().err().cloned();
        let stored = read.unwrap_or_default();
        (self.comments, self.batch, self.moves) = (stored.comments, stored.feedback_batch, stored.moves);
        self.read = found;
    }

    /// Takes a place along with every move after number `seen`. Returns the number of the last one.
    pub fn follow_moves(&self, place: Option<&mut LibraryPlace>, seen: u64) -> u64 {
        if let Some(place) = place {
            for m in self.moves.iter().filter(|m| m.number > seen) {
                if let Some(moved) = place.moved(&m.from, &m.to) {
                    *place = moved;
                }
            }
        }
        self.moves.last().map_or(0, |m| m.number)
    }

    fn edit<T>(&mut self, change: impl FnOnce(&mut Stored) -> Result<T, String>) -> Result<T, String> {
        let root = library::root();
        let path = root.join(FILE);
        let _lock = lock(&root)?;
        let mut stored = Stored::read(&path)?;
        let result = change(&mut stored)?;
        stored.write(&path)?;
        self.read = None;
        self.sync();
        Ok(result)
    }

    /// Adds a draft, or a comment the agent gets at once. Returns its id.
    pub fn add(&mut self, place: LibraryPlace, text: &str, send: bool) -> Result<u64, String> {
        self.edit(|stored| {
            let last = stored.comments.iter().map(|c| c.id).max().unwrap_or(0);
            stored.last_id = stored.last_id.max(last).max(FIRST_ID) + 1;
            stored.comments.push(SpatialComment {
                object_name: place.path().to_string(),
                library: Some(place),
                draft: !send,
                ..SpatialComment::general(stored.last_id, text)
            });
            stored.feedback_batch += send as u64;
            Ok(stored.last_id)
        })
    }

    pub fn drafts(&self) -> usize {
        self.comments.iter().filter(|c| c.draft && !c.resolved).count()
    }

    /// Hands every draft to the agent, or only this one. Returns how many there were.
    pub fn send(&mut self, only: Option<u64>) -> Result<usize, String> {
        if self.drafts() == 0 {
            return Ok(0);
        }
        self.edit(|stored| {
            let mut sent = 0;
            for c in stored.comments.iter_mut().filter(|c| c.draft && !c.resolved && only.is_none_or(|id| id == c.id)) {
                c.draft = false;
                c.at = now_seconds();
                sent += 1;
            }
            stored.feedback_batch += (sent > 0) as u64;
            Ok(sent)
        })
    }

    /// Changes the wording of a draft.
    pub fn reword(&mut self, id: u64, text: &str) -> Result<(), String> {
        self.edit(|stored| {
            stored.comment(id)?.comment = text.to_string();
            Ok(())
        })
    }

    pub fn delete(&mut self, id: u64) -> Result<(), String> {
        self.edit(|stored| {
            stored.comment(id)?;
            stored.comments.retain(|c| c.id != id);
            Ok(())
        })
    }

    /// Brings a deleted comment back.
    pub fn restore(&mut self, comment: SpatialComment) -> Result<(), String> {
        self.edit(|stored| {
            let at = stored.comments.partition_point(|c| c.id < comment.id);
            stored.comments.insert(at, comment);
            Ok(())
        })
    }

    /// `update_comment`: what the user does wakes the agent, as in a project.
    fn update(&mut self, id: u64, status: Option<CommentStatus>, reply: Option<&str>, author: &str) -> Result<SpatialComment, String> {
        self.edit(|stored| {
            let c = stored.comment(id)?;
            if let Some(status) = status {
                c.set_status(status);
            }
            let mut wake = is_user(author) && status == Some(CommentStatus::Open) && !c.draft;
            if let Some(text) = reply {
                wake |= c.reply(author, text);
                // There is no revision to send back, so an answer to finished work reopens it.
                if is_user(author) && status.is_none() && c.status == CommentStatus::ReadyForReview {
                    c.set_status(CommentStatus::Open);
                }
            }
            let c = c.clone();
            stored.feedback_batch += wake as u64;
            Ok(c)
        })
    }
}

/// Keeps comments with a place that got another name or was moved, and notes the move for a comment
/// that is still being written. The library has changed by then, so a file that cannot be read or
/// written only costs these comments their place.
fn follow(root: &Path, from: LibraryPlace, to: LibraryPlace) {
    let path = root.join(FILE);
    let Ok(_lock) = lock(root) else { return };
    let Ok(mut stored) = Stored::read(&path) else { return };
    for c in &mut stored.comments {
        if let Some(place) = c.library.as_ref().and_then(|place| place.moved(&from, &to)) {
            c.object_name = place.path().to_string();
            c.library = Some(place);
        }
    }
    let number = stored.moves.last().map_or(0, |m| m.number) + 1;
    stored.moves.push(Move { number, from, to });
    let old = stored.moves.len().saturating_sub(MOVES);
    stored.moves.drain(..old);
    let _ = stored.write(&path);
}

pub fn collection_renamed(root: &Path, from: &str, to: &str) {
    follow(root, LibraryPlace::Collection(from.to_string()), LibraryPlace::Collection(to.to_string()));
}

pub fn asset_moved(root: &Path, from: &str, to: &str) {
    follow(root, LibraryPlace::Asset(from.to_string()), LibraryPlace::Asset(to.to_string()));
}

/// These comments as agents get them, with what is in the place they are about.
pub fn for_agent<'a>(comments: impl Iterator<Item = &'a SpatialComment>) -> Vec<Value> {
    let mut library = None;
    comments
        .filter_map(|c| {
            let place = c.library.as_ref()?;
            let (assets, collections) = library.get_or_insert_with(|| {
                let sections = library::list(&library::root());
                let collections = library::collections(&library::root(), &sections);
                let assets = sections.into_iter().flat_map(|s| s.subsections).flat_map(|s| s.assets);
                (assets.collect::<Vec<_>>(), collections)
            });
            let mut about = json!({ "path": place.path() });
            match place {
                LibraryPlace::Asset(_) => {
                    let asset = place.asset(assets.iter());
                    about["kind"] = json!("asset");
                    about["exists"] = json!(asset.is_some());
                    if let Some(asset) = asset {
                        about["collections"] = json!(asset.collections);
                        about["parts"] = json!(asset.parts);
                        about["faces"] = json!(asset.faces);
                        about["thumbnail"] = json!(asset.thumbnail);
                    }
                }
                LibraryPlace::Collection(path) => {
                    about["kind"] = json!(if path.contains('/') { "folder" } else { "collection" });
                    about["exists"] = json!(collections.iter().any(|p| same(&p.name, path)));
                    let folders = collections.iter().filter(|p| !same(&p.name, path) && library::is_within(&p.name, path));
                    about["folders"] = folders.map(|p| p.name.as_str()).collect();
                    let inside: Vec<_> = assets.iter().filter(|a| a.in_collection(path)).collect();
                    about["assets"] = inside.iter().take(LISTED).map(|a| a.reference()).collect();
                    if inside.len() > LISTED {
                        about["assets_left_out"] = json!(format!("{} more; library_list with this collection has all", inside.len() - LISTED));
                    }
                }
            }
            Some(json!({
                "id": c.id,
                "label": tag(c.id),
                "library": about,
                "comment": c.comment,
                "status": c.status,
                "replies": c.replies,
                "resolved": c.resolved,
                "agent_reply": c.agent_reply,
                "awaits_agent": c.awaits_agent(),
                "draft": c.draft,
            }))
        })
        .collect()
}

/// Says in an answer that hands out comments how the ones on the library are to be handled.
pub fn explain(data: &mut Value, listed: usize, feedback: &LibraryFeedback) {
    if listed > 0 {
        data["library_note"] = json!(HOW_TO);
    }
    if let Some(problem) = &feedback.problem {
        data["library_problem"] = json!(problem);
    }
}

/// Why a tool that works on the scene cannot take this comment.
pub fn not_in_scene(id: u64) -> String {
    format!("Comment {id} ({}) is about the library, not the scene. {HOW_TO}", tag(id))
}

/// The comment tools for a comment on the library. `None` leaves the call to the others.
pub fn dispatch(req: &IpcRequest, scene: &mut Scene) -> Option<IpcResponse> {
    let args = &req.args;
    let id = args["comment_id"].as_u64().or_else(|| args["id"].as_u64()).filter(|&id| is_library(id))?;
    let text = |key: &str| args[key].as_str().filter(|t| !t.trim().is_empty());
    let author = args["author"].as_str().unwrap_or("Agent");
    let updated = match req.tool.as_str() {
        "update_comment" => {
            let status = match args.get("status").map(|s| serde_json::from_value(s.clone())) {
                Some(Err(_)) => return Some(IpcResponse::error("Invalid comment status")),
                status => status.and_then(Result::ok),
            };
            scene.library.update(id, status, text("reply"), author)
        }
        "resolve_comment" => {
            let done = args["resolved"].as_bool().unwrap_or(true);
            let status = if done { CommentStatus::Accepted } else { CommentStatus::Open };
            scene.library.update(id, Some(status), text("reply").or(text("agent_reply")), author)
        }
        "delete_comment" => {
            let deleted = scene.library.delete(id);
            if scene.active_comment_id == Some(id) {
                scene.active_comment_id = None;
            }
            return Some(match deleted {
                Ok(()) => IpcResponse::success(format!("Deleted comment {}", tag(id)), json!({})),
                Err(e) => IpcResponse::error(e),
            });
        }
        "select_comment_region" | "focus_comment" | "reattach_comment" => return Some(IpcResponse::error(not_in_scene(id))),
        _ => return None,
    };
    Some(match updated {
        Ok(c) => IpcResponse::success("Comment updated", json!({ "comment": for_agent([&c].into_iter()).pop() })),
        Err(e) => IpcResponse::error(e),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comment_loop_tests::Editor;

    fn ok(e: &mut Editor, tool: &str, args: Value) -> Value {
        let r = e.call(tool, args);
        assert!(r.ok, "{tool}: {}", r.message);
        r.data
    }

    /// A library with a barrel in `Castle/Props`, and the part it was saved from.
    fn library_with_a_barrel(name: &str) -> (Editor, PathBuf) {
        let root = std::env::temp_dir().join(format!("rust_modeler_feedback_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        let mut e = Editor::new();
        let args = json!({"name": "Barrel", "all": true, "collection": "Castle/Props", "description": "Oak", "tags": ["wood"], "thumbnail": false});
        ok(&mut e, "library_save_asset", args);
        (e, root)
    }

    fn collection(path: &str) -> LibraryPlace {
        LibraryPlace::Collection(path.into())
    }

    #[test]
    fn feedback_on_a_folder_from_the_first_word_to_the_verdict() {
        let (mut e, root) = library_with_a_barrel("loop");
        e.scene.library.sync();
        let id = e.scene.library.add(collection("Castle/Props"), "Too few barrels", false).unwrap();
        assert_eq!((id, tag(id)), (FIRST_ID + 1, "L01".to_string()));

        // A draft is the user's own until it is sent.
        assert_eq!(ok(&mut e, "get_comments", json!({}))["count"], 0);
        let before = ok(&mut e, "get_feedback_state", json!({}));
        assert_eq!((&before["drafts_pending"], &before["open_comments"]), (&json!(1), &json!(0)));
        ok(&mut e, "send_comments", json!({}));
        let since = before["feedback_batch"].as_u64().unwrap();
        let wait = json!({"since_batch": since, "timeout_seconds": 1});
        let heard = crate::listen::wait_for_feedback(&wait, |req| e.call(&req.tool, req.args.clone())).data;
        assert_eq!((&heard["woke"], &heard["comments"][0]["id"]), (&json!(true), &json!(id)));
        let about = &heard["comments"][0]["library"];
        assert_eq!((&about["kind"], &about["path"], &about["exists"]), (&json!("folder"), &json!("Castle/Props"), &json!(true)));
        assert_eq!(about["assets"], json!(["Castle/Props/Barrel"]));
        assert!(heard["library_note"].as_str().unwrap().contains("library_insert_asset"));

        // It belongs to the library, so another project shows it too, and the agent still knows it.
        ok(&mut e, "new_project", json!({"name": "Harbour"}));
        assert_eq!(ok(&mut e, "get_comments", json!({}))["comments"][0]["id"], id);

        // It takes no revision, and has no place in the scene.
        for (tool, args) in [
            ("begin_revision", json!({"label": "Barrels", "comment_id": id})),
            ("select_comment_region", json!({"comment_id": id})),
            ("capture_views", json!({"frame": "comment", "comment_id": id})),
        ] {
            let refused = e.call(tool, args);
            assert!(!refused.ok && refused.message.contains("about the library"), "{tool}: {}", refused.message);
        }

        // The place gets another name while the agent works on it.
        ok(&mut e, "report_progress", json!({"text": "Renaming the folder", "comment_id": id}));
        ok(&mut e, "library_edit_collection", json!({"collection": "Castle", "new_name": "Fortress"}));
        let done = json!({"comment_id": id, "status": "ready_for_review", "reply": "Added two barrels"});
        let answered = ok(&mut e, "update_comment", done.clone());
        assert_eq!(answered["comment"]["library"]["path"], "Fortress/Props");
        assert_eq!(answered["comment"]["awaits_agent"], false);

        // An answer sends finished work back, and wakes the agent.
        let batch = |e: &mut Editor| ok(e, "get_feedback_state", json!({}))["feedback_batch"].as_u64().unwrap();
        let seen = batch(&mut e);
        ok(&mut e, "update_comment", json!({"comment_id": id, "reply": "One more", "author": "You"}));
        assert_eq!((e.scene.comment(id).unwrap().status, batch(&mut e)), (CommentStatus::Open, seen + 1));
        ok(&mut e, "update_comment", done);
        ok(&mut e, "update_comment", json!({"comment_id": id, "status": "accepted", "author": "You"}));
        assert_eq!(ok(&mut e, "get_comments", json!({}))["count"], 0);
        assert_eq!(batch(&mut e), seen + 1);

        // Deleted, brought back, and the next one gets a number of its own.
        let c = e.scene.comment(id).unwrap().clone();
        ok(&mut e, "delete_comment", json!({"comment_id": id}));
        assert!(e.scene.comment(id).is_none() && !e.call("delete_comment", json!({"comment_id": id})).ok);
        assert_eq!(e.scene.library.add(collection("Fortress"), "Darker stone", true), Ok(id + 1));
        e.scene.library.restore(c.clone()).unwrap();
        assert_eq!(e.scene.comment(id), Some(&c));
        // Nothing of this was put in the project.
        assert!(e.scene.comments.is_empty() && !serde_json::to_string(&e.scene).unwrap().contains("Darker stone"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_comment_stays_with_its_asset() {
        let (mut e, root) = library_with_a_barrel("asset");
        let id = e.scene.library.add(LibraryPlace::Asset("Castle/Props/Barrel".into()), "Add iron rings", true).unwrap();
        let about = |e: &mut Editor| ok(e, "get_comments", json!({}))["comments"][0]["library"].clone();
        assert_eq!((&about(&mut e)["exists"], &about(&mut e)["faces"]), (&json!(true), &json!(6)));

        // The way the agent is told to change a model. The scene is as it was afterwards.
        ok(&mut e, "library_insert_asset", json!({"asset": "Castle/Props/Barrel"}));
        ok(&mut e, "edit_mesh", json!({"name": "Barrel", "operation": "subdivide"}));
        ok(&mut e, "library_save_asset", json!({"section": "Castle", "subsection": "Props", "name": "Barrel", "group": "Barrel", "overwrite": true, "thumbnail": false}));
        ok(&mut e, "delete_object", json!({"group": "Barrel"}));
        assert_eq!(e.scene.objects.len(), 1);
        let listed = ok(&mut e, "library_list", json!({}));
        let barrel = &listed["sections"][0]["subsections"][0]["assets"][0];
        assert_eq!((&barrel["description"], &barrel["tags"]), (&json!("Oak"), &json!(["wood"])), "{listed}");
        assert_eq!(barrel["collections"], json!(["Castle/Props"]));
        assert!(about(&mut e)["faces"].as_u64().unwrap() > 6);

        ok(&mut e, "library_move_asset", json!({"asset": "Barrel", "name": "Oak barrel"}));
        assert_eq!(about(&mut e)["path"], "Castle/Props/Oak barrel");
        ok(&mut e, "library_delete_asset", json!({"asset": "Oak barrel"}));
        assert_eq!(about(&mut e)["exists"], false);
        assert_eq!(e.scene.comment(id).unwrap().library.as_ref().unwrap().label(), "Oak barrel");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn comments_that_cannot_be_read_are_reported_and_kept() {
        let (mut e, root) = library_with_a_barrel("damaged");
        std::fs::write(root.join(FILE), "{ not json").unwrap();
        let answer = ok(&mut e, "get_comments", json!({}));
        assert!(answer["library_problem"].as_str().unwrap().contains("comments.json"), "{answer}");
        assert!(e.scene.library.add(collection("Castle"), "Taller", true).is_err());
        ok(&mut e, "library_edit_collection", json!({"collection": "Castle", "new_name": "Fortress"}));
        assert_eq!(std::fs::read_to_string(root.join(FILE)).unwrap(), "{ not json");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn comments_written_at_the_same_time_are_all_kept() {
        let (e, root) = library_with_a_barrel("together");
        const EACH: usize = 25;
        std::thread::scope(|threads| {
            for n in 0..4 {
                let root = &root;
                threads.spawn(move || {
                    crate::project::set_test_folder("RUST_MODELER_LIBRARY", root);
                    let mut library = LibraryFeedback::default();
                    for i in 0..EACH {
                        library.add(collection("Castle/Props"), &format!("{n} {i}"), true).unwrap();
                        asset_moved(root, &format!("Old/{n}/{i}"), &format!("New/{n}/{i}"));
                    }
                });
            }
        });
        let mut library = e.scene.library.clone();
        library.sync();
        let ids: std::collections::BTreeSet<u64> = library.comments.iter().map(|c| c.id).collect();
        assert_eq!((library.comments.len(), ids.len(), library.batch), (4 * EACH, 4 * EACH, 4 * EACH as u64));
        assert_eq!(library.moves.last().unwrap().number, 4 * EACH as u64);

        // Only the newest moves are kept, and a place follows those it has not seen.
        asset_moved(&root, "A/B/C", "A/B/D");
        library.sync();
        assert_eq!(library.moves.len(), MOVES);
        let mut place = LibraryPlace::Asset("a/b/c".into());
        let seen = library.follow_moves(Some(&mut place), 4 * EACH as u64);
        assert_eq!((place.path(), seen), ("A/B/D", 4 * EACH as u64 + 1));
        std::fs::remove_dir_all(&root).unwrap();
    }
}

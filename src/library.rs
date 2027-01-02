//! Asset library: reusable parts kept on disk as `Section/Subsection/Asset`, shared by every
//! project. Each asset is `<name>.asset.json` (its parts), `<name>.meta.json` (a small summary
//! read when listing) and an optional `<name>.png` thumbnail. Sections and subsections are
//! plain folders, so the library can also be organised with a file manager.
//!
//! What people see is simpler: the library has collections ("Castle game"), and a collection has
//! folders and assets. A folder is written as a path: `Castle game/Props/Lighting`. An asset can be
//! in several collections, in one place of each. Its `.meta.json` names these places, so they follow
//! it when it is moved, renamed or restored; `projects.json` also keeps empty ones. The files say
//! "projects", as collections were called at first.
use crate::camera::OrbitCamera;
use crate::history::UndoHistory;
use crate::ipc::{IpcRequest, IpcResponse, parse_vec3};
use crate::renderer::ViewportShading;
use crate::scene::{AssetLink, Scene, SceneObject, Transform, split_number};
use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_SUBSECTION: &str = "General";
const ASSET_EXT: &str = ".asset.json";
const META_EXT: &str = ".meta.json";
const THUMB_EXT: &str = ".png";
/// The one version before, as it was kept beside the asset before there was `VERSIONS_DIR`.
const BACKUP_EXT: &str = ".asset.json.bak";
/// Earlier versions, `<id>/<milliseconds>.asset.json` with a picture, so they stay with an asset that
/// is renamed or moved.
const VERSIONS_DIR: &str = ".versions";
const TRASH_DIR: &str = ".trash";
const COLLECTIONS_FILE: &str = "projects.json";
/// Marker written after bundled example assets have been copied once so deleting them stays deleted.
const SEEDED_MARKER: &str = ".examples_seeded";

/// Tools that never change the scene (they only touch library files).
pub const READ_ONLY: &[&str] = &[
    "library_list",
    "library_show",
    "library_save_asset",
    "library_create_section",
    "library_delete_asset",
    "library_delete_section",
    "library_move_asset",
    "library_export",
    "library_edit_collection",
    "library_delete_collection",
];
/// Library tools that write, rename, or delete files on disk: they do not change the live scene,
/// so they skip scene persistence, but they cannot run concurrently with other background
/// operations or be cancelled mid-write.
pub const DISK_WRITES: &[&str] = &[
    "library_save_asset",
    "library_create_section",
    "library_delete_asset",
    "library_delete_section",
    "library_move_asset",
    "library_export",
    "library_edit_collection",
    "library_delete_collection",
];
pub const GEOMETRY: &[&str] = &["library_insert_asset", "library_sync_copies"];
/// Tools worth running off the GUI thread (file parsing, thumbnail rendering).
pub const HEAVY: &[&str] = &["library_save_asset", "library_insert_asset", "library_sync_copies", "library_export"];

#[derive(Serialize, Deserialize)]
pub struct Asset {
    pub format_version: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub tags: Vec<String>,
    /// Parts in asset space: the centre of the asset's base sits at the origin.
    pub objects: Vec<SceneObject>,
    /// `AssetInfo::id`; empty when it has none.
    #[serde(skip)]
    pub id: String,
}

/// The summary stored next to an asset so listing never parses geometry.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct AssetMeta {
    /// Names the asset for the parts that came from it, whatever it is called and wherever it is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    id: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    parts: usize,
    #[serde(default)]
    faces: usize,
    #[serde(default)]
    size: [f32; 3],
    /// The collections the asset is in, each with its folder: `Castle game/Props`.
    #[serde(default, rename = "projects", skip_serializing_if = "Vec::is_empty")]
    collections: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AssetInfo {
    /// Empty for an asset from before there were ids, until it is used or saved again.
    #[serde(skip)]
    pub id: String,
    pub name: String,
    pub section: String,
    pub subsection: String,
    pub description: String,
    pub tags: Vec<String>,
    pub parts: usize,
    pub faces: usize,
    /// Bounding-box size in scene units.
    pub size: [f32; 3],
    /// Collections the asset is in, each with its folder: `Castle game/Props`.
    pub collections: Vec<String>,
    pub path: String,
    pub thumbnail: Option<String>,
    /// Seconds since the Unix epoch; changes when the asset is saved again.
    pub modified: u64,
    /// How many earlier versions there are.
    #[serde(skip)]
    pub versions: usize,
}

impl AssetInfo {
    /// `Section/Subsection/Name`, the reference accepted by the library tools.
    pub fn reference(&self) -> String {
        format!("{}/{}/{}", self.section, self.subsection, self.name)
    }

    /// The library location shown to the user, which can differ from the folders on disk.
    pub fn destination(&self) -> String {
        let places = if self.collections.is_empty() {
            "No collection".to_string()
        } else {
            self.collections.join(", ").replace('/', " › ")
        };
        format!("“{}” · {places}", self.name)
    }

    /// In this collection or folder, or in a folder below it.
    pub fn in_collection(&self, collection: &str) -> bool {
        self.collections.iter().any(|p| is_within(p, collection))
    }

    /// Directly in this collection or folder.
    pub fn is_at(&self, collection: &str) -> bool {
        self.collections.iter().any(|p| same_name(p, collection))
    }
}

/// A named collection of assets, or a folder in one.
#[derive(Clone, Debug, Serialize)]
pub struct AssetCollection {
    /// `Collection`, or `Collection/Folder/Folder` for a folder.
    pub name: String,
    /// How many assets are in it and in the folders below it.
    pub assets: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct Subsection {
    pub name: String,
    pub assets: Vec<AssetInfo>,
}

#[derive(Clone, Debug, Serialize)]
pub struct Section {
    pub name: String,
    pub subsections: Vec<Subsection>,
}

/// Library folder: `$RUST_MODELER_LIBRARY`, else `library` in the app's data folder.
pub fn root() -> PathBuf {
    crate::project::env_folder("RUST_MODELER_LIBRARY")
        .unwrap_or_else(|| crate::project::data_dir().join("library"))
}

/// Finds the bundled `assets/library` folder shipped with the app, if present.
fn bundled_examples_dir() -> Option<PathBuf> {
    let beside_exe = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("assets/library")));
    // The folder the app was started in comes last: it can be any project with an `assets/library`.
    let candidates = [
        beside_exe,
        Some(Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/library")),
        Some(PathBuf::from("assets/library")),
    ];
    candidates.into_iter().flatten().find(|p| p.is_dir())
}

/// Copies the bundled example assets into a fresh library on first launch.
/// Never touches a library that already has assets, collections, trash, or was seeded before.
pub fn seed_examples(root: &Path) {
    if let Some(bundled) = bundled_examples_dir()
        && let Err(e) = seed_examples_from(root, &bundled)
    {
        log::error!("The example assets are not all in the library: {e}");
    }
}

pub fn seed_examples_from(root: &Path, bundled: &Path) -> Result<usize, String> {
    if !bundled.is_dir() {
        return Ok(0);
    }
    let marker = root.join(SEEDED_MARKER);
    let already_used = marker.exists()
        || root.join(TRASH_DIR).exists()
        || root.join(COLLECTIONS_FILE).exists()
        || !list(root).is_empty();
    if already_used {
        return Ok(0);
    }
    fs::create_dir_all(root).map_err(|e| format!("Could not create library {}: {e}", root.display()))?;
    let mut copied = 0;
    for (section, section_dir) in sorted_dirs(bundled) {
        for (subsection, sub_dir) in sorted_dirs(&section_dir) {
            let dest_dir = root.join(&section).join(&subsection);
            fs::create_dir_all(&dest_dir)
                .map_err(|e| format!("Could not create {}: {e}", dest_dir.display()))?;
            for name in asset_names(&sub_dir) {
                for ext in [ASSET_EXT, META_EXT, THUMB_EXT] {
                    let src = sub_dir.join(format!("{name}{ext}"));
                    let dst = dest_dir.join(format!("{name}{ext}"));
                    if src.is_file() && !dst.exists() {
                        fs::copy(&src, &dst)
                            .map_err(|e| format!("Could not copy {}: {e}", src.display()))?;
                    }
                }
                copied += 1;
            }
        }
    }
    let src_collections = bundled.join(COLLECTIONS_FILE);
    let dst_collections = root.join(COLLECTIONS_FILE);
    if src_collections.is_file() && !dst_collections.exists() {
        fs::copy(&src_collections, &dst_collections)
            .map_err(|e| format!("Could not copy {}: {e}", src_collections.display()))?;
    }
    let _ = fs::write(&marker, b"1\n");
    Ok(copied)
}

/// Section, subsection and asset names become file names, so keep them to one safe path part.
pub fn clean_name(name: &str, what: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(format!("Give the {what} a name"));
    }
    if name.chars().count() > 80 {
        return Err(format!("The {what} name is too long (80 characters at most)"));
    }
    if name.starts_with('.')
        || name.ends_with('.')
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return Err(format!(
            "The {what} name '{name}' cannot start or end with a dot or contain / \\ : * ? \" < > |"
        ));
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let is_windows_reserved = matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_windows_reserved {
        return Err(format!("The {what} name '{name}' is a reserved system file name"));
    }
    Ok(name.to_string())
}

fn sorted_dirs(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| Some((e.file_name().to_str()?.to_string(), e.path())))
        .filter(|(name, _)| !name.starts_with('.'))
        .collect();
    out.sort_by_key(|(name, _)| name.to_lowercase());
    out
}

fn asset_info(dir: &Path, section: &str, subsection: &str, name: &str) -> AssetInfo {
    let path = dir.join(format!("{name}{ASSET_EXT}"));
    let meta: AssetMeta = fs::read(dir.join(format!("{name}{META_EXT}")))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let thumbnail = dir.join(format!("{name}{THUMB_EXT}"));
    let modified = fs::metadata(&path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let kept = dir.ancestors().nth(2).filter(|_| !meta.id.is_empty()).map(|root| root.join(VERSIONS_DIR).join(&meta.id));
    let kept = kept.and_then(|kept| fs::read_dir(kept).ok()).into_iter().flatten().flatten();
    let versions = kept.filter(|e| e.file_name().to_string_lossy().ends_with(ASSET_EXT)).count()
        + usize::from(dir.join(format!("{name}{BACKUP_EXT}")).exists());
    AssetInfo {
        id: meta.id,
        name: name.to_string(),
        section: section.to_string(),
        subsection: subsection.to_string(),
        description: meta.description,
        tags: meta.tags,
        parts: meta.parts,
        faces: meta.faces,
        size: meta.size,
        collections: meta.collections,
        path: path.to_string_lossy().into_owned(),
        thumbnail: thumbnail
            .exists()
            .then(|| thumbnail.to_string_lossy().into_owned()),
        modified,
        versions,
    }
}

fn asset_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name();
            let name = file.to_str()?.strip_suffix(ASSET_EXT)?;
            (entry.path().is_file() && !name.is_empty() && !name.starts_with('.'))
                .then(|| name.to_string())
        })
        .collect();
    names.sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
    names
}

/// Every section, subsection and asset, sorted by name. A missing library is an empty one.
pub fn list(root: &Path) -> Vec<Section> {
    sorted_dirs(root)
        .into_iter()
        .map(|(section, section_dir)| Section {
            subsections: sorted_dirs(&section_dir)
                .into_iter()
                .map(|(subsection, dir)| Subsection {
                    assets: asset_names(&dir)
                        .iter()
                        .map(|name| asset_info(&dir, &section, &subsection, name))
                        .collect(),
                    name: subsection,
                })
                .collect(),
            name: section,
        })
        .collect()
}

/// The section and subsection for a new asset when none are given, and whether that replaces an
/// asset. Names are unique in each place of a collection, not in the whole library: the asset of
/// that name in `collection` is replaced, and one that is elsewhere is never touched.
pub fn place_for(sections: &[Section], name: &str, collection: &str) -> (String, String, bool) {
    let assets = || sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets);
    let here = |a: &AssetInfo| if collection.is_empty() { a.collections.is_empty() } else { a.is_at(collection) };
    if let Some(asset) = assets().find(|a| same_name(&a.name, name.trim()) && here(a)) {
        return (asset.section.clone(), asset.subsection.clone(), true);
    }
    let (section, folder) = match collection.split_once('/') {
        Some((collection, folder)) => (collection, folder.replace('/', " - ")),
        None if collection.is_empty() => (DEFAULT_SUBSECTION, DEFAULT_SUBSECTION.to_string()),
        None => (collection, DEFAULT_SUBSECTION.to_string()),
    };
    // Room for a number within the 80 characters a name can have.
    let folder: String = folder.chars().take(70).collect();
    let folder = folder.trim_end_matches([' ', '.']);
    let subsection = (1..)
        .map(|n| if n == 1 { folder.to_string() } else { format!("{folder} {n}") })
        .find(|sub| {
            !assets().any(|a| {
                same_name(&a.section, section) && same_name(&a.subsection, sub) && same_name(&a.name, name.trim())
            })
        })
        .unwrap();
    (section.to_string(), subsection, false)
}

/// Names of sections, assets and collections that differ only in letter case are the same.
pub fn same_name(a: &str, b: &str) -> bool {
    if a.is_ascii() && b.is_ascii() { a.eq_ignore_ascii_case(b) } else { a.to_lowercase() == b.to_lowercase() }
}

fn saved_collections(root: &Path) -> Result<Vec<String>, String> {
    let path = root.join(COLLECTIONS_FILE);
    match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("Could not read {}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("Could not read {}: {e}", path.display())),
    }
}

fn write_collections(root: &Path, names: &[String]) -> Result<(), String> {
    fs::create_dir_all(root).map_err(|e| format!("Could not create {}: {e}", root.display()))?;
    let bytes = serde_json::to_vec_pretty(names).map_err(|e| e.to_string())?;
    crate::project::atomic_write(&root.join(COLLECTIONS_FILE), &bytes, false)
}

/// `path` is `parent` or a folder below it.
pub fn is_within(path: &str, parent: &str) -> bool {
    let (path, parent) = (path.to_lowercase(), parent.to_lowercase());
    path.strip_prefix(&parent).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// The collection a folder is in, or the collection itself.
pub fn collection_of(path: &str) -> &str {
    path.split('/').next().unwrap_or(path)
}

/// A collection with its folders, every name checked: `Castle game / Props` -> `Castle game/Props`.
pub fn clean_collection_path(path: &str) -> Result<String, String> {
    let names: Vec<String> = path
        .split('/')
        .enumerate()
        .map(|(i, name)| clean_name(name, if i == 0 { "collection" } else { "folder" }))
        .collect::<Result<_, _>>()?;
    if names.len() > 8 {
        return Err("Folders can be 7 levels deep at most".into());
    }
    Ok(names.join("/"))
}

/// Every collection followed by its folders, sorted by name: the saved ones and any that an
/// asset names.
pub fn collections(root: &Path, sections: &[Section]) -> Vec<AssetCollection> {
    let mut collections: Vec<AssetCollection> = Vec::new();
    // Each place, and every place above it.
    let mut count = |path: &str, assets: usize| {
        let ends = path.match_indices('/').map(|(i, _)| i).chain([path.len()]);
        for place in ends.map(|end| &path[..end]) {
            match collections.iter_mut().find(|p| same_name(&p.name, place)) {
                Some(collection) => collection.assets += assets,
                None => collections.push(AssetCollection { name: place.to_string(), assets }),
            }
        }
    };
    for name in saved_collections(root).unwrap_or_default() {
        count(&name, 0);
    }
    for asset in sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets) {
        for name in &asset.collections {
            count(name, 1);
        }
    }
    collections.sort_by_cached_key(|p| p.name.to_lowercase().split('/').map(str::to_string).collect::<Vec<_>>());
    collections
}

/// The collection or folder as it is spelled in the library.
fn find_collection(root: &Path, name: &str) -> Result<String, String> {
    let known = collections(root, &list(root));
    let path = clean_collection_path(name).unwrap_or_default();
    if let Some(collection) = known.iter().find(|p| same_name(&p.name, &path)) {
        return Ok(collection.name.clone());
    }
    let names: Vec<&str> = known.iter().map(|p| p.name.as_str()).collect();
    Err(if names.is_empty() {
        format!("No collection named '{name}'; there are none yet")
    } else {
        format!("No collection named '{name}'. There is: {}", names.join(", "))
    })
}

/// Adds an empty collection or folder, with the ones above it, or finds the one with that name.
/// Returns the path as spelled there.
pub fn create_collection(root: &Path, path: &str) -> Result<String, String> {
    let path = clean_collection_path(path)?;
    let known = collections(root, &list(root));
    let mut names = saved_collections(root)?;
    let mut place = String::new();
    let mut added = false;
    for name in path.split('/') {
        let next = if place.is_empty() { name.to_string() } else { format!("{place}/{name}") };
        place = match known.iter().find(|p| same_name(&p.name, &next)) {
            Some(existing) => existing.name.clone(),
            None => {
                names.push(next.clone());
                added = true;
                next
            }
        };
    }
    if added {
        write_collections(root, &names)?;
    }
    Ok(place)
}

/// Every asset in the collection or folder and below it.
fn collection_assets(root: &Path, collection: &str) -> Vec<AssetInfo> {
    list(root)
        .into_iter()
        .flat_map(|s| s.subsections)
        .flat_map(|s| s.assets)
        .filter(|a| a.in_collection(collection))
        .collect()
}

/// Gives a collection or folder another name; it stays where it is, with everything in it.
pub fn rename_collection(root: &Path, collection: &str, new_name: &str) -> Result<String, String> {
    let collection = find_collection(root, collection)?;
    let new_name = clean_name(new_name, if collection.contains('/') { "folder" } else { "collection" })?;
    let renamed = match collection.rsplit_once('/') {
        Some((parent, _)) => format!("{parent}/{new_name}"),
        None => new_name,
    };
    if !same_name(&collection, &renamed) && find_collection(root, &renamed).is_ok() {
        return Err(format!("'{renamed}' already exists"));
    }
    let depth = collection.split('/').count();
    // The path below the renamed name stays as it is.
    let rename = |path: &mut String| {
        if is_within(path, &collection) {
            let below: Vec<&str> = path.split('/').skip(depth).collect();
            *path = std::iter::once(renamed.as_str()).chain(below).collect::<Vec<_>>().join("/");
        }
    };
    let mut names = saved_collections(root)?;
    for info in collection_assets(root, &collection) {
        let mut meta = read_meta(&info)?;
        meta.collections.iter_mut().for_each(rename);
        write_meta(&info, &meta)?;
    }
    names.iter_mut().for_each(rename);
    if !names.iter().any(|n| same_name(n, &renamed)) {
        names.push(renamed.clone());
    }
    write_collections(root, &names)?;
    crate::library_feedback::collection_renamed(root, &collection, &renamed);
    Ok(renamed)
}

/// Deletes a collection, whose assets stay in the library, or a folder, whose assets go to the
/// place above it. The folders below go with it. Returns how many assets were in it.
pub fn delete_collection(root: &Path, collection: &str) -> Result<usize, String> {
    let collection = find_collection(root, collection)?;
    let mut names = saved_collections(root)?;
    let assets = collection_assets(root, &collection);
    for info in &assets {
        match collection.rsplit_once('/') {
            Some((parent, _)) => set_in_collection(info, parent, true)?,
            None => set_in_collection(info, &collection, false)?,
        }
    }
    names.retain(|p| !is_within(p, &collection));
    if let Some((parent, _)) = collection.rsplit_once('/')
        && !names.iter().any(|n| same_name(n, parent))
    {
        names.push(parent.to_string());
    }
    write_collections(root, &names)?;
    Ok(assets.len())
}

/// Puts an asset in a collection or one of its folders, which takes it out of the collection's other
/// folders. With `member` false it leaves a folder for the collection itself, and a collection for good.
/// The asset's files stay where they are.
pub fn set_in_collection(info: &AssetInfo, place: &str, member: bool) -> Result<(), String> {
    let mut meta = read_meta(info)?;
    let collection = collection_of(place);
    let before = meta.collections.clone();
    if member {
        meta.collections.retain(|p| !same_name(collection_of(p), collection));
        meta.collections.push(place.to_string());
    } else if meta.collections.iter().any(|p| is_within(p, place)) {
        meta.collections.retain(|p| !same_name(collection_of(p), collection));
        if place.contains('/') {
            meta.collections.push(collection.to_string());
        }
    }
    if meta.collections == before {
        return Ok(());
    }
    // Where it is does not say in which order it got there.
    meta.collections.sort_by_key(|p| p.to_lowercase());
    write_meta(info, &meta)
}

fn meta_path(info: &AssetInfo) -> PathBuf {
    Path::new(&info.path).with_file_name(format!("{}{META_EXT}", info.name))
}

/// The stored summary, or a new one for an asset file that was copied in without it.
fn read_meta(info: &AssetInfo) -> Result<AssetMeta, String> {
    if let Some(meta) = fs::read(meta_path(info)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()) {
        return Ok(meta);
    }
    let asset = load_asset(info)?;
    let (min, max) = bounds_of(&asset.objects).unwrap_or_default();
    Ok(AssetMeta {
        id: String::new(),
        parts: asset.objects.len(),
        faces: asset.objects.iter().map(|o| o.mesh.faces.len()).sum(),
        size: (max - min).to_array(),
        description: asset.description,
        tags: asset.tags,
        collections: Vec::new(),
    })
}

fn write_meta(info: &AssetInfo, meta: &AssetMeta) -> Result<(), String> {
    let bytes = serde_json::to_vec(meta).map_err(|e| e.to_string())?;
    crate::project::atomic_write(&meta_path(info), &bytes, false)
}

/// `parent/name`, reusing an existing folder that differs only in letter case so "chairs"
/// and "Chairs" never become two sections.
fn folder(parent: &Path, name: &str) -> PathBuf {
    sorted_dirs(parent)
        .into_iter()
        .find(|(existing, _)| existing.to_lowercase() == name.to_lowercase())
        .map_or_else(|| parent.join(name), |(_, path)| path)
}

pub fn create_section(root: &Path, section: &str, subsection: Option<&str>) -> Result<PathBuf, String> {
    let mut dir = folder(root, &clean_name(section, "section")?);
    if let Some(sub) = subsection {
        dir = folder(&dir, &clean_name(sub, "subsection")?);
    }
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    Ok(dir)
}

/// The section and subsection names as spelled on disk for a `root/Section/Subsection` folder.
fn folder_names(dir: &Path, section: String, subsection: String) -> (String, String) {
    let name = |p: Option<&Path>| p.and_then(|p| p.file_name()).and_then(|n| n.to_str()).map(str::to_string);
    (name(dir.parent()).unwrap_or(section), name(Some(dir)).unwrap_or(subsection))
}

/// Removes an empty subsection, or a section whose subsections are all empty.
pub fn delete_section(root: &Path, section: &str, subsection: Option<&str>) -> Result<(), String> {
    let section_dir = folder(root, &clean_name(section, "section")?);
    let dirs = match subsection {
        Some(sub) => vec![folder(&section_dir, &clean_name(sub, "subsection")?)],
        None => {
            let mut dirs: Vec<PathBuf> = sorted_dirs(&section_dir).into_iter().map(|(_, p)| p).collect();
            dirs.push(section_dir.clone());
            dirs
        }
    };
    if !dirs.last().is_some_and(|d| d.is_dir()) {
        return Err("That section does not exist".into());
    }
    // Check everything first so a refused delete leaves the section untouched.
    for dir in &dirs {
        let occupied = fs::read_dir(dir)
            .map_err(|e| e.to_string())?
            .flatten()
            .any(|e| {
                let p = e.path();
                if subsection.is_none() && *dir == section_dir {
                    !dirs.contains(&p)
                } else {
                    true
                }
            });
        if occupied {
            return Err("Only empty sections can be deleted; move or delete its assets first".into());
        }
    }
    for dir in &dirs {
        fs::remove_dir(dir).map_err(|e| format!("Could not delete {}: {e}", dir.display()))?;
    }
    Ok(())
}

/// Finds an asset from `Section/Subsection/Name`, or from a bare name when it is unambiguous.
pub fn find_asset(root: &Path, reference: &str) -> Result<AssetInfo, String> {
    let parts: Vec<&str> = reference.split('/').map(str::trim).collect();
    let all = || list(root).into_iter().flat_map(|s| s.subsections).flat_map(|s| s.assets);
    let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
    let found: Vec<AssetInfo> = match parts.as_slice() {
        [section, subsection, name] => all()
            .filter(|a| same(&a.section, section) && same(&a.subsection, subsection) && same(&a.name, name))
            .collect(),
        [name] => all().filter(|a| same(&a.name, name)).collect(),
        _ => return Err("Name the asset as 'Section/Subsection/Name'".into()),
    };
    if let [section, subsection, name] = parts.as_slice() {
        if let Some(exact) = found.iter().find(|a| {
            a.section == *section && a.subsection == *subsection && a.name == *name
        }) {
            return Ok(exact.clone());
        }
    }
    match found.len() {
        0 => Err(format!("No library asset named '{reference}'")),
        1 => Ok(found.into_iter().next().unwrap()),
        _ => Err(format!(
            "Several assets are named '{reference}': {}. Use the full 'Section/Subsection/Name'.",
            found.iter().map(AssetInfo::reference).collect::<Vec<_>>().join(", ")
        )),
    }
}

fn new_id() -> String {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let count = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("{now:x}-{:x}-{count:x}", std::process::id())
}

/// The asset with this id. Files copied with a file manager share one, and then it is none of them:
/// an update must never replace the wrong asset.
pub fn find_by_id<'a>(sections: &'a [Section], id: &str) -> Option<&'a AssetInfo> {
    let mut found =
        sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets).filter(|a| !id.is_empty() && a.id == id);
    found.next().filter(|_| found.next().is_none())
}

/// Finds an asset and loads it to put it in a scene. One from before there were ids gets its id
/// here; in a library that cannot be written the copy is just not tied to it.
pub fn open_asset(root: &Path, reference: &str) -> Result<(AssetInfo, Asset), String> {
    let mut info = find_asset(root, reference)?;
    if info.id.is_empty()
        && let Ok(mut meta) = read_meta(&info)
    {
        meta.id = new_id();
        if write_meta(&info, &meta).is_ok() {
            info.id = meta.id;
        }
    }
    let asset = load_asset(&info)?;
    Ok((info, asset))
}

fn bounds_of(objects: &[SceneObject]) -> Option<(Vec3, Vec3)> {
    objects
        .iter()
        .filter_map(crate::agent_tools::world_bounds)
        .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
}

pub struct SaveOptions<'a> {
    pub section: &'a str,
    pub subsection: &'a str,
    pub name: &'a str,
    pub description: &'a str,
    pub tags: Vec<String>,
    pub overwrite: bool,
}

/// Saves the parts at `indices` as one asset and returns its listing entry.
pub fn save_asset(root: &Path, scene: &Scene, indices: &[usize], options: SaveOptions) -> Result<AssetInfo, String> {
    write_asset(root, indices.iter().filter_map(|&i| scene.objects.get(i)).cloned().collect(), options)
}

/// The ids of the parts in an asset: 1, 2, 3 and so on.
fn count_up() -> impl FnMut() -> u64 {
    let mut last = 0;
    move || {
        last += 1;
        last
    }
}

/// Makes these parts what an asset has: standing in the middle of the floor, with nothing of the scene
/// they are from. Returns their size, or `None` when there is no geometry.
fn stand_alone(objects: &mut Vec<SceneObject>) -> Option<Vec3> {
    objects.retain(|o| !o.mesh.faces.is_empty());
    let (min, max) = bounds_of(objects)?;
    let base = Vec3::new((min.x + max.x) * 0.5, min.y, (min.z + max.z) * 0.5);
    let cutters = crate::parametric::cutters(objects);
    for object in objects.iter_mut() {
        // What holes are cut with stays hidden.
        object.visible |= !cutters.contains(&object.id);
        object.locked = false;
        object.library = None;
        object.mesh.clear_selection();
        object.transform.translation -= base;
    }
    crate::parametric::renumber(objects, count_up());
    Some(max - min)
}

fn write_asset(root: &Path, mut objects: Vec<SceneObject>, options: SaveOptions) -> Result<AssetInfo, String> {
    let section = clean_name(options.section, "section")?;
    let subsection = clean_name(options.subsection, "subsection")?;
    let name = clean_name(options.name, "asset")?;
    let size = stand_alone(&mut objects).ok_or("Choose at least one part with geometry to save")?;
    let dir = create_section(root, &section, Some(&subsection))?;
    let (section, subsection) = folder_names(&dir, section, subsection);
    let folded_name = name.to_lowercase();
    let matching: Vec<String> = asset_names(&dir)
        .into_iter()
        .filter(|existing| existing.to_lowercase() == folded_name)
        .collect();
    let name = match matching.as_slice() {
        [] => name,
        _ if !options.overwrite => return Err(format!(
            "'{section}/{subsection}/{name}' already exists; pick another name or overwrite it"
        )),
        [existing] => existing.clone(),
        _ if matching.contains(&name) => name,
        _ => return Err("Several assets match that name. Enter the exact name to replace it.".into()),
    };
    let path = dir.join(format!("{name}{ASSET_EXT}"));
    // A replaced asset stays the same one, in the same collections.
    let replaced = (!matching.is_empty()).then(|| asset_info(&dir, &section, &subsection, &name));
    let (id, collections) = replaced.as_ref().map(|r| (r.id.clone(), r.collections.clone())).unwrap_or_default();
    let known = !id.is_empty();
    let meta = AssetMeta {
        id: if known { id } else { new_id() },
        description: options.description.trim().to_string(),
        tags: options.tags,
        parts: objects.len(),
        faces: objects.iter().map(|o| o.mesh.faces.len()).sum(),
        size: size.to_array(),
        collections,
    };
    let asset = Asset {
        format_version: 1,
        name: name.clone(),
        description: meta.description.clone(),
        tags: meta.tags.clone(),
        objects,
        id: meta.id.clone(),
    };
    let bytes = serde_json::to_vec(&asset).map_err(|e| e.to_string())?;
    if let Some(replaced) = replaced {
        // Saving the same model again is no new version.
        if known && fs::read(&path).is_ok_and(|now| now == bytes) {
            return Ok(replaced);
        }
        keep_version(root, &replaced, &meta.id)?;
    }
    crate::project::atomic_write(&path, &bytes, false)?;
    let bytes = serde_json::to_vec(&meta).map_err(|e| e.to_string())?;
    crate::project::atomic_write(&dir.join(format!("{name}{META_EXT}")), &bytes, false)?;
    // A thumbnail from an earlier version would show the wrong model.
    let _ = fs::remove_file(dir.join(format!("{name}{THUMB_EXT}")));
    Ok(asset_info(&dir, &section, &subsection, &name))
}

/// An asset as it was before it was replaced.
#[derive(Clone, Debug, PartialEq)]
pub struct Version {
    /// When it was saved, in milliseconds since the Unix epoch.
    pub saved: u64,
    pub path: PathBuf,
    pub thumbnail: PathBuf,
}

const MAX_VERSIONS: usize = 10;
/// The newest ones are all kept. Of the ones before, only the last of each day is, so that saving
/// often for an hour does not push out what the asset was last week.
const RECENT_VERSIONS: usize = 5;
/// The versions of one asset together, so a very large one has fewer. The newest is always kept.
const MAX_VERSION_BYTES: u64 = 500_000_000;

/// The earlier versions of an asset, the newest first.
pub fn versions(root: &Path, info: &AssetInfo) -> Vec<Version> {
    if info.id.is_empty() {
        return Vec::new();
    }
    let dir = root.join(VERSIONS_DIR).join(&info.id);
    let _ = take_in_backup(&dir, info);
    versions_in(&dir)
}

fn versions_in(dir: &Path) -> Vec<Version> {
    let files = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut found: Vec<Version> = files
        .filter_map(|file| {
            let saved: u64 = file.file_name().to_str()?.strip_suffix(ASSET_EXT)?.parse().ok()?;
            Some(Version { saved, path: file.path(), thumbnail: dir.join(format!("{saved}{THUMB_EXT}")) })
        })
        .collect();
    found.sort_by_key(|v| std::cmp::Reverse(v.saved));
    found
}

fn saved_at(path: &Path) -> u64 {
    let time = fs::metadata(path).and_then(|m| m.modified()).ok();
    time.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

/// Makes the backup that used to be beside an asset one of its versions.
fn take_in_backup(dir: &Path, info: &AssetInfo) -> std::io::Result<()> {
    let backup = Path::new(&info.path).with_file_name(format!("{}{BACKUP_EXT}", info.name));
    if !backup.exists() {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    fs::rename(&backup, dir.join(format!("{}{ASSET_EXT}", saved_at(&backup))))
}

/// Keeps the asset as it is now, which is about to be replaced, as a version of the asset `id`.
fn keep_version(root: &Path, info: &AssetInfo, id: &str) -> Result<(), String> {
    let dir = root.join(VERSIONS_DIR).join(id);
    let keep = || -> std::io::Result<()> {
        fs::create_dir_all(&dir)?;
        take_in_backup(&dir, info)?;
        let now = Path::new(&info.path);
        // Two of the same moment are two versions.
        let newest = versions_in(&dir).first().map_or(0, |v| v.saved);
        let saved = saved_at(now).max(newest + 1);
        // A second name for the same file, which takes no time or space: `atomic_write` puts a new file in
        // the asset's place and leaves this one alone. Not every disk can do that.
        let kept = dir.join(format!("{saved}{ASSET_EXT}"));
        if fs::hard_link(now, &kept).is_err() {
            let temp = dir.join(format!(".{saved}.tmp"));
            fs::copy(now, &temp)?;
            fs::rename(&temp, kept)?;
        }
        if let Some(picture) = &info.thumbnail {
            let _ = fs::copy(picture, dir.join(format!("{saved}{THUMB_EXT}")));
        }
        Ok(())
    };
    keep().map_err(|e| format!("Could not keep the version before in {}: {e}", dir.display()))?;
    let (mut kept, mut bytes) = (0, 0);
    let mut day_after = u64::MAX;
    for version in versions_in(&dir) {
        let day = version.saved / (24 * 60 * 60 * 1000);
        let size = fs::metadata(&version.path).map_or(0, |m| m.len());
        let fits = kept == 0 || (kept < MAX_VERSIONS && bytes + size <= MAX_VERSION_BYTES);
        if fits && (kept < RECENT_VERSIONS || day != day_after) {
            kept += 1;
            bytes += size;
        } else {
            let _ = fs::remove_file(&version.path);
            let _ = fs::remove_file(&version.thumbnail);
        }
        day_after = day;
    }
    Ok(())
}

/// Makes an earlier version the asset again. What it is now becomes a version too, so this can be
/// turned back the same way.
pub fn restore_version(root: &Path, info: &AssetInfo, version: &Version) -> Result<AssetInfo, String> {
    let earlier = AssetInfo { path: version.path.to_string_lossy().into_owned(), ..info.clone() };
    let objects = load_asset(&earlier)?.objects;
    write_asset(
        root,
        objects,
        SaveOptions {
            section: &info.section,
            subsection: &info.subsection,
            name: &info.name,
            description: &info.description,
            tags: info.tags.clone(),
            overwrite: true,
        },
    )
}

pub fn load_asset(info: &AssetInfo) -> Result<Asset, String> {
    let bytes = fs::read(&info.path).map_err(|e| format!("Could not open {}: {e}", info.path))?;
    let mut asset: Asset =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid asset file {}: {e}", info.path))?;
    if asset.format_version != 1 {
        return Err("Unsupported asset version".into());
    }
    // The library filename is authoritative after an asset is renamed or moved.
    asset.name.clone_from(&info.name);
    asset.id.clone_from(&info.id);
    // Reuse the project checks (finite positions, face indices, voxel grids, transforms).
    let mut check = Scene::empty();
    crate::parametric::renumber(&mut asset.objects, count_up());
    check.objects = std::mem::take(&mut asset.objects);
    check.validate().map_err(|e| format!("Invalid asset file {}: {e}", info.path))?;
    asset.objects = check.objects;
    if asset.objects.is_empty() {
        return Err(format!("Asset file {} has no parts", info.path));
    }
    Ok(asset)
}

/// Renders the asset's thumbnail next to it. Needs a GPU adapter, so callers treat failure as
/// "no thumbnail".
pub fn render_thumbnail(info: &AssetInfo) -> Result<String, String> {
    render_picture(info, load_asset(info)?.objects)
}

/// The picture of an asset that the scene is, which a large one does not have to be read again for.
pub fn render_project_thumbnail(info: &AssetInfo, scene: &Scene) -> Result<String, String> {
    render_picture(info, Update::Model(&info.id).parts(scene, &[]).into_iter().map(|i| scene.objects[i].clone()).collect())
}

fn render_picture(info: &AssetInfo, mut objects: Vec<SceneObject>) -> Result<String, String> {
    stand_alone(&mut objects);
    let mut scene = Scene::empty();
    scene.objects = objects;
    let bounds = bounds_of(&scene.objects).ok_or("Asset has no geometry")?;
    let (width, height) = (480, 360);
    let mut camera = OrbitCamera {
        aspect: width as f32 / height as f32,
        yaw: 0.7,
        pitch: 0.45,
        ..Default::default()
    };
    crate::agent_tools::frame_camera(&mut camera, bounds, 1.15);
    let path = Path::new(&info.path)
        .with_file_name(format!("{}{THUMB_EXT}", info.name));
    crate::renderer::render_scene_headless_to_png(
        &camera,
        &scene,
        ViewportShading::StudioLit,
        false,
        false,
        width,
        height,
        &path,
    )?;
    Ok(path.to_string_lossy().into_owned())
}

/// Moves an asset to the library's `.trash` folder (recoverable with a file manager).
pub fn delete_asset(root: &Path, info: &AssetInfo) -> Result<(), String> {
    let trash = root.join(TRASH_DIR);
    fs::create_dir_all(&trash).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let prefix = format!("{stamp} {} - {} - ", info.section, info.subsection);
    move_files(info, &trash, &prefix, &info.name)?;
    let versions = root.join(VERSIONS_DIR).join(&info.id);
    if !info.id.is_empty() && versions.exists() {
        // The asset itself is safe in the trash, so this may fail.
        let _ = fs::rename(&versions, trash.join(format!("{prefix}{}.versions", info.name)));
    }
    Ok(())
}

fn move_files(info: &AssetInfo, to_dir: &Path, prefix: &str, new_name: &str) -> Result<(), String> {
    let from_dir = Path::new(&info.path).parent().unwrap_or(Path::new("."));
    // The asset file goes last so a failure part-way never leaves a listed asset without data.
    for ext in [THUMB_EXT, META_EXT, BACKUP_EXT, ASSET_EXT] {
        let from = from_dir.join(format!("{}{ext}", info.name));
        if !from.exists() {
            continue;
        }
        let to = to_dir.join(format!("{prefix}{new_name}{ext}"));
        fs::rename(&from, &to).map_err(|e| format!("Could not move {}: {e}", from.display()))?;
    }
    Ok(())
}

/// Moves and/or renames an asset.
pub fn move_asset(root: &Path, info: &AssetInfo, section: &str, subsection: &str, name: &str) -> Result<AssetInfo, String> {
    let section = clean_name(section, "section")?;
    let subsection = clean_name(subsection, "subsection")?;
    let name = clean_name(name, "asset")?;
    let dir = create_section(root, &section, Some(&subsection))?;
    let (section, subsection) = folder_names(&dir, section, subsection);
    let target = dir.join(format!("{name}{ASSET_EXT}"));
    if target == Path::new(&info.path) {
        return Ok(info.clone());
    }
    let folded_name = name.to_lowercase();
    // Windows and macOS find the asset itself under its new name when only the capitals change.
    let from_dir = Path::new(&info.path).parent().unwrap_or(Path::new("."));
    let case_only = from_dir == dir && info.name.to_lowercase() == folded_name;
    if (!case_only && target.exists()) || asset_names(&dir).iter().any(|existing| {
        existing.to_lowercase() == folded_name
            && dir.join(format!("{existing}{ASSET_EXT}")) != Path::new(&info.path)
    }) {
        return Err(format!("'{section}/{subsection}/{name}' already exists"));
    }
    if !case_only {
        let _ = fs::remove_file(dir.join(format!("{name}{THUMB_EXT}")));
    }
    move_files(info, &dir, "", &name)?;
    let moved = asset_info(&dir, &section, &subsection, &name);
    crate::library_feedback::asset_moved(root, &info.reference(), &moved.reference());
    Ok(moved)
}

/// Where exported assets are going, which decides naming and defaults.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum ExportTarget {
    /// `snake_case` files, parts merged by material, optional collision shapes.
    #[default]
    Godot,
    /// Original names, every part its own object, no collision helpers.
    Blender,
}

impl ExportTarget {
    pub fn from_name(name: &str) -> Result<Self, String> {
        match name.trim().to_lowercase().as_str() {
            "" | "godot" => Ok(ExportTarget::Godot),
            "blender" => Ok(ExportTarget::Blender),
            other => Err(format!("Unknown target '{other}'. Use godot or blender.")),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ExportTarget::Godot => "godot",
            ExportTarget::Blender => "blender",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ExportOptions {
    pub target: ExportTarget,
    pub collision: crate::gltf::Collision,
    /// `None` = the target's default (merged for Godot, separate for Blender).
    pub merge: Option<bool>,
    pub scale: f32,
    /// Triangle budget per asset; `None` exports every triangle.
    pub max_triangles: Option<usize>,
    /// Bake colours into a texture of this size instead of vertex colours.
    pub bake_texture: Option<u32>,
    /// Write the files into the folders of this collection.
    pub collection: Option<String>,
}

/// Where an asset is written under `directory`: `section/subsection/name.glb`, or, exported as
/// part of a collection, `collection/folder/name.glb` with the collection's own folders.
pub fn export_path(info: &AssetInfo, directory: &Path, target: ExportTarget, collection: Option<&str>) -> PathBuf {
    let spell = |name: &str| match target {
        ExportTarget::Godot => crate::gltf::snake_case(name),
        ExportTarget::Blender => name.to_string(),
    };
    let place = collection.and_then(|collection| {
        info.collections.iter().find(|p| same_name(collection_of(p), collection_of(collection)))
    });
    let folder = match place {
        Some(place) => place.split('/').fold(directory.to_path_buf(), |dir, name| dir.join(spell(name))),
        None => directory.join(spell(&info.section)).join(spell(&info.subsection)),
    };
    folder.join(format!("{}.glb", spell(&info.name)))
}

/// Detect export names that would overwrite one another in the same batch.
pub fn check_export_paths<'a>(
    assets: impl IntoIterator<Item = &'a AssetInfo>,
    directory: &Path,
    target: ExportTarget,
    collection: Option<&str>,
) -> Result<(), String> {
    let mut seen = std::collections::HashMap::new();
    for asset in assets {
        let path = export_path(asset, directory, target, collection);
        if let Some(previous) = seen.insert(path.clone(), asset) {
            return Err(format!(
                "'{}' and '{}' both export to {}. Rename one of the assets or export them to separate folders.",
                previous.reference(), asset.reference(), path.display()
            ));
        }
    }
    Ok(())
}

/// Writes one asset as a `.glb` for Godot or Blender and returns the file and what it holds.
pub fn export_asset(
    info: &AssetInfo,
    directory: &Path,
    options: &ExportOptions,
) -> Result<(PathBuf, crate::gltf::ExportReport), String> {
    let asset = load_asset(info)?;
    let path = export_path(info, directory, options.target, options.collection.as_deref());
    let godot = options.target == ExportTarget::Godot;
    let gltf = crate::gltf::GltfOptions {
        root_name: asset.name.clone(),
        merge: options.merge.unwrap_or(godot),
        // Collision hints are a Godot import convention; Blender would show them as meshes.
        collision: if godot { options.collision } else { crate::gltf::Collision::None },
        scale: options.scale,
        center_base: false,
        max_triangles: options.max_triangles,
        godot,
        bake_texture: options.bake_texture,
    };
    let parts: Vec<&SceneObject> = asset.objects.iter().collect();
    let report = crate::gltf::export_glb(&parts, &path, &gltf)?;
    Ok((path, report))
}

/// Export choices remembered between sessions, kept in the library folder.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExportPrefs {
    pub directory: String,
    pub target: String,
    pub collision: String,
    pub merge: bool,
    #[serde(default)]
    pub max_triangles: Option<usize>,
    #[serde(default)]
    pub bake_texture: Option<u32>,
}

pub fn load_export_prefs(root: &Path) -> Option<ExportPrefs> {
    serde_json::from_slice(&fs::read(root.join("export.json")).ok()?).ok()
}

pub fn save_export_prefs(root: &Path, prefs: &ExportPrefs) {
    if fs::create_dir_all(root).is_ok() {
        if let Ok(bytes) = serde_json::to_vec_pretty(prefs) {
            let _ = fs::write(root.join("export.json"), bytes);
        }
    }
}

/// A group name not used by any part yet: `Chair`, then `Chair 2`, `Chair 3`…
pub fn unique_group(scene: &Scene, base: &str) -> String {
    let taken = |candidate: &str| {
        let prefix = format!("{}/", candidate.to_lowercase());
        scene.objects.iter().any(|o| {
            let name = o.name.to_lowercase();
            name == candidate.to_lowercase() || name.starts_with(&prefix)
        })
    };
    (1..)
        .map(|n| if n == 1 { base.to_string() } else { format!("{base} {n}") })
        .find(|candidate| !taken(candidate))
        .unwrap()
}

/// Adds the parts of one model to the scene and returns their indices. A single part is called
/// `name`; several become a new group `name/Part`, with each part's own name in it.
pub fn add_parts(scene: &mut Scene, name: &str, mut parts: Vec<SceneObject>) -> Vec<usize> {
    crate::parametric::renumber(&mut parts, || scene.alloc_id());
    let group = unique_group(scene, name);
    let single = parts.len() == 1;
    let mut used = std::collections::HashSet::new();
    let mut indices = Vec::new();
    for mut object in parts {
        object.name = if single {
            group.clone()
        } else {
            // Keep the part's own name, without the group it had in its original scene.
            let part = object.name.rsplit('/').next().unwrap_or("").trim();
            let part = if part.is_empty() { "Part" } else { part };
            let mut name = format!("{group}/{part}");
            let mut n = 2;
            while !used.insert(name.to_lowercase()) {
                name = format!("{group}/{part} {n}");
                n += 1;
            }
            name
        };
        scene.objects.push(object);
        indices.push(scene.objects.len() - 1);
    }
    scene.selected_object = indices.first().copied();
    indices
}

/// Adds a copy of the asset to the scene with its base centre at `position`, turned
/// `yaw_deg` around the vertical axis and scaled uniformly. Returns the new part indices.
pub fn insert_asset(scene: &mut Scene, asset: &Asset, position: Vec3, yaw_deg: f32, scale: f32) -> Vec<usize> {
    let turn = Quat::from_rotation_y(yaw_deg.to_radians());
    let mut objects = asset.objects.clone();
    for object in &mut objects {
        turn_part(object, turn);
        object.transform.translation = position + object.transform.translation * scale;
        object.transform.scale *= scale;
    }
    let parts = add_parts(scene, &asset.name, objects);
    if !asset.id.is_empty() {
        link_parts(scene, &asset.id, &parts);
        // The turn and scale are this copy's, not the asset's.
        for (&i, object) in parts.iter().zip(&asset.objects) {
            if let Some(link) = &mut scene.objects[i].library {
                link.rotation_deg = object.transform.rotation_deg;
                link.source_scale = Some(object.transform.scale);
            }
        }
    }
    parts
}

/// Turns a part around the origin.
fn turn_part(object: &mut SceneObject, turn: Quat) {
    let (x, y, z) = (turn * object.transform.rotation_quat()).to_euler(EulerRot::XYZ);
    object.transform.rotation_deg = Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees());
    object.transform.translation = turn * object.transform.translation;
}

/// Ties parts to the asset they were just saved as, or copied from, as one copy of it.
pub fn link_parts(scene: &mut Scene, asset: &str, parts: &[usize]) {
    let copy = scene.alloc_id();
    let tie = |scene: &mut Scene, whole_group: bool| {
        for &i in parts {
            let part = &mut scene.objects[i];
            let rotation_deg = part.transform.rotation_deg;
            let source_scale = Some(part.transform.scale);
            part.library = Some(AssetLink { asset: asset.to_string(), copy, whole_group, rotation_deg, source_scale });
        }
    };
    tie(scene, parts.len() > 1);
    // Saved out of a larger group, the rest of that group is not part of the asset.
    if let Some(link) = parts.first().and_then(|&i| scene.objects[i].library.clone())
        && copy_parts(scene, &link).iter().any(|i| !parts.contains(i))
    {
        tie(scene, false);
    }
}

/// Ties copies of parts, given as (part, its copy). When every part of an asset's copy was copied that
/// makes one more copy of the asset; fewer are parts like any other.
pub fn relink_copies(scene: &mut Scene, copies: &[(usize, usize)]) {
    let mut made: Vec<(AssetLink, Option<u64>)> = Vec::new();
    for &(from, to) in copies {
        let Some(link) = scene.objects[from].library.clone() else { continue };
        let known = made.iter().find(|(l, _)| l.same_copy(&link)).map(|(_, copy)| *copy);
        let copy = known.unwrap_or_else(|| {
            let all_copied = scene.objects.iter().enumerate().all(|(i, o)| {
                !o.library.as_ref().is_some_and(|l| l.same_copy(&link))
                    || copies.iter().any(|&(from, to)| i == from || i == to)
            });
            let copy = all_copied.then(|| scene.alloc_id());
            made.push((link.clone(), copy));
            copy
        });
        scene.objects[to].library = copy.map(|copy| AssetLink { copy, ..link });
    }
}

/// The copies of library assets in the scene, each with the path of its group (`chair/`), if it has one.
fn copies(scene: &Scene) -> Vec<(&AssetLink, Option<String>)> {
    let mut found: Vec<(&AssetLink, Vec<&str>)> = Vec::new();
    let mut known: std::collections::HashMap<(&str, u64), usize> = Default::default();
    for object in &scene.objects {
        let Some(link) = &object.library else { continue };
        let mut path: Vec<&str> = object.name.split('/').collect();
        path.pop();
        match known.entry((link.asset.as_str(), link.copy)) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(found.len());
                found.push((link, path));
            }
            std::collections::hash_map::Entry::Occupied(entry) => {
                let shared = &mut found[*entry.get()].1;
                let same = shared.iter().zip(&path).take_while(|(a, b)| same_name(a, b)).count();
                shared.truncate(same);
            }
        }
    }
    found
        .into_iter()
        .map(|(link, path)| {
            let group = (link.whole_group && !path.is_empty()).then(|| format!("{}/", path.join("/").to_lowercase()));
            (link, group)
        })
        .collect()
}

/// The parts of one copy: those tied to it, also hidden, and the visible ones added to its group.
fn copy_parts(scene: &Scene, link: &AssetLink) -> Vec<usize> {
    let group = copies(scene).into_iter().find(|(l, _)| l.same_copy(link)).and_then(|(_, group)| group);
    (0..scene.objects.len())
        .filter(|&i| {
            let o = &scene.objects[i];
            o.library.as_ref().is_some_and(|l| l.same_copy(link))
                || (o.visible && group.as_ref().is_some_and(|g| o.name.to_lowercase().starts_with(g.as_str())))
        })
        .filter(|&i| !scene.objects[i].mesh.faces.is_empty())
        .collect()
}

/// What can be saved over the library asset it came from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Update<'a> {
    /// The whole model is the asset with this id.
    Model(&'a str),
    /// One copy of an asset, among other parts.
    Copy(&'a AssetLink),
    /// A group, or a part of its own, that has the name of an asset, but nothing ties the two: it was
    /// made before there were ties, or the asset it was tied to was deleted. The user has to say that it
    /// is that asset (`adopt`).
    NamedGroup(&'a str),
}

impl Update<'_> {
    /// The id of the asset, when the parts are tied to one.
    pub fn asset(&self) -> Option<&str> {
        match self {
            Update::Model(asset) => Some(asset),
            Update::Copy(link) => Some(&link.asset),
            Update::NamedGroup(_) => None,
        }
    }

    /// `missing` as in `updates`.
    pub fn parts(&self, scene: &Scene, missing: &[String]) -> Vec<usize> {
        match self {
            // A part of the asset that is only hidden stays in it.
            Update::Model(asset) => (0..scene.objects.len())
                .filter(|&i| {
                    let o = &scene.objects[i];
                    let own = o.library.as_ref().is_some_and(|l| l.asset == *asset);
                    (o.visible || own) && !o.mesh.faces.is_empty()
                })
                .collect(),
            Update::Copy(link) => copy_parts(scene, link),
            Update::NamedGroup(group) => visible_parts(scene)
                .into_iter()
                .filter(|&i| tie(&scene.objects[i], missing).is_none() && top_group(&scene.objects[i].name) == *group)
                .collect(),
        }
    }
}

/// The ids of all assets that something in the scene is tied to.
pub fn tied_assets(scene: &Scene) -> std::collections::BTreeSet<&str> {
    let parts = scene.objects.iter().filter_map(|o| Some(o.library.as_ref()?.asset.as_str()));
    parts.chain(scene.library_asset.as_deref()).collect()
}

/// The asset a part is tied to, unless the library does not have it any more.
fn tie<'a>(part: &'a SceneObject, missing: &[String]) -> Option<&'a AssetLink> {
    part.library.as_ref().filter(|link| !missing.contains(&link.asset))
}

fn top_group(name: &str) -> &str {
    name.split('/').next().unwrap_or(name)
}

/// The names of all assets, in lower case.
pub fn asset_name_set(sections: &[Section]) -> HashSet<String> {
    sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets).map(|a| a.name.to_lowercase()).collect()
}

/// The name of the asset that something in a scene is called after: `Oak chair 2` is an `Oak chair`,
/// unless there is an asset of that very name.
fn named_after(name: &str, assets: &HashSet<String>) -> Option<String> {
    let name = file_name_for(name);
    [&name, split_number(&name).0].into_iter().map(str::to_lowercase).find(|name| assets.contains(name))
}

/// The assets a `NamedGroup` can be. Those with about as many parts come first, and of
/// these the one saved last.
pub fn candidates(sections: &[Section], scene: &Scene, update: Update, missing: &[String]) -> Vec<AssetInfo> {
    let Update::NamedGroup(name) = update else { return Vec::new() };
    let Some(name) = named_after(name, &asset_name_set(sections)) else { return Vec::new() };
    let parts = update.parts(scene, missing).len();
    let assets = sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets);
    let mut found: Vec<AssetInfo> = assets.filter(|a| a.name.to_lowercase() == name).cloned().collect();
    likeliest_first(&mut found, parts);
    found
}

/// The copies of library assets that have something selected. What belongs to the asset that the project
/// itself is counts as none, because saving the project updates that.
/// `assets` are the names in the library, to know copies that nothing ties to it. `missing` are the ids
/// that it does not have: what is tied to a deleted asset counts as not tied. The ties stay in the
/// scene, because the library can be on a disk that is only away for now.
pub fn updates<'a>(scene: &'a Scene, assets: &HashSet<String>, missing: &[String]) -> Vec<Update<'a>> {
    let selected = selected_parts(scene);
    if selected.is_empty() {
        return Vec::new();
    }
    let model = scene.library_asset.as_deref().filter(|id| !missing.iter().any(|m| m == id));
    let known = |l: &AssetLink| Some(l.asset.as_str()) != model && !missing.contains(&l.asset);
    let copies: Vec<_> = copies(scene).into_iter().filter(|(l, _)| known(l)).collect();
    // The top bar asks every frame, so large selections must not search every copy for every part.
    let by_link: std::collections::HashMap<(&str, u64), usize> =
        copies.iter().enumerate().map(|(n, (l, _))| ((l.asset.as_str(), l.copy), n)).collect();
    let by_group: std::collections::HashMap<&str, usize> =
        copies.iter().enumerate().filter_map(|(n, (_, group))| Some((group.as_deref()?, n))).collect();
    // The groups of a model are its parts, whatever they are called: a cat's head and a "Head".
    let mut named: Vec<&str> = Vec::new();
    if model.is_none() && named_after(&scene.project_name, assets).is_none() {
        let mut seen = HashSet::new();
        for part in scene.objects.iter().filter(|o| tie(o, missing).is_none() && o.visible && !o.mesh.faces.is_empty()) {
            let group = top_group(&part.name);
            if seen.insert(group) && named_after(group, assets).is_some() {
                named.push(group);
            }
        }
    }
    let by_name: std::collections::HashMap<&str, usize> =
        named.iter().enumerate().map(|(n, group)| (*group, copies.len() + n)).collect();
    let mut chosen = std::collections::BTreeSet::new();
    for i in selected {
        let part = &scene.objects[i];
        let copy = match tie(part, missing) {
            Some(link) => by_link.get(&(link.asset.as_str(), link.copy)),
            None => {
                let name = part.name.to_lowercase();
                // The innermost group first.
                let group = name.rmatch_indices('/').find_map(|(end, _)| by_group.get(&name[..=end]));
                group.or_else(|| by_name.get(top_group(&part.name)))
            }
        };
        chosen.extend(copy);
    }
    let update = |n: usize| match copies.get(n) {
        Some((link, _)) => Update::Copy(link),
        None => Update::NamedGroup(named[n - copies.len()]),
    };
    chosen.into_iter().map(update).collect()
}

/// Ties parts that only have an asset's name to that asset, after the user said that it is the one.
pub fn adopt(root: &Path, scene: &mut Scene, parts: &[usize], info: &AssetInfo) -> Result<(), String> {
    let (info, asset) = open_asset(root, &info.reference())?;
    if info.id.is_empty() {
        return Err(format!("Could not write to the library at {}", root.display()));
    }
    link_parts(scene, &info.id, parts);
    // Parts still called as in the asset tell how the copy was turned since.
    let own_name = |name: &str| name.rsplit('/').next().unwrap_or(name).to_lowercase();
    for &i in parts {
        let part = &mut scene.objects[i];
        let single = parts.len() == 1 && asset.objects.len() == 1;
        let name = own_name(&part.name);
        if let Some(original) = asset.objects.iter().find(|o| single || own_name(&o.name) == name)
            && let Some(link) = &mut part.library
        {
            link.rotation_deg = original.transform.rotation_deg;
            link.source_scale = Some(original.transform.scale);
        }
    }
    Ok(())
}

/// Makes the project the asset `id`. Copies of other assets in it stay copies of those, so a chair in a
/// room can still be updated on its own.
pub fn tie_project(scene: &mut Scene, id: &str) {
    let before = scene.library_asset.replace(id.to_string());
    scene.library_place = None;
    let own = |part: &SceneObject| match &part.library {
        Some(link) => Some(&link.asset) == before.as_ref() || link.asset == id,
        None => part.visible,
    };
    let parts: Vec<usize> = (0..scene.objects.len()).filter(|&i| own(&scene.objects[i])).collect();
    if parts.iter().any(|&i| scene.objects[i].library.as_ref().is_none_or(|l| l.asset != id)) {
        link_parts(scene, id, &parts);
    }
}

/// Moves an asset that a project was added as to the trash, when the batch that did it is undone.
pub fn take_back_asset(reference: &str) {
    let root = root();
    if let Ok(info) = find_asset(&root, reference) {
        let _ = delete_asset(&root, &info);
    }
}

/// What saving a project did in the library.
#[derive(Clone, Debug)]
pub enum Kept {
    /// There is nothing visible in it, or the library was to be left alone.
    Nothing,
    Added(AssetInfo),
    Updated(AssetInfo),
    /// The library has it already, just as it is.
    Same(AssetInfo),
    /// There are assets of that name, and nothing says whether the project is one of them.
    Which(Vec<AssetInfo>),
}

impl Kept {
    /// The asset that has no picture yet, or one of how it was before.
    pub fn without_picture(&self) -> Option<&AssetInfo> {
        match self {
            Kept::Added(info) | Kept::Updated(info) | Kept::Same(info) => Some(info).filter(|i| i.thumbnail.is_none()),
            Kept::Nothing | Kept::Which(_) => None,
        }
    }
}

/// What to do in the library with a project that is being saved.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Keep<'a> {
    /// Replace the asset it is, or add it.
    Save,
    /// Add it when it is not there; replace nothing. For a project that is saved by leaving it.
    Leave,
    /// Add it as one more asset.
    New,
    /// It is the asset with this reference.
    As(&'a str),
}

/// Puts a project in the library: all saved projects are there. A new one goes to the place chosen for it
/// (`Scene::library_place`), otherwise it is in no collection.
pub fn keep_project(root: &Path, scene: &mut Scene, keep: Keep) -> Result<Kept, String> {
    if visible_parts(scene).is_empty() {
        return Ok(Kept::Nothing);
    }
    let sections = list(root);
    let assets = || sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets);
    let tied = scene.library_asset.as_deref().and_then(|id| find_by_id(&sections, id)).cloned();
    let replace = |scene: &mut Scene, was: &AssetInfo| {
        tie_project(scene, &was.id);
        let before = saved_at(Path::new(&was.path));
        let info = update_asset(root, scene, Update::Model(&was.id))?;
        Ok(if saved_at(Path::new(&info.path)) == before { Kept::Same(info) } else { Kept::Updated(info) })
    };
    match (keep, tied) {
        (Keep::As(reference), _) => {
            let (info, _) = open_asset(root, reference)?;
            if info.id.is_empty() {
                return Err(format!("Could not write to the library at {}", root.display()));
            }
            return replace(scene, &info);
        }
        (Keep::Save, Some(info)) => return replace(scene, &info),
        (Keep::Leave, Some(info)) => return Ok(Kept::Same(info)),
        // Nobody has given it a name, so nobody will look for it.
        (Keep::Leave, None) if is_untitled(&scene.project_name) => return Ok(Kept::Nothing),
        (Keep::New, _) | (_, None) => {}
    }

    let title = file_name_for(&scene.project_name);
    let taken = |name: &str| assets().any(|a| same_name(&a.name, name));
    if keep != Keep::New && taken(&title) {
        let mut same: Vec<AssetInfo> = assets().filter(|a| same_name(&a.name, &title)).cloned().collect();
        likeliest_first(&mut same, visible_parts(scene).len());
        return Ok(Kept::Which(same));
    }
    let name = (1..).map(|n| if n == 1 { title.clone() } else { format!("{title} {n}") }).find(|n| !taken(n)).unwrap();
    // The place comes first, so a name it cannot have saves nothing.
    let place = match &scene.library_place {
        Some(place) => Some(create_collection(root, place)?),
        None => None,
    };
    let (section, subsection, _) = place_for(&sections, &name, place.as_deref().unwrap_or_default());
    let options =
        SaveOptions { section: &section, subsection: &subsection, name: &name, description: "", tags: Vec::new(), overwrite: false };
    let mut info = save_asset(root, scene, &visible_parts(scene), options)?;
    if let Some(place) = place {
        set_in_collection(&info, &place, true)?;
        info.collections = vec![place];
    }
    tie_project(scene, &info.id);
    Ok(Kept::Added(info))
}

pub fn is_untitled(title: &str) -> bool {
    let title = title.trim().to_lowercase();
    title.is_empty() || title == "untitled project"
}

/// Makes the scene a project of its own, which is not the asset that it was.
pub fn untie_project(scene: &mut Scene) {
    let Some(asset) = scene.library_asset.take() else { return };
    for part in &mut scene.objects {
        part.library.take_if(|link| link.asset == asset);
    }
}

/// The title of a project as the name of an asset, which cannot have every sign.
fn file_name_for(title: &str) -> String {
    let signs = |c: char| if c.is_control() || "/\\:*?\"<>|".contains(c) { '-' } else { c };
    // Room for a number within the 80 characters a name can have.
    let name: String = title.trim().chars().take(70).map(signs).collect();
    let name = name.trim_matches(['.', ' ']);
    if name.is_empty() { "Untitled project".into() } else { name.to_string() }
}

/// Those with about as many parts come first, and of these the one saved last.
fn likeliest_first(assets: &mut [AssetInfo], parts: usize) {
    assets.sort_by_key(|a| (a.parts.abs_diff(parts), std::cmp::Reverse(a.modified)));
}

/// How far a copy was turned around the vertical axis since it left the library, when more than half
/// of its parts agree. Parts that were turned on their own do not count as turning the copy.
fn turn_of(scene: &Scene, link: &AssetLink) -> Quat {
    let linked = || scene.objects.iter().filter_map(|o| Some((o, o.library.as_ref().filter(|l| l.same_copy(link))?)));
    let turns: Vec<Quat> = linked()
        .map(|(o, l)| {
            let before = Transform { rotation_deg: l.rotation_deg, ..Default::default() };
            o.transform.rotation_quat() * before.rotation_quat().inverse()
        })
        .filter(|turn| turn.x.abs() < 1e-3 && turn.z.abs() < 1e-3)
        .collect();
    let agree = |a: &Quat| turns.iter().filter(|b| a.dot(**b).abs() > 1.0 - 1e-6).count();
    turns.iter().find(|turn| agree(turn) * 2 > linked().count()).copied().unwrap_or(Quat::IDENTITY)
}

/// Saves parts over the asset they came from. It keeps its name, place, collections, description and
/// tags. Where a copy stands in the scene and which way it faces are not part of the asset.
pub fn update_asset(root: &Path, scene: &Scene, update: Update) -> Result<AssetInfo, String> {
    let sections = list(root);
    let info = update.asset().and_then(|id| find_by_id(&sections, id)).ok_or("This asset is no longer in the library")?;
    let mut objects: Vec<SceneObject> = update.parts(scene, &[]).into_iter().map(|i| scene.objects[i].clone()).collect();
    if let Update::Copy(link) = update {
        let back = turn_of(scene, link).inverse();
        if back.dot(Quat::IDENTITY).abs() < 1.0 - 1e-7 {
            objects.iter_mut().for_each(|object| turn_part(object, back));
        }
    }
    write_asset(
        root,
        objects,
        SaveOptions {
            section: &info.section,
            subsection: &info.subsection,
            name: &info.name,
            description: &info.description,
            tags: info.tags.clone(),
            overwrite: true,
        },
    )
}

/// What reloading linked copies from the library did.
#[derive(Clone, Debug, Default)]
pub struct SyncReport {
    pub copies_checked: usize,
    pub copies_updated: usize,
    pub copies_unchanged: usize,
    pub assets_missing: Vec<String>,
    pub updated_objects: Vec<(u64, String)>,
}

/// Median uniform scale ratio of a copy relative to the scales stored when it was linked.
fn scale_of(scene: &Scene, link: &AssetLink) -> f32 {
    let mut factors: Vec<f32> = scene
        .objects
        .iter()
        .filter_map(|o| {
            let l = o.library.as_ref().filter(|l| l.same_copy(link))?;
            let orig = l.source_scale?;
            let ratio = if orig.x.abs() > 1e-6 && orig.y.abs() > 1e-6 && orig.z.abs() > 1e-6 {
                (o.transform.scale.x.abs() / orig.x.abs()
                    + o.transform.scale.y.abs() / orig.y.abs()
                    + o.transform.scale.z.abs() / orig.z.abs())
                    / 3.0
            } else if orig.length() > 1e-6 {
                o.transform.scale.length() / orig.length()
            } else {
                return None;
            };
            (ratio.is_finite() && ratio > 1e-4).then_some(ratio)
        })
        .collect();
    if factors.is_empty() {
        return 1.0;
    }
    factors.sort_by(f32::total_cmp);
    factors[factors.len() / 2]
}

/// Returns `(prefix, was_single_ungrouped)` for naming reloaded parts of a copy.
fn copy_group_prefix(scene: &Scene, parts: &[usize], asset_name: &str) -> (String, bool) {
    let mut shared: Option<Vec<&str>> = None;
    for &i in parts {
        let mut path: Vec<&str> = scene.objects[i].name.split('/').collect();
        path.pop();
        match &mut shared {
            None => shared = Some(path),
            Some(prefix) => {
                let keep = prefix.iter().zip(&path).take_while(|(a, b)| same_name(a, b)).count();
                prefix.truncate(keep);
            }
        }
    }
    if let Some(prefix) = shared.filter(|p| !p.is_empty()) {
        return (prefix.join("/"), false);
    }
    if parts.len() == 1 && !scene.objects[parts[0]].name.contains('/') {
        return (scene.objects[parts[0]].name.clone(), true);
    }
    (unique_group(scene, asset_name), false)
}

fn parts_match_synced(old_parts: &[&SceneObject], new_parts: &[SceneObject]) -> bool {
    if old_parts.len() != new_parts.len() {
        return false;
    }
    let close_vec = |a: Vec3, b: Vec3| (a - b).length() <= 1e-4;
    let close_rgb = |a: [f32; 3], b: [f32; 3]| (0..3).all(|k| (a[k] - b[k]).abs() <= 1e-4);
    old_parts.iter().zip(new_parts).all(|(a, b)| {
        a.name == b.name
            && close_vec(a.transform.translation, b.transform.translation)
            && close_vec(a.transform.scale, b.transform.scale)
            && a.transform.rotation_quat().dot(b.transform.rotation_quat()).abs() >= 1.0 - 1e-5
            && close_rgb(a.color, b.color)
            && (a.roughness - b.roughness).abs() <= 1e-4
            && (a.metallic - b.metallic).abs() <= 1e-4
            && a.flat_shading == b.flat_shading
            && (a.sharp_angle - b.sharp_angle).abs() <= 1e-4
            && a.pattern == b.pattern
            && close_rgb(a.secondary_color, b.secondary_color)
            && (a.texture_scale - b.texture_scale).abs() <= 1e-4
            && close_rgb(a.emission_color, b.emission_color)
            && (a.emission_strength - b.emission_strength).abs() <= 1e-4
            && a.textures.len() == b.textures.len()
            && a.textures.iter().zip(&b.textures).all(|(la, lb)| {
                la.name == lb.name
                    && la.image == lb.image
                    && close_vec(la.origin, lb.origin)
                    && close_vec(la.u_axis, lb.u_axis)
                    && close_vec(la.v_axis, lb.v_axis)
                    && (la.depth - lb.depth).abs() <= 1e-4
                    && (la.opacity - lb.opacity).abs() <= 1e-4
            })
            && a.mesh.faces == b.mesh.faces
            && a.mesh.positions == b.mesh.positions
            && a.mesh.colors == b.mesh.colors
    })
}

/// Reloads linked copies in `scene` from their latest version in the library, keeping each copy's
/// base position, yaw rotation, uniform scale, group name and matching part IDs.
pub fn sync_copies(
    root: &Path,
    scene: &mut Scene,
    filter_asset: Option<&str>,
    only_selected: bool,
) -> Result<SyncReport, String> {
    let sections = list(root);
    let target_asset_id: Option<String> = match filter_asset {
        Some(raw) => {
            let info = find_by_id(&sections, raw)
                .cloned()
                .ok_or(())
                .or_else(|()| find_asset(root, raw))?;
            if info.id.is_empty() {
                return Err(format!("Asset '{}' has no library id to match linked copies", info.reference()));
            }
            Some(info.id)
        }
        None => None,
    };

    let selected: HashSet<usize> = if only_selected {
        selected_parts(scene).into_iter().collect()
    } else {
        HashSet::new()
    };
    let model = scene.library_asset.as_deref();
    let chosen: Vec<AssetLink> = copies(scene)
        .into_iter()
        .filter(|(link, _)| Some(link.asset.as_str()) != model)
        .filter(|(link, _)| target_asset_id.as_deref().is_none_or(|id| link.asset == id))
        .filter(|(link, _)| {
            !only_selected || copy_parts(scene, link).iter().any(|i| selected.contains(i))
        })
        .map(|(link, _)| link.clone())
        .collect();

    if chosen.is_empty() {
        return Err(match (filter_asset, only_selected) {
            (Some(raw), _) => format!("The scene has no linked copies of '{raw}'"),
            (None, true) => "Select a linked copy of a library asset, or pass all: true".into(),
            (None, false) => "The scene has no linked copies of library assets".into(),
        });
    }

    let mut report = SyncReport::default();
    let mut prev_selected_id = scene
        .selected_object
        .and_then(|i| scene.objects.get(i))
        .map(|o| o.id);

    for link in chosen {
        report.copies_checked += 1;
        let Some(info) = find_by_id(&sections, &link.asset) else {
            report.assets_missing.push(link.asset.clone());
            continue;
        };
        let asset = load_asset(info)?;
        let old_indices = copy_parts(scene, &link);
        if old_indices.is_empty() {
            continue;
        }
        let old_owned: Vec<SceneObject> = old_indices.iter().map(|&i| scene.objects[i].clone()).collect();
        let Some((min, max)) = bounds_of(&old_owned) else {
            continue;
        };
        let position = Vec3::new((min.x + max.x) * 0.5, min.y, (min.z + max.z) * 0.5);
        let turn = turn_of(scene, &link);
        let scale = scale_of(scene, &link);
        let (prefix, single_ungrouped) = copy_group_prefix(scene, &old_indices, &asset.name);

        let old_id_set: HashSet<u64> = old_owned.iter().map(|o| o.id).collect();
        let mut used_names: HashSet<String> = scene
            .objects
            .iter()
            .filter(|o| !old_id_set.contains(&o.id))
            .map(|o| o.name.to_lowercase())
            .collect();

        // Map unique leaf names of the existing copy to their object IDs so matching parts stay linked.
        let mut leaf_counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        let mut leaf_ids: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
        let leaf_of = |name: &str| name.rsplit('/').next().unwrap_or(name).to_lowercase();
        for obj in &old_owned {
            let leaf = leaf_of(&obj.name);
            *leaf_counts.entry(leaf.clone()).or_insert(0) += 1;
            leaf_ids.insert(leaf, obj.id);
        }
        let single_replace = old_owned.len() == 1 && asset.objects.len() == 1;
        let mut reused_ids: HashSet<u64> = HashSet::new();

        let asset_prefix = format!("{}/", asset.name.to_lowercase());
        let mut new_objects = Vec::with_capacity(asset.objects.len());
        for orig in &asset.objects {
            let mut obj = orig.clone();
            turn_part(&mut obj, turn);
            obj.transform.translation = position + obj.transform.translation * scale;
            obj.transform.scale *= scale;
            obj.mesh.selected_faces.clear();
            obj.mesh.selected_vertices.clear();
            obj.mesh.selected_edges.clear();
            obj.mesh.bump_version();

            let base_name = if asset.objects.len() == 1 && single_ungrouped {
                prefix.clone()
            } else {
                let part_name = if orig.name.to_lowercase().starts_with(&asset_prefix) {
                    &orig.name[asset_prefix.len()..]
                } else {
                    orig.name.as_str()
                };
                format!("{prefix}/{part_name}")
            };
            let mut unique_name = base_name.clone();
            let mut suffix = 2;
            while !used_names.insert(unique_name.to_lowercase()) {
                unique_name = format!("{base_name} {suffix}");
                suffix += 1;
            }
            obj.name = unique_name;

            let matched_id = if single_replace {
                Some(old_owned[0].id)
            } else {
                let leaf = leaf_of(&orig.name);
                (leaf_counts.get(&leaf) == Some(&1))
                    .then(|| leaf_ids.get(&leaf).copied())
                    .flatten()
            };
            obj.id = match matched_id {
                Some(id) if reused_ids.insert(id) => id,
                _ => scene.alloc_id(),
            };
            obj.library = Some(AssetLink {
                asset: info.id.clone(),
                copy: link.copy,
                whole_group: asset.objects.len() > 1,
                rotation_deg: orig.transform.rotation_deg,
                source_scale: Some(orig.transform.scale),
            });
            new_objects.push(obj);
        }

        let old_refs: Vec<&SceneObject> = old_owned.iter().collect();
        if parts_match_synced(&old_refs, &new_objects) {
            report.copies_unchanged += 1;
            continue;
        }

        let insert_at = *old_indices.iter().min().unwrap();
        let selected_was_replaced = prev_selected_id.is_some_and(|id| old_id_set.contains(&id));
        scene.objects.retain(|o| !old_id_set.contains(&o.id));
        let insert_at = insert_at.min(scene.objects.len());
        for obj in &new_objects {
            report.updated_objects.push((obj.id, obj.name.clone()));
        }
        scene.objects.splice(insert_at..insert_at, new_objects);
        report.copies_updated += 1;

        if selected_was_replaced {
            scene.selected_object = Some(insert_at);
            prev_selected_id = scene.objects.get(insert_at).map(|o| o.id);
        } else {
            scene.selected_object = prev_selected_id
                .and_then(|id| scene.objects.iter().position(|o| o.id == id));
        }
    }

    Ok(report)
}

/// Parts named by `all` (the whole model), `object_ids`, `names` or `group` (a `Group/Part`
/// prefix); with none of those, the current selection.
pub fn parts_from_args(scene: &Scene, args: &Value) -> Result<Vec<usize>, String> {
    let mut indices = Vec::new();
    let mut explicit = false;
    if args["all"].as_bool().unwrap_or(false) {
        explicit = true;
        indices = visible_parts(scene);
        if indices.is_empty() {
            return Err("The scene has no visible parts to save".into());
        }
    }
    if let Some(ids) = args["object_ids"].as_array() {
        explicit = true;
        for id in ids {
            let id = id.as_u64().ok_or("object_ids must be a list of part ids")?;
            indices.push(
                scene
                    .objects
                    .iter()
                    .position(|o| o.id == id)
                    .ok_or(format!("No part with id {id}"))?,
            );
        }
    }
    if let Some(names) = args["names"].as_array() {
        explicit = true;
        for name in names {
            let name = name.as_str().ok_or("names must be a list of part names")?;
            indices.push(
                scene
                    .objects
                    .iter()
                    .position(|o| o.name.eq_ignore_ascii_case(name))
                    .ok_or(format!("No part named '{name}'"))?,
            );
        }
    }
    if let Some(group) = args["group"].as_str() {
        explicit = true;
        let group = group.trim().trim_end_matches('/').to_lowercase();
        let prefix = format!("{group}/");
        let before = indices.len();
        indices.extend(scene.objects.iter().enumerate().filter_map(|(i, o)| {
            let name = o.name.to_lowercase();
            (name == group || name.starts_with(&prefix)).then_some(i)
        }));
        if indices.len() == before {
            return Err(format!("No parts in group '{group}'"));
        }
    }
    if !explicit {
        indices = selected_parts(scene);
    }
    indices.sort_unstable();
    indices.dedup();
    if indices.is_empty() {
        return Err("Select the parts to save, or pass all, object_ids, names or group".into());
    }
    Ok(indices)
}

/// The whole model: every visible part that has geometry.
pub fn visible_parts(scene: &Scene) -> Vec<usize> {
    (0..scene.objects.len())
        .filter(|&i| scene.objects[i].visible && !scene.objects[i].mesh.faces.is_empty())
        .collect()
}

/// The active part plus every part with selected faces.
pub fn selected_parts(scene: &Scene) -> Vec<usize> {
    (0..scene.objects.len())
        .filter(|&i| scene.selected_object == Some(i) || !scene.objects[i].mesh.selected_faces.is_empty())
        .collect()
}

fn info_json(info: &AssetInfo) -> Value {
    let mut value = serde_json::to_value(info).unwrap_or(Value::Null);
    value["asset"] = json!(info.reference());
    value
}

/// Library tools. `None` means the tool is not one of these.
pub fn dispatch(
    req: &IpcRequest,
    scene: &mut Scene,
    history: &mut UndoHistory,
    ui_state: &mut crate::ui::UiState,
) -> Option<IpcResponse> {
    let args = &req.args;
    let root = root();
    let text = |key: &str| args[key].as_str().map(str::trim).filter(|s| !s.is_empty());
    let optional_nonempty = |key: &str| -> Result<Option<&str>, String> {
        match args.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => {
                let trimmed = s.trim();
                if trimmed.is_empty() {
                    Err(format!("'{key}' must not be empty"))
                } else {
                    Ok(Some(trimmed))
                }
            }
            Some(_) => Err(format!("'{key}' must be a string")),
        }
    };
    let result: Result<IpcResponse, String> = (|| match req.tool.as_str() {
        "library_list" => {
            let search = text("search").map(str::to_lowercase);
            let mut sections = list(&root);
            let collections = collections(&root, &sections);
            if let Some(section) = optional_nonempty("section")?.map(str::to_lowercase) {
                sections.retain(|s| s.name.to_lowercase() == section);
            }
            if let Some(collection) = optional_nonempty("collection")? {
                for section in &mut sections {
                    for sub in &mut section.subsections {
                        sub.assets.retain(|a| a.in_collection(collection));
                    }
                    section.subsections.retain(|s| !s.assets.is_empty());
                }
                sections.retain(|s| !s.subsections.is_empty());
            }
            if let Some(search) = &search {
                for section in &mut sections {
                    for sub in &mut section.subsections {
                        sub.assets.retain(|a| {
                            a.name.to_lowercase().contains(search)
                                || a.description.to_lowercase().contains(search)
                                || a.tags.iter().any(|t| t.to_lowercase().contains(search))
                        });
                    }
                    section.subsections.retain(|s| !s.assets.is_empty());
                }
                sections.retain(|s| !s.subsections.is_empty());
            }
            let count: usize = sections.iter().flat_map(|s| &s.subsections).map(|s| s.assets.len()).sum();
            let tree: Vec<Value> = sections
                .iter()
                .map(|section| {
                    json!({
                        "name": section.name,
                        "subsections": section.subsections.iter().map(|sub| json!({
                            "name": sub.name,
                            "assets": sub.assets.iter().map(info_json).collect::<Vec<_>>(),
                        })).collect::<Vec<_>>(),
                    })
                })
                .collect();
            Ok(IpcResponse::success(
                format!("{count} asset(s) in {} section(s)", sections.len()),
                json!({ "library_path": root.to_string_lossy(), "collections": collections, "sections": tree }),
            ))
        }
        "library_show" => {
            ui_state.library.open = true;
            ui_state.library.scanned = None;
            Ok(IpcResponse::success("Opened the asset library view", json!({})))
        }
        "library_save_asset" => {
            let indices = parts_from_args(scene, args)?;
            let name = text("name").ok_or("Missing 'name' for the asset")?;
            // Checked first, so a wrong collection name saves nothing.
            let collection = optional_nonempty("collection")?.map(clean_collection_path).transpose()?;
            let (section, subsection, _) = place_for(&list(&root), name, collection.as_deref().unwrap_or_default());
            let section = text("section").unwrap_or(&section);
            let subsection = text("subsection").unwrap_or(match text("section") {
                Some(_) => DEFAULT_SUBSECTION,
                None => &subsection,
            });
            let overwrite = args["overwrite"].as_bool().unwrap_or(false);
            // A new version of an asset keeps what the call says nothing about.
            let old = find_asset(&root, &format!("{section}/{subsection}/{name}")).ok().filter(|_| overwrite);
            let tags = args["tags"].as_array().map(|tags| tags.iter().filter_map(|t| t.as_str().map(str::to_string)).collect());
            let mut info = save_asset(
                &root,
                scene,
                &indices,
                SaveOptions {
                    section,
                    subsection,
                    name,
                    description: match (args["description"].as_str(), &old) {
                        (Some(description), _) => description,
                        (None, Some(old)) => &old.description,
                        (None, None) => "",
                    },
                    tags: tags.or_else(|| old.as_ref().map(|o| o.tags.clone())).unwrap_or_default(),
                    overwrite,
                },
            )?;
            if let Some(collection) = collection {
                let collection = create_collection(&root, &collection)?;
                set_in_collection(&info, &collection, true)?;
                info.collections = read_meta(&info)?.collections;
            }
            if args["thumbnail"].as_bool().unwrap_or(true) {
                info.thumbnail = render_thumbnail(&info).ok();
            }
            // The window ties the parts to the asset; the tool itself leaves the scene alone.
            ui_state.library.saved.push(crate::ui::SavedAsset {
                asset: info.id.clone(),
                parts: indices.iter().map(|&i| scene.objects[i].id).collect(),
                whole_model: args["all"].as_bool().unwrap_or(false),
                project: scene.project_generation,
            });
            Ok(IpcResponse::success(
                format!("Saved {} part(s) to the library as '{}'", info.parts, info.reference()),
                info_json(&info),
            ))
        }
        "library_insert_asset" => {
            let (info, asset) = open_asset(&root, text("asset").ok_or("Missing 'asset'")?)?;
            let position = parse_vec3(&args["position"], Vec3::ZERO);
            let yaw = args["rotation_y_deg"].as_f64().unwrap_or(0.0) as f32;
            let scale = args["scale"].as_f64().unwrap_or(1.0) as f32;
            if !position.is_finite() || !yaw.is_finite() || !scale.is_finite() || scale <= 1e-4 {
                return Err("position, rotation_y_deg and scale must be finite, with scale above 0".into());
            }
            history.record("Insert library asset", scene);
            let indices = insert_asset(scene, &asset, position, yaw, scale);
            let objects: Vec<Value> = indices
                .iter()
                .map(|&i| json!({ "object_id": scene.objects[i].id, "name": scene.objects[i].name }))
                .collect();
            let bounds = bounds_of(&indices.iter().map(|&i| scene.objects[i].clone()).collect::<Vec<_>>())
                .unwrap_or((position, position));
            Ok(IpcResponse::success(
                format!("Inserted '{}' ({} part(s))", info.reference(), indices.len()),
                json!({
                    "asset": info.reference(),
                    "objects": objects,
                    "world_bounds_min": bounds.0.to_array(),
                    "world_bounds_max": bounds.1.to_array(),
                }),
            ))
        }
        "library_sync_copies" => {
            let all = args["all"].as_bool().unwrap_or(false);
            let asset = optional_nonempty("asset")?;
            if all && asset.is_some() {
                return Err("Specify either 'asset' or 'all: true', not both".into());
            }
            let only_selected = !all && asset.is_none();
            let before = scene.clone();
            let report = sync_copies(&root, scene, asset, only_selected)?;
            if report.copies_updated > 0 {
                history.record("Reload library copies", &before);
            }
            let noun = |n: usize| if n == 1 { "copy" } else { "copies" };
            let message = if report.copies_updated > 0 {
                format!(
                    "Reloaded {} {} from the library",
                    report.copies_updated,
                    noun(report.copies_updated)
                )
            } else {
                format!(
                    "All {} linked {} are already up to date",
                    report.copies_checked,
                    noun(report.copies_checked)
                )
            };
            let objects: Vec<Value> = report
                .updated_objects
                .iter()
                .map(|(id, name)| json!({ "object_id": id, "name": name }))
                .collect();
            Ok(IpcResponse::success(
                message,
                json!({
                    "copies_checked": report.copies_checked,
                    "copies_updated": report.copies_updated,
                    "copies_unchanged": report.copies_unchanged,
                    "assets_missing": report.assets_missing,
                    "objects": objects,
                }),
            ))
        }
        "library_export" => {
            let directory = PathBuf::from(crate::project::expand_home(
                text("directory").ok_or("Missing 'directory' to export into")?,
            ));
            let scale = args["scale"].as_f64().unwrap_or(1.0) as f32;
            if !(scale.is_finite() && scale > 0.0) {
                return Err("Scale must be a positive number".into());
            }
            let collection = optional_nonempty("collection")?.map(|p| find_collection(&root, p)).transpose()?;
            let options = ExportOptions {
                collection: collection.clone(),
                target: ExportTarget::from_name(text("target").unwrap_or("godot"))?,
                collision: crate::gltf::Collision::from_name(text("collision").unwrap_or("none"))?,
                merge: args["merge"].as_bool(),
                scale,
                max_triangles: args["max_triangles"].as_u64().filter(|&b| b > 0).map(|b| b as usize),
                bake_texture: crate::gltf::parse_bake_texture(args, None)?,
            };
            let single_asset = optional_nonempty("asset")?;
            let section_filter = optional_nonempty("section")?.map(str::to_lowercase);
            let subsection_filter = optional_nonempty("subsection")?.map(str::to_lowercase);
            let assets: Vec<AssetInfo> = match (&args["assets"], single_asset) {
                (Value::Array(references), None) => {
                    if references.is_empty() {
                        return Err("'assets' must not be empty".into());
                    }
                    references
                        .iter()
                        .map(|reference| {
                            let reference = reference.as_str().ok_or("Asset references must be strings")?;
                            find_asset(&root, reference)
                        })
                        .collect::<Result<_, _>>()?
                }
                (Value::Null, Some(reference)) => vec![find_asset(&root, reference)?],
                (Value::Null, None) => list(&root)
                    .into_iter()
                    .filter(|s| section_filter.as_deref().is_none_or(|only| s.name.to_lowercase() == only))
                    .flat_map(|s| s.subsections)
                    .filter(|s| subsection_filter.as_deref().is_none_or(|only| s.name.to_lowercase() == only))
                    .flat_map(|s| s.assets)
                    .filter(|a| collection.as_deref().is_none_or(|only| a.in_collection(only)))
                    .collect(),
                _ => return Err("Specify either asset or an array of assets".into()),
            };
            if assets.is_empty() {
                return Err("No library assets match that export".into());
            }
            check_export_paths(&assets, &directory, options.target, options.collection.as_deref())?;
            let mut exported = Vec::new();
            let mut failed = Vec::new();
            let mut errors = Vec::new();
            for info in &assets {
                match export_asset(info, &directory, &options) {
                    Ok((path, report)) => {
                        let mut entry = report.to_json();
                        entry["asset"] = json!(info.reference());
                        entry["path"] = json!(path.to_string_lossy());
                        if let Some((_, res)) = crate::gltf::godot_resource_path(&path) {
                            entry["godot_path"] = json!(res);
                        }
                        exported.push(entry);
                    }
                    Err(error) => {
                        let reference = info.reference();
                        errors.push(format!("{reference}: {error}"));
                        failed.push(json!({ "asset": reference, "error": error }));
                    }
                }
            }
            if exported.is_empty() {
                return Err(format!("Nothing was exported. {}", errors.join(" · ")));
            }
            let godot_project = crate::gltf::godot_resource_path(&directory.join("x")).map(|(project, _)| project);
            let mut message = format!(
                "Exported {} asset(s) for {} to {}",
                exported.len(),
                if options.target == ExportTarget::Godot { "Godot" } else { "Blender" },
                directory.display()
            );
            if !failed.is_empty() {
                message.push_str(&format!(" · {}", errors.join(" · ")));
            }
            if options.target == ExportTarget::Godot && godot_project.is_none() {
                message.push_str(" · this folder is not inside a Godot project (no project.godot above it)");
            }
            if let Some(warning) = exported.iter().find_map(|entry| entry["warnings"][0].as_str()) {
                message.push_str(&format!(" · {warning}"));
            }
            Ok(IpcResponse::success(
                message,
                json!({
                    "exported": exported,
                    "failed": failed,
                    "godot_project": godot_project.map(|p| p.to_string_lossy().into_owned()),
                }),
            ))
        }
        "library_create_section" => {
            let section = text("section").ok_or("Missing 'section'")?;
            let dir = create_section(&root, section, text("subsection"))?;
            Ok(IpcResponse::success(
                format!("Library section ready: {}", dir.strip_prefix(&root).unwrap_or(&dir).display()),
                json!({ "path": dir.to_string_lossy() }),
            ))
        }
        "library_delete_section" => {
            let section = text("section").ok_or("Missing 'section'")?;
            delete_section(&root, section, text("subsection"))?;
            Ok(IpcResponse::success("Deleted the empty library section", json!({})))
        }
        "library_delete_asset" => {
            let info = find_asset(&root, text("asset").ok_or("Missing 'asset'")?)?;
            delete_asset(&root, &info)?;
            Ok(IpcResponse::success(
                format!("Moved '{}' to the library trash", info.reference()),
                json!({ "trash": root.join(TRASH_DIR).to_string_lossy() }),
            ))
        }
        "library_move_asset" => {
            let info = find_asset(&root, text("asset").ok_or("Missing 'asset'")?)?;
            let moved = move_asset(
                &root,
                &info,
                text("section").unwrap_or(&info.section),
                text("subsection").unwrap_or(&info.subsection),
                text("name").unwrap_or(&info.name),
            )?;
            Ok(IpcResponse::success(
                format!("'{}' is now '{}'", info.reference(), moved.reference()),
                info_json(&moved),
            ))
        }
        "library_edit_collection" => {
            let typed = text("collection").ok_or("Missing 'collection'")?;
            let new_name = optional_nonempty("new_name")?;
            let assets = |key: &str| -> Result<Vec<AssetInfo>, String> {
                args[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| find_asset(&root, r.as_str().ok_or("Asset references must be strings")?))
                    .collect()
            };
            // Everything is looked up first, so a wrong name changes nothing.
            let (add, remove) = (assets("add")?, assets("remove")?);
            if let Some(both) = add.iter().find(|a| remove.iter().any(|r| r.path == a.path)) {
                return Err(format!("'{}' is in both 'add' and 'remove'", both.reference()));
            }
            let mut collection = match find_collection(&root, typed) {
                Ok(collection) => collection,
                Err(_) if remove.is_empty() && new_name.is_none() => create_collection(&root, typed)?,
                Err(e) => return Err(e),
            };
            if let Some(new_name) = new_name {
                collection = rename_collection(&root, &collection, new_name)?;
            }
            for (list, member) in [(&add, true), (&remove, false)] {
                for info in list {
                    set_in_collection(info, &collection, member)?;
                }
            }
            let assets: Vec<String> = collection_assets(&root, &collection).iter().map(AssetInfo::reference).collect();
            Ok(IpcResponse::success(
                format!("Collection '{collection}' has {} asset(s)", assets.len()),
                json!({ "collection": collection, "assets": assets }),
            ))
        }
        "library_delete_collection" => {
            let collection = find_collection(&root, text("collection").ok_or("Missing 'collection'")?)?;
            let count = delete_collection(&root, &collection)?;
            Ok(IpcResponse::success(
                match collection.rsplit_once('/') {
                    Some((parent, _)) => format!("Deleted the folder '{collection}'; its {count} asset(s) are now in '{parent}'"),
                    None => format!("Deleted the collection '{collection}'; its {count} asset(s) stay in the library"),
                },
                json!({}),
            ))
        }
        _ => Err(String::new()),
    })();
    match result {
        Ok(response) => Some(response),
        Err(e) if e.is_empty() => None,
        Err(e) => Some(IpcResponse::error(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rust_modeler_library_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn chair_scene() -> Scene {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Chair/Seat", Mesh::cube(1.0), [0.6, 0.4, 0.2]);
        scene.add_mesh_object("Chair/Leg", Mesh::cube(0.2), [0.5, 0.3, 0.2]);
        scene.add_mesh_object("Lamp", Mesh::cube(0.5), [0.9, 0.9, 0.6]);
        scene.objects[0].transform.translation = Vec3::new(4.0, 2.0, -3.0);
        scene.objects[1].transform.translation = Vec3::new(4.0, 1.0, -3.0);
        scene.objects[0].mesh.selected_faces.insert(2);
        scene
    }

    /// A library with a chair of two parts in it, and an empty scene.
    fn with_chair(tag: &str) -> (PathBuf, crate::comment_loop_tests::Editor) {
        let root = temp_root(tag);
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        let options = SaveOptions {
            description: "Four legs would be better",
            tags: vec!["wood".into()],
            ..options("Furniture", "Chairs", "Oak chair")
        };
        let info = save_asset(&root, &chair_scene(), &[0, 1], options).unwrap();
        set_in_collection(&info, "Castle game/Props", true).unwrap();
        let mut e = crate::comment_loop_tests::Editor::new();
        e.scene = Scene::empty();
        (root, e)
    }

    fn part(scene: &Scene, name: &str) -> usize {
        scene.objects.iter().position(|o| o.name == name).unwrap_or_else(|| panic!("no part '{name}'"))
    }

    fn stored(root: &Path) -> Asset {
        load_asset(&find_asset(root, "Oak chair").unwrap()).unwrap()
    }

    fn names(scene: &Scene, update: Update) -> Vec<String> {
        update.parts(scene, &[]).into_iter().map(|i| scene.objects[i].name.clone()).collect()
    }

    /// The only update there is.
    fn update(scene: &Scene) -> Update<'_> {
        let updates = updates(scene, &HashSet::new(), &[]);
        assert_eq!(updates.len(), 1, "{updates:?}");
        updates[0]
    }

    #[test]
    fn a_changed_copy_updates_its_asset() {
        let (root, mut e) = with_chair("update_copy");
        let before = find_asset(&root, "Oak chair").unwrap();
        let old = stored(&root);
        e.scene.add_mesh_object("Floor", Mesh::plane(8.0, 1), [0.5; 3]);
        assert!(updates(&e.scene, &HashSet::new(), &[]).is_empty(), "nothing here is from the library");
        for (x, turn) in [(3.0, 90.0), (-3.0, 0.0)] {
            assert!(e.call("library_insert_asset", json!({ "asset": "Oak chair", "position": [x, 0, 1], "rotation_y_deg": turn })).ok);
        }

        // The selection says which copy it is; the floor is from no asset.
        e.scene.clear_all_selections();
        for selected in [None, Some(part(&e.scene, "Floor"))] {
            e.scene.selected_object = selected;
            assert!(updates(&e.scene, &HashSet::new(), &[]).is_empty());
        }
        for name in ["Oak chair/Seat", "Oak chair 2/Seat"] {
            let seat = part(&e.scene, name);
            e.scene.objects[seat].mesh.selected_faces.insert(0);
        }
        assert_eq!(updates(&e.scene, &HashSet::new(), &[]).len(), 2, "both are selected");
        e.scene.clear_all_selections();
        e.scene.selected_object = Some(part(&e.scene, "Oak chair/Leg"));
        assert_eq!(names(&e.scene, update(&e.scene)), ["Oak chair/Seat", "Oak chair/Leg"]);

        // The turned copy is repainted and turned further, and gets a cushion. Its leg is only hidden.
        assert!(e.call("transform_object", json!({ "group": "Oak chair", "rotate_delta_deg": [0, 30, 0] })).ok);
        let (seat, leg) = (part(&e.scene, "Oak chair/Seat"), part(&e.scene, "Oak chair/Leg"));
        e.scene.objects[seat].color = [0.1, 0.2, 0.3];
        e.scene.objects[leg].visible = false;
        let cushion = e.scene.add_mesh_object("Oak chair/Cushion", Mesh::cube(0.3), [0.9, 0.1, 0.1]);
        e.scene.objects[cushion].transform.translation = e.scene.objects[seat].transform.translation + Vec3::Y * 0.65;
        assert_eq!(names(&e.scene, update(&e.scene)), ["Oak chair/Seat", "Oak chair/Leg", "Oak chair/Cushion"], "a new part leads to its group");
        let updated = update_asset(&root, &e.scene, update(&e.scene)).unwrap();

        let new = stored(&root);
        assert_eq!((new.objects.len(), new.objects[0].color), (3, [0.1, 0.2, 0.3]));
        for (new, old) in new.objects.iter().zip(&old.objects) {
            assert!(new.visible && new.library.is_none());
            assert!(new.transform.rotation_quat().dot(old.transform.rotation_quat()).abs() > 0.99999, "it faces as before");
            assert!((new.transform.translation - old.transform.translation).length() < 1e-3, "{new:?} {old:?}");
        }
        assert_eq!((&updated.id, updated.reference()), (&before.id, before.reference()));
        assert_eq!((updated.description, updated.tags), (before.description, before.tags));
        assert_eq!(updated.collections, ["Castle game/Props"]);
        let kept: Asset = serde_json::from_slice(&fs::read(&versions(&root, &find_asset(&root, "Oak chair").unwrap())[0].path).unwrap()).unwrap();
        assert_eq!(kept.objects.len(), 2, "the version before is kept");
        assert_eq!(list(&root)[0].subsections[0].assets.len(), 1, "and is no asset itself");

        // Renamed and moved it is still the same asset; deleted there is nothing left to update.
        let moved = move_asset(&root, &find_asset(&root, "Oak chair").unwrap(), "Seats", "Wood", "Throne").unwrap();
        assert!(delete_section(&root, "Furniture", None).is_ok(), "the kept version moved too");
        assert_eq!(update_asset(&root, &e.scene, update(&e.scene)).unwrap().reference(), "Seats/Wood/Throne");
        delete_asset(&root, &moved).unwrap();
        assert!(update_asset(&root, &e.scene, update(&e.scene)).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_part_turned_on_its_own_stays_turned_in_the_asset() {
        let (root, mut e) = with_chair("update_turned_part");
        // One more part, so that the leg is outvoted.
        let mut chair = chair_scene();
        chair.objects[2].name = "Chair/Back".into();
        let info = find_asset(&root, "Oak chair").unwrap();
        let replace = SaveOptions { overwrite: true, ..options(&info.section, &info.subsection, &info.name) };
        save_asset(&root, &chair, &[0, 1, 2], replace).unwrap();
        assert!(e.call("library_insert_asset", json!({ "asset": "Oak chair", "rotation_y_deg": 45 })).ok);
        let leg = part(&e.scene, "Oak chair/Leg");
        e.scene.objects[leg].transform.rotation_deg.y += 20.0;
        update_asset(&root, &e.scene, update(&e.scene)).unwrap();
        let turns: Vec<i32> = stored(&root).objects.iter().map(|o| o.transform.rotation_deg.y.round() as i32).collect();
        assert_eq!(turns, [0, 20, 0]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn copies_of_a_copy_do_not_double_the_asset() {
        let (root, mut e) = with_chair("update_duplicates");
        assert!(e.call("library_insert_asset", json!({ "asset": "Oak chair" })).ok);
        assert!(e.call("duplicate_object", json!({ "group": "Oak chair" })).ok);
        for group in ["Oak chair", "Oak chair 2"] {
            e.scene.selected_object = Some(part(&e.scene, &format!("{group}/Seat")));
            assert_eq!(names(&e.scene, update(&e.scene)), [format!("{group}/Seat"), format!("{group}/Leg")]);
        }
        // One more leg is a part of the chair, until it is taken out of its group.
        assert!(e.call("duplicate_object", json!({ "name": "Oak chair/Leg" })).ok);
        let leg = part(&e.scene, "Oak chair/Leg Copy");
        assert_eq!(update(&e.scene).parts(&e.scene, &[]).len(), 3);
        e.scene.objects[leg].name = "Stick".into();
        e.scene.selected_object = Some(part(&e.scene, "Oak chair/Seat"));
        assert_eq!(update(&e.scene).parts(&e.scene, &[]).len(), 2);
        // A part that was renamed out of the group is still the asset's.
        let own_leg = part(&e.scene, "Oak chair/Leg");
        e.scene.objects[own_leg].name = "Left leg".into();
        assert_eq!(names(&e.scene, update(&e.scene)), ["Oak chair/Seat", "Left leg"]);
        // Scattered copies are not the asset.
        e.scene.add_mesh_object("Floor", Mesh::plane(8.0, 1), [0.5; 3]);
        let (source, floor) = (e.scene.objects[own_leg].id, e.scene.objects[part(&e.scene, "Floor")].id);
        assert!(e.call("scatter_object", json!({ "object_id": source, "target_object_id": floor, "count": 5, "merge": false })).ok);
        assert_eq!(e.scene.objects.iter().filter(|o| o.library.is_some()).count(), 4);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_project_made_from_an_asset_updates_as_a_whole() {
        let (root, mut e) = with_chair("update_project");
        assert!(e.call("new_project", json!({ "asset": "Oak chair" })).ok);
        // A new part counts without being in the group, and so does a hidden one of the asset.
        e.scene.add_mesh_object("Cushion", Mesh::cube(0.3), [0.9, 0.1, 0.1]);
        e.scene.objects[1].visible = false;
        e.scene.selected_object = Some(0);
        assert!(updates(&e.scene, &HashSet::new(), &[]).is_empty(), "saving the project updates it");
        let chair = e.scene.library_asset.clone().unwrap();
        assert_eq!(Update::Model(&chair).parts(&e.scene, &[]), [0, 1, 2]);
        // Turning the model here is a change to it.
        e.scene.objects[0].transform.rotation_deg.y = 90.0;
        let bytes = serde_json::to_vec(&e.scene).unwrap();
        let reopened: Scene = serde_json::from_slice(&bytes).unwrap();
        update_asset(&root, &reopened, Update::Model(&chair)).unwrap();
        let new = stored(&root);
        assert_eq!((new.objects.len(), new.objects[0].transform.rotation_deg.y), (3, 90.0));

        // An empty scene is a new model; undo brings the chair back with its asset.
        assert!(e.call("clear_scene", json!({})).ok);
        e.scene.add_mesh_object("Table", Mesh::cube(1.0), [0.5; 3]);
        assert_eq!(e.scene.library_asset, None);
        assert!(e.call("undo", json!({})).ok);
        assert_eq!(e.scene.library_asset, Some(chair));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saved_parts_belong_to_their_new_asset_after_an_undo() {
        let (root, mut e) = with_chair("update_saved");
        assert!(e.call("library_insert_asset", json!({ "asset": "Oak chair" })).ok);
        assert!(e.call("set_material", json!({ "group": "Oak chair", "color": [0.2, 0.1, 0.1] })).ok);
        let walnut = save_asset(&root, &e.scene, &[0, 1], options("Furniture", "Chairs", "Walnut chair")).unwrap();
        assert_ne!(walnut.id, find_asset(&root, "Oak chair").unwrap().id);
        link_parts(&mut e.scene, &walnut.id, &[0, 1]);
        assert_eq!(update(&e.scene).asset(), Some(walnut.id.as_str()));
        assert!(e.call("undo", json!({})).ok);
        assert_eq!(update(&e.scene).asset(), Some(walnut.id.as_str()), "never the chair it was made from");

        // Two of three parts: the third is in the same group and still not part of the asset.
        let mut table = Scene::empty();
        for name in ["Table/Top", "Table/Leg 1", "Table/Leg 2"] {
            table.add_mesh_object(name, Mesh::cube(1.0), [0.5; 3]);
        }
        link_parts(&mut table, "legs", &[1, 2]);
        assert_eq!(names(&table, update(&table)), ["Table/Leg 1", "Table/Leg 2"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn models_from_before_there_were_ties_are_known_by_name() {
        let (root, mut e) = with_chair("update_named");
        let old = stored(&root);
        let assets = asset_name_set(&list(&root));
        // A second asset of that name, in another place and with one part more.
        let mut other = chair_scene();
        other.objects[2].name = "Chair/Back".into();
        let second = save_asset(&root, &other, &[0, 1, 2], options("Furniture", "Old", "Oak chair")).unwrap();

        assert!(e.call("library_insert_asset", json!({ "asset": "Furniture/Chairs/Oak chair", "position": [2, 0, 0], "rotation_y_deg": 40 })).ok);
        assert!(e.call("duplicate_object", json!({ "group": "Oak chair" })).ok);
        e.scene.objects.iter_mut().for_each(|o| o.library = None);
        e.scene.add_mesh_object("Table/Top", Mesh::cube(1.0), [0.5; 3]);
        e.scene.clear_all_selections();
        e.scene.selected_object = Some(part(&e.scene, "Table/Top"));
        assert!(updates(&e.scene, &assets, &[]).is_empty());
        let seat = part(&e.scene, "Oak chair 2/Seat");
        e.scene.selected_object = Some(seat);
        e.scene.objects[seat].color = [0.1, 0.2, 0.3];
        let [named] = updates(&e.scene, &assets, &[])[..] else { panic!() };
        assert_eq!(names(&e.scene, named), ["Oak chair 2/Seat", "Oak chair 2/Leg"]);

        // Nothing is replaced before the user said which it is; the likelier one comes first.
        assert!(update_asset(&root, &e.scene, named).is_err());
        let found = candidates(&list(&root), &e.scene, named, &[]);
        assert_eq!(found.iter().map(|a| a.parts).collect::<Vec<_>>(), [2, 3]);
        let parts = named.parts(&e.scene, &[]);
        adopt(&root, &mut e.scene, &parts, &found[0]).unwrap();
        let [tied] = updates(&e.scene, &assets, &[])[..] else { panic!() };
        update_asset(&root, &e.scene, tied).unwrap();
        let new = load_asset(&found[0]).unwrap();
        assert_eq!(new.objects[0].color, [0.1, 0.2, 0.3]);
        for (new, old) in new.objects.iter().zip(&old.objects) {
            assert!(new.transform.rotation_quat().dot(old.transform.rotation_quat()).abs() > 0.99999, "it faces as before");
        }
        assert_eq!(load_asset(&second).unwrap().objects.len(), 3, "the other one is as it was");

        // A project called after an asset is that asset, and its groups are only parts of it.
        let mut cat = Scene::empty();
        cat.project_name = "oak chair".into();
        for name in ["Oak chair/Seat", "Lamp/Shade"] {
            cat.add_mesh_object(name, Mesh::cube(1.0), [0.5; 3]);
        }
        let assets: HashSet<String> = ["oak chair", "lamp"].map(String::from).into();
        cat.selected_object = Some(1);
        assert!(updates(&cat, &assets, &[]).is_empty());
        cat.project_name = "Cat".into();
        tie_project(&mut cat, &second.id);
        assert!(updates(&cat, &assets, &[]).is_empty());
        cat.library_asset = None;
        cat.project_name = "Untitled project".into();
        cat.objects.iter_mut().for_each(|o| o.library = None);
        cat.objects[0].name = "Oak chair 12/Seat".into();
        assert_eq!(updates(&cat, &assets, &[]), [Update::NamedGroup("Lamp")], "the selected one");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn what_is_built_in_a_cleared_scene_is_not_the_asset() {
        let (root, mut e) = with_chair("update_cleared");
        assert!(e.call("new_project", json!({ "asset": "Furniture/Chairs/Oak chair" })).ok);
        let chair = e.scene.library_asset.clone();
        assert!(chair.is_some());
        assert!(e.call("clear_scene", json!({})).ok);
        assert!(e.call("undo", json!({})).ok);
        assert_eq!(e.scene.library_asset, chair, "the chair is back");
        assert!(e.call("redo", json!({})).ok);
        assert!(e.call("add_primitive", json!({ "shape": "cube", "name": "Stool" })).ok);
        assert_eq!(e.scene.library_asset, None);
        // Saved as an asset of its own, it does not make the chair that asset either.
        e.scene.library_asset = Some("stool".into());
        assert!(e.call("duplicate_object", json!({ "name": "Stool" })).ok);
        assert!(e.call("undo", json!({})).ok);
        assert_eq!(e.scene.library_asset.as_deref(), Some("stool"), "saving is not undone");
        for _ in 0..2 {
            assert!(e.call("undo", json!({})).ok);
        }
        assert_eq!((e.scene.objects.len(), e.scene.library_asset.clone()), (2, chair));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn what_a_deleted_asset_leaves_is_known_by_name_again() {
        let (root, mut e) = with_chair("update_deleted");
        let first = stored(&root);
        let second = save_asset(&root, &chair_scene(), &[0, 1], options("Furniture", "Old", "Oak chair")).unwrap();
        for x in [2, 4] {
            assert!(e.call("library_insert_asset", json!({ "asset": "Furniture/Chairs/Oak chair", "position": [x, 0, 0] })).ok);
        }
        e.scene.clear_all_selections();
        e.scene.selected_object = Some(part(&e.scene, "Oak chair 2/Seat"));
        let assets = asset_name_set(&list(&root));
        let gone: Vec<String> = tied_assets(&e.scene).into_iter().map(String::from).collect();
        assert_eq!(gone.len(), 1, "two copies of one asset");
        assert!(matches!(updates(&e.scene, &assets, &[])[..], [Update::Copy(_)]));

        // With its asset deleted, the copy can become the other asset of that name, and only this copy.
        let [named] = updates(&e.scene, &assets, &gone)[..] else { panic!() };
        assert_eq!(named, Update::NamedGroup("Oak chair 2"));
        let parts = named.parts(&e.scene, &gone);
        assert_eq!(parts.len(), 2);
        assert_eq!(candidates(&list(&root), &e.scene, named, &gone).len(), 2);
        adopt(&root, &mut e.scene, &parts, &second).unwrap();
        let [Update::Copy(link)] = updates(&e.scene, &assets, &gone)[..] else { panic!() };
        assert!(!gone.contains(&link.asset));
        assert_eq!(tied_assets(&e.scene).len(), 2, "the other copy keeps its tie");
        assert_eq!(first.objects.len(), 2);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn older_and_copied_assets_get_the_right_id() {
        let (root, mut e) = with_chair("update_ids");
        let info = find_asset(&root, "Oak chair").unwrap();
        let mut meta = read_meta(&info).unwrap();
        meta.id.clear();
        write_meta(&info, &meta).unwrap();
        assert!(e.call("library_insert_asset", json!({ "asset": "Oak chair" })).ok);
        let given = find_asset(&root, "Oak chair").unwrap();
        assert_eq!((update(&e.scene).asset(), &given.collections), (Some(given.id.as_str()), &info.collections));
        assert!(!given.id.is_empty());

        // Two assets with one id, after copying the files: better none than the wrong one.
        for ext in [ASSET_EXT, META_EXT] {
            let file = |name: &str| Path::new(&info.path).with_file_name(format!("{name}{ext}"));
            fs::copy(file("Oak chair"), file("Pine chair")).unwrap();
        }
        assert!(find_by_id(&list(&root), &given.id).is_none());
        assert!(update_asset(&root, &e.scene, update(&e.scene)).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    fn options<'a>(section: &'a str, subsection: &'a str, name: &'a str) -> SaveOptions<'a> {
        SaveOptions { section, subsection, name, description: "", tags: vec![], overwrite: false }
    }

    /// The chair again, with its first part in another colour.
    fn repaint(root: &Path, shade: f32) -> AssetInfo {
        let info = find_asset(root, "Oak chair").unwrap();
        let mut chair = chair_scene();
        chair.objects[0].color = [shade; 3];
        save_asset(root, &chair, &[0, 1], SaveOptions { overwrite: true, ..options(&info.section, &info.subsection, &info.name) }).unwrap()
    }

    fn shade(root: &Path) -> f32 {
        stored(root).objects[0].color[0]
    }

    #[test]
    fn earlier_versions_stay_with_an_asset_and_can_be_brought_back() {
        let (root, _) = with_chair("versions");
        let first = find_asset(&root, "Oak chair").unwrap();
        assert_eq!((first.versions, versions(&root, &first)), (0, vec![]));
        let second = repaint(&root, 0.2);
        fs::write(second.path.replace(ASSET_EXT, THUMB_EXT), b"picture").unwrap();
        repaint(&root, 0.3);
        repaint(&root, 0.3);
        let info = find_asset(&root, "Oak chair").unwrap();
        let kept = versions(&root, &info);
        assert_eq!((info.versions, kept.len()), (2, 2), "the same model again is no new version");
        assert!(kept[0].saved > kept[1].saved && kept[0].thumbnail.exists() && !kept[1].thumbnail.exists());
        assert!(kept[0].saved.abs_diff(info.modified * 1000) < 60_000, "{kept:?}");

        // Renamed and moved it still has them.
        let info = move_asset(&root, &info, "Seats", "Wood", "Throne").unwrap();
        assert_eq!((info.versions, versions(&root, &info).len()), (2, 2));
        let back = restore_version(&root, &info, &versions(&root, &info)[1]).unwrap();
        let color = |info: &AssetInfo| load_asset(info).unwrap().objects[0].color[0];
        assert_eq!((back.reference(), &back.id, color(&back)), (info.reference(), &info.id, 0.6));
        assert_eq!((back.collections.clone(), back.versions), (info.collections, 3));
        // What it was until now is a version too.
        let back = find_asset(&root, "Throne").unwrap();
        let restored = restore_version(&root, &back, &versions(&root, &back)[0]).unwrap();
        assert_eq!((color(&restored), versions(&root, &back).len()), (0.3, 4));

        // Deleted they go to the trash with it.
        delete_asset(&root, &back).unwrap();
        assert!(!root.join(VERSIONS_DIR).join(&back.id).exists());
        let trashed = fs::read_dir(root.join(TRASH_DIR)).unwrap().flatten().find(|e| e.path().is_dir()).unwrap();
        assert!(trashed.file_name().to_string_lossy().ends_with("Seats - Wood - Throne.versions"));
        assert_eq!(versions_in(&trashed.path()).len(), 4);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saving_often_does_not_push_out_the_version_of_last_week() {
        let (root, _) = with_chair("versions_thinned");
        let info = find_asset(&root, "Oak chair").unwrap();
        let day = 24 * 60 * 60 * 1000;
        let today = saved_at(Path::new(&info.path)) / day;
        let dir = root.join(VERSIONS_DIR).join(&info.id);
        fs::create_dir_all(&dir).unwrap();
        // Three versions on each of nine days, and the one that used to be beside the asset.
        for (days_ago, hour) in (1..=9).flat_map(|d| [6, 12, 18].map(|h| (d, h))) {
            let saved = (today - days_ago) * day + hour * 60 * 60 * 1000;
            fs::copy(&info.path, dir.join(format!("{saved}{ASSET_EXT}"))).unwrap();
        }
        let backup = info.path.replace(ASSET_EXT, BACKUP_EXT);
        fs::copy(&info.path, &backup).unwrap();
        assert_eq!(find_asset(&root, "Oak chair").unwrap().versions, 28);
        repaint(&root, 0.2);
        assert!(!Path::new(&backup).exists());
        // Yesterday's three are among the newest five.
        let kept: Vec<(u64, u64)> =
            versions(&root, &info).iter().map(|v| (today - (v.saved / day).min(today), v.saved % day / 3_600_000)).collect();
        assert_eq!(kept.len(), MAX_VERSIONS, "{kept:?}");
        assert_eq!(kept[2..], [(1, 18), (1, 12), (1, 6), (2, 18), (3, 18), (4, 18), (5, 18), (6, 18)]);
        for n in 0..12 {
            repaint(&root, 0.3 + n as f32 * 0.01);
        }
        let kept = versions(&root, &info);
        assert_eq!(kept.len(), MAX_VERSIONS);
        assert!(kept.iter().filter(|v| v.saved / day < today).count() >= 4, "{kept:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_saved_project_is_in_the_library() {
        let root = temp_root("saved_project");
        let projects = temp_root("saved_project_files");
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        crate::project::set_test_folder("RUST_MODELER_PROJECTS", &projects);
        let mut e = crate::comment_loop_tests::Editor::new();
        let library = |r: &crate::ipc::IpcResponse| {
            assert!(r.ok, "{}", r.message);
            (r.data["library"]["status"].as_str().unwrap().to_string(), r.data["library"]["asset"].as_str().unwrap_or("").to_string())
        };
        let color = |name: &str| load_asset(&find_asset(&root, name).unwrap()).unwrap().objects[0].color[0];

        // Nothing to see, nothing to keep.
        e.scene = Scene::empty();
        e.scene.project_name = "Castle".into();
        assert_eq!(library(&e.call("save_project", json!({}))).0, "nothing to add");
        assert!(list(&root).is_empty());

        // The first time it is added, in no collection, and from then on it is that asset.
        e.scene.add_mesh_object("Gate", Mesh::cube(1.0), [0.1; 3]);
        let saved = e.call("save_project", json!({}));
        assert_eq!(library(&saved), ("added".into(), "General/General/Castle".into()));
        assert!(saved.message.contains("not in a collection"), "{}", saved.message);
        let castle = find_asset(&root, "Castle").unwrap();
        assert!(castle.collections.is_empty());
        assert_eq!(library(&e.call("save_project", json!({}))).0, "unchanged");
        assert_eq!(find_asset(&root, "Castle").unwrap().versions, 0);
        e.scene.objects[0].color = [0.2; 3];
        assert_eq!(library(&e.call("save_project", json!({}))).0, "updated");
        assert_eq!((color("Castle"), find_asset(&root, "Castle").unwrap().versions), (0.2, 1));
        // Also after it was moved to a collection and renamed, and when the project is opened again.
        let castle = move_asset(&root, &castle, "Buildings", "General", "Fort").unwrap();
        let place = create_collection(&root, "Castle game/Buildings").unwrap();
        set_in_collection(&castle, &place, true).unwrap();
        let path = e.scene.project_path.clone().unwrap();
        assert!(e.call("new_project", json!({ "name": "Other" })).ok);
        assert!(e.call("open_project", json!({ "path": path })).ok);
        e.scene.objects[0].color = [0.3; 3];
        assert_eq!(library(&e.call("save_project", json!({}))), ("updated".into(), "Buildings/General/Fort".into()));
        assert_eq!(find_asset(&root, "Fort").unwrap().collections, [place]);

        // Saved as another file it is another project, and the first one stays as it is.
        e.scene.objects[0].color = [0.4; 3];
        e.scene.project_name = "Ruin".into();
        let ruin = projects.join("Ruin.spatial.json");
        assert_eq!(library(&e.call("save_project", json!({ "path": ruin, "collection": "Castle game/Old" }))).0, "added");
        assert_eq!((color("Fort"), color("Ruin")), (0.3, 0.4));
        assert_eq!(find_asset(&root, "Ruin").unwrap().collections, ["Castle game/Old"]);

        // A file that cannot be written leaves the library and the project as they were.
        let (tied, assets) = (e.scene.library_asset.clone(), list(&root)[0].subsections[0].assets.len());
        assert!(!e.call("save_project", json!({ "path": projects.join("missing/Ruin 2.spatial.json") })).ok);
        assert_eq!((e.scene.library_asset.clone(), list(&root)[0].subsections[0].assets.len()), (tied, assets));
        assert_eq!(e.scene.project_path.as_deref(), ruin.to_str());
        assert!(!e.call("save_project", json!({ "collection": "a//b" })).ok);

        // A new project goes to the place that was chosen for it, once there is something in it.
        assert!(!e.call("new_project", json!({ "name": "Well", "collection": "a//b" })).ok);
        assert!(e.call("new_project", json!({ "name": "Well: 1/2", "collection": "castle game/Props" })).ok);
        e.scene.add_mesh_object("Stones", Mesh::cube(1.0), [0.5; 3]);
        assert_eq!(library(&e.call("save_project", json!({ "path": projects.join("Well.spatial.json") }))).0, "added");
        assert_eq!(find_asset(&root, "Well- 1-2").unwrap().collections, ["Castle game/Props"]);
        assert!(e.scene.library_place.is_none());

        // Left without saving it is added, but it replaces nothing.
        assert!(e.call("new_project", json!({ "name": "Tower" })).ok);
        e.scene.add_mesh_object("Stones", Mesh::cube(1.0), [0.6; 3]);
        assert!(e.call("new_project", json!({ "name": "Next", "save_current": true })).ok);
        assert_eq!(color("Tower"), 0.6);
        assert!(e.call("open_project", json!({ "path": projects.join("Tower.spatial.json") })).ok);
        assert_eq!(e.scene.library_asset, Some(find_asset(&root, "Tower").unwrap().id), "the file says so too");
        e.scene.objects[0].color = [0.7; 3];
        assert!(e.call("new_project", json!({ "save_current": true })).ok);
        assert_eq!(color("Tower"), 0.6);
        // One without a name is not.
        e.scene.add_mesh_object("Test", Mesh::cube(1.0), [0.6; 3]);
        assert!(e.call("new_project", json!({ "name": "Next", "save_current": true })).ok);
        assert!(find_asset(&root, "Untitled project").is_err());
        for dir in [root, projects] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_project_with_the_name_of_an_asset_asks_which_it_is() {
        let (root, mut e) = with_chair("same_name_project");
        let projects = temp_root("same_name_project_files");
        crate::project::set_test_folder("RUST_MODELER_PROJECTS", &projects);
        let before = find_asset(&root, "Oak chair").unwrap();
        let start = |e: &mut crate::comment_loop_tests::Editor, shade: f32| {
            assert!(e.call("new_project", json!({ "name": "oak chair" })).ok);
            e.scene.add_mesh_object("Seat", Mesh::cube(1.0), [shade; 3]);
        };
        start(&mut e, 0.1);
        let asked = e.call("save_project", json!({}));
        assert!(asked.ok && Path::new(asked.data["path"].as_str().unwrap()).exists());
        assert_eq!(asked.data["library"]["status"], "which asset");
        assert_eq!(asked.data["library"]["candidates"], json!([before.reference()]));
        assert_eq!((shade(&root), e.scene.library_asset.clone()), (0.6, None), "nothing is replaced without an answer");

        // Left alone, one more, or the one it is.
        assert_eq!(e.call("save_project", json!({ "library_asset": "none" })).data["library"]["status"], "left alone");
        let added = e.call("save_project", json!({ "library_asset": "new" }));
        assert_eq!((added.data["library"]["status"].as_str(), shade(&root)), (Some("added"), 0.6));
        assert_eq!(find_asset(&root, "oak chair 2").unwrap().parts, 1);
        assert_eq!(e.call("save_project", json!({})).data["library"]["status"], "unchanged", "it does not ask again");
        start(&mut e, 0.3);
        assert!(!e.call("save_project", json!({ "library_asset": "Missing one" })).data["library"]["error"].is_null());
        assert!(e.call("save_project", json!({ "library_asset": before.reference() })).ok);
        assert_eq!((shade(&root), find_asset(&root, &before.reference()).unwrap().id), (0.3, before.id));

        // A batch that is undone takes the asset back with the file.
        assert!(e.call("new_project", json!({ "name": "Stool" })).ok);
        let failed = e.call("batch", json!({ "commands": [
            { "tool": "add_primitive", "args": { "type": "cube", "name": "Seat" } },
            { "tool": "save_project", "args": {} },
            { "tool": "delete_object", "args": { "name": "Nothing" } },
        ] }));
        assert!(!failed.ok && find_asset(&root, "Stool").is_err() && e.scene.library_asset.is_none());
        for dir in [root, projects] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn a_chair_in_a_saved_room_is_still_a_copy_of_the_chair() {
        let (root, mut e) = with_chair("room_project");
        let projects = temp_root("room_project_files");
        crate::project::set_test_folder("RUST_MODELER_PROJECTS", &projects);
        let chair = find_asset(&root, "Oak chair").unwrap();
        e.scene.project_name = "Room".into();
        e.scene.add_mesh_object("Floor", Mesh::cube(4.0), [0.2; 3]);
        assert!(e.call("library_insert_asset", json!({ "asset": "Oak chair" })).ok);
        assert_eq!(e.call("save_project", json!({})).data["library"]["status"], "added");
        let room = find_asset(&root, "Room").unwrap();
        assert_eq!((room.parts, e.scene.library_asset.as_ref()), (3, Some(&room.id)));
        let seat = part(&e.scene, "Oak chair/Seat");
        e.scene.objects[seat].color = [0.9; 3];
        // Saving the room says nothing about the chair everywhere else; the button does.
        assert_eq!(e.call("save_project", json!({})).data["library"]["status"], "updated");
        assert_eq!(shade(&root), 0.6);
        e.scene.clear_all_selections();
        e.scene.selected_object = Some(seat);
        assert_eq!(update(&e.scene).asset(), Some(chair.id.as_str()));
        update_asset(&root, &e.scene, update(&e.scene)).unwrap();
        assert_eq!((shade(&root), stored(&root).objects.len()), (0.9, 2));

        // A copy from before there were ties is part of the room, until it is saved as the chair.
        let leg = part(&e.scene, "Oak chair/Leg");
        link_parts(&mut e.scene, &room.id, &[seat, leg]);
        assert!(updates(&e.scene, &HashSet::new(), &[]).is_empty());
        link_parts(&mut e.scene, &chair.id, &[seat, leg]);
        assert_eq!(update(&e.scene).asset(), Some(chair.id.as_str()));
        for dir in [root, projects] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn save_list_insert_round_trip() {
        let root = temp_root("round_trip");
        let scene = chair_scene();
        let info = save_asset(&root, &scene, &[0, 1], options("Furniture", "Chairs", "Oak chair")).unwrap();
        assert_eq!((info.parts, info.faces), (2, 12));
        assert_eq!(info.reference(), "Furniture/Chairs/Oak chair");
        assert!(save_asset(&root, &scene, &[0, 1], options("furniture", "CHAIRS", "Oak chair")).is_err());
        assert!(save_asset(&root, &scene, &[0, 1], options("furniture", "CHAIRS", "OAK CHAIR")).is_err());
        let replaced = save_asset(&root, &scene, &[0, 1], SaveOptions {
            overwrite: true,
            ..options("Furniture", "Chairs", "OAK CHAIR")
        }).unwrap();
        assert_eq!(replaced.reference(), info.reference());
        let lamp = save_asset(&root, &scene, &[2], options("furniture", "Lighting", "Lamp")).unwrap();
        assert_eq!(lamp.reference(), "Furniture/Lighting/Lamp");

        let tree = list(&root);
        assert_eq!(tree.len(), 1);
        let subs: Vec<&str> = tree[0].subsections.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(subs, ["Chairs", "Lighting"]);
        assert_eq!(tree[0].subsections[0].assets[0].name, "Oak chair");

        let found = find_asset(&root, "oak chair").unwrap();
        let asset = load_asset(&found).unwrap();
        assert!(asset.objects.iter().all(|o| o.mesh.selected_faces.is_empty()));
        // The base centre of the saved parts is the asset origin.
        let (min, max) = bounds_of(&asset.objects).unwrap();
        assert!(min.y.abs() < 1e-5 && (min.x + max.x).abs() < 1e-5 && (min.z + max.z).abs() < 1e-5);

        let mut target = chair_scene();
        let indices = insert_asset(&mut target, &asset, Vec3::new(10.0, 0.0, 0.0), 90.0, 2.0);
        let names: Vec<&str> = indices.iter().map(|&i| target.objects[i].name.as_str()).collect();
        // "Oak chair" is free; the parts keep their own names under the new group.
        assert_eq!(names, ["Oak chair/Seat", "Oak chair/Leg"]);
        let again = insert_asset(&mut target, &asset, Vec3::ZERO, 0.0, 1.0);
        assert_eq!(target.objects[again[0]].name, "Oak chair 2/Seat");
        let placed: Vec<SceneObject> = indices.iter().map(|&i| target.objects[i].clone()).collect();
        let (min, max) = bounds_of(&placed).unwrap();
        assert!((min.y).abs() < 1e-4 && ((min.x + max.x) * 0.5 - 10.0).abs() < 1e-4);
        assert!(((max.y - min.y) - 2.0 * info.size[1]).abs() < 1e-4);
        target.validate().unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sections_move_and_delete() {
        let root = temp_root("sections");
        let scene = chair_scene();
        create_section(&root, "Props", Some("Empty")).unwrap();
        assert!(create_section(&root, "../escape", None).is_err());
        assert!(clean_name(".hidden", "section").is_err());
        assert!(clean_name("CON", "asset").is_err());
        assert!(clean_name("nul.txt", "asset").is_err());
        let info = save_asset(&root, &scene, &[2], options("Props", "Lights", "Lamp")).unwrap();
        assert!(delete_section(&root, "Props", None).is_err());
        assert!(root.join("Props/Empty").is_dir(), "a refused delete removes nothing");
        delete_section(&root, "Props", Some("Empty")).unwrap();

        let moved = move_asset(&root, &info, "Lighting", "Table", "Desk lamp").unwrap();
        assert_eq!(moved.reference(), "Lighting/Table/Desk lamp");
        assert!(find_asset(&root, "Lamp").is_err());
        let renamed = load_asset(&moved).unwrap();
        let mut target = Scene::empty();
        let indices = insert_asset(&mut target, &renamed, Vec3::ZERO, 0.0, 1.0);
        assert_eq!(target.objects[indices[0]].name, "Desk lamp");
        delete_section(&root, "Props", None).unwrap();

        delete_asset(&root, &moved).unwrap();
        assert!(find_asset(&root, "Desk lamp").is_err());
        assert_eq!(fs::read_dir(root.join(TRASH_DIR)).unwrap().count(), 2);
        delete_section(&root, "Lighting", None).unwrap();
        assert!(list(&root).is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tools_save_insert_and_undo() {
        let root = temp_root("tools");
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        let mut scene = chair_scene();
        let mut camera = OrbitCamera::default();
        let mut history = UndoHistory::default();
        let mut ui = crate::ui::UiState::default();
        let (mut shading, mut wire, mut grid) = (ViewportShading::StudioLit, false, true);
        let mut run = |scene: &mut Scene, tool: &str, args: Value| {
            crate::ipc::execute_ipc_command(
                &IpcRequest { tool: tool.into(), args },
                scene,
                &mut camera,
                &mut history,
                &mut ui,
                &mut shading,
                &mut wire,
                &mut grid,
            )
        };
        let saved = run(
            &mut scene,
            "library_save_asset",
            json!({ "name": "Oak chair", "section": "Furniture", "group": "Chair", "thumbnail": false, "tags": ["wood"] }),
        );
        assert!(saved.ok, "{}", saved.message);
        assert_eq!(saved.data["asset"], "Furniture/General/Oak chair");
        assert_eq!(scene.objects.len(), 3, "saving leaves the scene alone");

        let listed = run(&mut scene, "library_list", json!({ "search": "WOOD" }));
        assert_eq!(listed.data["sections"][0]["subsections"][0]["assets"][0]["parts"], 2);
        assert!(run(&mut scene, "library_list", json!({ "search": "metal" })).data["sections"].as_array().unwrap().is_empty());

        let inserted = run(&mut scene, "library_insert_asset", json!({ "asset": "oak chair", "position": [1, 0, 2] }));
        assert!(inserted.ok, "{}", inserted.message);
        assert_eq!(scene.objects.len(), 5);
        assert_eq!(inserted.data["objects"][0]["name"], "Oak chair/Seat");
        assert!(run(&mut scene, "undo", json!({})).ok);
        assert_eq!(scene.objects.len(), 3);

        // Godot: snake_case path, parts merged, a collision box; Blender: names and parts kept.
        let out = root.join("exports");
        let godot = run(&mut scene, "library_export", json!({ "directory": out, "collision": "box" }));
        assert!(godot.ok, "{}", godot.message);
        let entry = &godot.data["exported"][0];
        assert!(Path::new(entry["path"].as_str().unwrap()).ends_with("furniture/general/oak_chair.glb"));
        assert_eq!((entry["meshes"].as_u64(), entry["collision_shapes"].as_u64()), (Some(1), Some(1)));
        assert!(godot.message.contains("not inside a Godot project"));
        let blender = run(
            &mut scene,
            "library_export",
            json!({ "directory": out, "asset": "Oak chair", "target": "blender", "collision": "box" }),
        );
        let entry = &blender.data["exported"][0];
        assert!(Path::new(entry["path"].as_str().unwrap()).ends_with("Furniture/General/Oak chair.glb"));
        assert_eq!((entry["meshes"].as_u64(), entry["collision_shapes"].as_u64()), (Some(2), Some(0)));
        let back = crate::io::import_file(Path::new(entry["path"].as_str().unwrap())).unwrap();
        assert_eq!(back.parts.len(), 2);
        let back = crate::io::join(&back.parts).mesh;
        assert_eq!(back.faces.len(), 24, "two cubes come back as triangles");
        assert!(back.colors.contains(&[0.6, 0.4, 0.2]));
        assert!(back.colors.contains(&[0.5, 0.3, 0.2]));
        let baked = run(&mut scene, "library_export", json!({
            "directory": out.join("baked"),
            "assets": ["Furniture/General/Oak chair"],
            "bake_texture": true,
            "texture_size": 128,
        }));
        assert!(baked.ok, "{}", baked.message);
        assert_eq!(baked.data["exported"][0]["textures"], 1);
        assert!(!run(&mut scene, "library_export", json!({ "directory": out, "section": "Nope" })).ok);
        let exported = run(&mut scene, "export_model", json!({ "path": out.join("scene.glb"), "group": "Chair", "merge": true }));
        assert!(exported.ok, "{}", exported.message);
        assert_eq!(exported.data["parts"], 2);

        assert!(!run(&mut scene, "library_insert_asset", json!({ "asset": "Missing" })).ok);
        assert!(!run(&mut scene, "library_delete_section", json!({ "section": "Furniture" })).ok);
        assert!(run(&mut scene, "library_delete_asset", json!({ "asset": "Furniture/General/Oak chair" })).ok);
        assert!(run(&mut scene, "library_delete_section", json!({ "section": "Furniture" })).ok);

        for name in ["Oak chair", "Oak-chair"] {
            assert!(run(&mut scene, "library_save_asset", json!({
                "name": name, "section": "Furniture", "group": "Chair", "thumbnail": false
            })).ok);
        }
        let collision_out = root.join("colliding-exports");
        let result = run(&mut scene, "library_export", json!({ "directory": collision_out }));
        assert!(!result.ok);
        assert!(result.message.contains("both export to"));
        assert!(!collision_out.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn collections_hold_assets_and_follow_them() {
        let root = temp_root("collections");
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        let mut scene = chair_scene();
        let (mut camera, mut history, mut ui) = (OrbitCamera::default(), UndoHistory::default(), crate::ui::UiState::default());
        let mut run = |tool: &str, args: Value| {
            crate::ipc::execute_ipc_command(
                &IpcRequest { tool: tool.into(), args },
                &mut scene,
                &mut camera,
                &mut history,
                &mut ui,
                &mut ViewportShading::StudioLit,
                &mut false,
                &mut true,
            )
        };
        let in_collection = |name: &str| -> Vec<String> {
            collection_assets(&root, name).iter().map(AssetInfo::reference).collect()
        };
        let names = || -> Vec<(String, usize)> {
            collections(&root, &list(&root)).into_iter().map(|p| (p.name, p.assets)).collect()
        };

        // Saving can put the asset straight into a collection, which is made when it is missing.
        for (name, group) in [("Oak chair", "Chair"), ("Lamp", "Lamp")] {
            let saved = run("library_save_asset", json!({
                "name": name, "section": "Furniture", "group": group, "collection": "Castle game", "thumbnail": false
            }));
            assert!(saved.ok, "{}", saved.message);
            assert_eq!(saved.data["collections"], json!(["Castle game"]));
            // Libraries made before collections had this name stay readable, and the other way round.
            let meta = Path::new(saved.data["path"].as_str().unwrap()).with_file_name(format!("{name}.meta.json"));
            let meta: Value = serde_json::from_slice(&fs::read(meta).unwrap()).unwrap();
            assert_eq!(meta["projects"], json!(["Castle game"]));
        }
        assert!(!run("library_save_asset", json!({
            "name": "Unsaved", "section": "Furniture", "group": "Lamp", "collection": "a//b", "thumbnail": false
        })).ok);
        assert!(find_asset(&root, "Unsaved").is_err(), "a wrong collection name saves nothing");

        // Without a section, assets with one name in two collections stay apart.
        for collection in ["Castle game", "Moon base"] {
            let saved = run("library_save_asset", json!({
                "name": "Torch", "group": "Lamp", "collection": collection, "thumbnail": false
            }));
            assert!(saved.ok, "{}", saved.message);
            assert_eq!(saved.data["asset"], json!(format!("{collection}/General/Torch")));
            let info = find_asset(&root, saved.data["asset"].as_str().unwrap()).unwrap();
            delete_asset(&root, &info).unwrap();
        }
        delete_collection(&root, "Moon base").unwrap();
        fs::remove_dir_all(root.join(TRASH_DIR)).unwrap();

        // One asset in two collections; the name's capitals do not make another collection.
        let edited = run("library_edit_collection", json!({ "collection": "Beach level", "add": ["lamp"] }));
        assert!(edited.ok, "{}", edited.message);
        assert!(run("library_edit_collection", json!({ "collection": "CASTLE GAME", "add": ["lamp"] })).ok);
        assert!(run("library_edit_collection", json!({ "collection": "Empty one" })).ok);
        assert_eq!(names(), [("Beach level".into(), 1), ("Castle game".into(), 2), ("Empty one".into(), 0)]);
        let listed = run("library_list", json!({ "collection": "beach level" }));
        assert_eq!(listed.data["sections"][0]["subsections"][0]["assets"].as_array().unwrap().len(), 1);
        assert_eq!(listed.data["collections"].as_array().unwrap().len(), 3);

        // A mistake changes nothing.
        for args in [
            json!({ "collection": "Beach level", "add": ["Oak chair", "Missing"] }),
            json!({ "collection": "Beach level", "add": ["Oak chair"], "remove": ["Oak chair"] }),
            json!({ "collection": "Baech level", "remove": ["Lamp"] }),
            json!({ "collection": "Beach level", "new_name": "castle game" }),
        ] {
            assert!(!run("library_edit_collection", args.clone()).ok, "{args}");
        }
        assert_eq!(in_collection("Beach level"), ["Furniture/General/Lamp"]);
        assert_eq!(names().len(), 3);

        // Collections follow an asset that moves, is saved again or comes back from the trash.
        assert!(run("library_move_asset", json!({ "asset": "Lamp", "section": "Lights", "name": "Desk lamp" })).ok);
        assert!(run("library_save_asset", json!({
            "name": "desk LAMP", "section": "Lights", "group": "Lamp", "overwrite": true, "thumbnail": false
        })).ok);
        assert_eq!(in_collection("Beach level"), ["Lights/General/Desk lamp"]);
        let info = find_asset(&root, "Desk lamp").unwrap();
        delete_asset(&root, &info).unwrap();
        assert!(in_collection("Beach level").is_empty());
        for entry in fs::read_dir(root.join(TRASH_DIR)).unwrap().flatten() {
            let file = entry.file_name().into_string().unwrap();
            let file = file.split_once("General - ").unwrap().1.to_string();
            fs::rename(entry.path(), root.join("Lights/General").join(file)).unwrap();
        }
        assert_eq!(in_collection("Beach level"), ["Lights/General/Desk lamp"]);

        // An asset copied in without its summary gets a complete one.
        fs::remove_file(meta_path(&info)).unwrap();
        assert!(run("library_edit_collection", json!({ "collection": "Beach level", "add": ["Desk lamp"] })).ok);
        let info = find_asset(&root, "Desk lamp").unwrap();
        assert_eq!((info.parts, info.faces), (1, 6));

        let out = root.join("exported");
        assert!(run("library_export", json!({ "directory": out, "collection": "beach level" })).ok);
        assert!(out.join("beach_level/desk_lamp.glb").exists() && !out.join("furniture").exists());
        assert!(!run("library_export", json!({ "directory": out, "collection": "Nope" })).ok);

        assert!(run("library_edit_collection", json!({ "collection": "beach level", "new_name": "Harbour" })).ok);
        assert_eq!(in_collection("Harbour"), ["Lights/General/Desk lamp"]);
        assert!(run("library_edit_collection", json!({ "collection": "Harbour", "remove": ["Desk lamp"] })).ok);
        assert_eq!(names(), [("Castle game".into(), 1), ("Empty one".into(), 0), ("Harbour".into(), 0)]);
        assert!(run("library_delete_collection", json!({ "collection": "castle game" })).ok);
        assert_eq!(names().len(), 2);
        assert!(find_asset(&root, "Oak chair").is_ok(), "assets outlive their collection");

        // A damaged list is reported and never written over.
        fs::write(root.join(COLLECTIONS_FILE), b"not json").unwrap();
        assert!(!run("library_edit_collection", json!({ "collection": "New one" })).ok);
        assert_eq!(fs::read(root.join(COLLECTIONS_FILE)).unwrap(), b"not json");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn collections_have_folders() {
        let root = temp_root("folders");
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        let mut scene = chair_scene();
        let (mut camera, mut history, mut ui) = (OrbitCamera::default(), UndoHistory::default(), crate::ui::UiState::default());
        let mut run = |tool: &str, args: Value| {
            crate::ipc::execute_ipc_command(
                &IpcRequest { tool: tool.into(), args },
                &mut scene,
                &mut camera,
                &mut history,
                &mut ui,
                &mut ViewportShading::StudioLit,
                &mut false,
                &mut true,
            )
        };
        let mut ok = |tool: &str, args: Value| {
            let response = run(tool, args.clone());
            assert!(response.ok, "{tool} {args}: {}", response.message);
            response.data
        };
        let places = |name: &str| find_asset(&root, name).unwrap().collections;
        let tree = || -> Vec<String> {
            collections(&root, &list(&root)).iter().map(|p| format!("{} {}", p.name, p.assets)).collect()
        };

        // A folder is made with the ones above it, and a name is only taken in one folder.
        for place in ["Castle game/Props/Lighting", "Castle game / Props", "Beach level"] {
            ok("library_save_asset", json!({ "name": "Torch", "group": "Lamp", "collection": place, "thumbnail": false }));
        }
        assert_eq!(tree(), ["Beach level 1", "Castle game 2", "Castle game/Props 2", "Castle game/Props/Lighting 1"]);
        let again = json!({ "name": "torch", "group": "Lamp", "collection": "castle game/props", "thumbnail": false });
        assert!(!accepted_without_overwrite(&root, &again), "a taken name needs overwrite");
        let props = "Castle game/Props/Torch";
        assert_eq!(places(props), ["Castle game/Props"]);

        // Moving inside a collection keeps its other collections; the freed name can be used again.
        ok("library_edit_collection", json!({ "collection": "Beach level/Night", "add": [props] }));
        ok("library_edit_collection", json!({ "collection": "castle GAME/Weapons", "add": [props] }));
        assert_eq!(places(props), ["Beach level/Night", "Castle game/Weapons"]);
        let second = ok("library_save_asset", json!({ "name": "Torch", "group": "Lamp", "collection": "Castle game/Props", "thumbnail": false }));
        assert_eq!(second["asset"], json!("Castle game/Props 2/Torch"));
        assert_eq!(places(props), ["Beach level/Night", "Castle game/Weapons"], "the moved one is not replaced");

        // A filter includes the folders below; export writes the collection's folders.
        let listed = ok("library_list", json!({ "collection": "castle game/props" }));
        assert_eq!(listed["sections"][0]["subsections"].as_array().unwrap().len(), 2);
        let out = root.join("exported");
        ok("library_export", json!({ "directory": out, "collection": "Castle game" }));
        for file in ["weapons/torch.glb", "props/torch.glb", "props/lighting/torch.glb"] {
            assert!(out.join("castle_game").join(file).exists(), "{file}");
        }

        // Renaming a folder keeps what is below it; a sibling's name is refused.
        ok("library_edit_collection", json!({ "collection": "Castle game/Props", "new_name": "Items" }));
        assert_eq!(places("Castle game/Props - Lighting/Torch"), ["Castle game/Items/Lighting"]);
        assert!(rename_collection(&root, "Castle game/Items", "weapons").is_err());
        assert!(rename_collection(&root, "Castle game/Items", "a/b").is_err());
        ok("library_edit_collection", json!({ "collection": "Castle game", "new_name": "Fortress" }));
        assert_eq!(places(props), ["Beach level/Night", "Fortress/Weapons"]);

        // Taken out of a folder an asset is in the collection; a deleted folder leaves its assets above.
        ok("library_edit_collection", json!({ "collection": "Fortress/Weapons", "remove": [props] }));
        assert_eq!(places(props), ["Beach level/Night", "Fortress"]);
        ok("library_delete_collection", json!({ "collection": "Fortress/Items/Lighting" }));
        assert_eq!(places("Castle game/Props - Lighting/Torch"), ["Fortress/Items"]);
        ok("library_delete_collection", json!({ "collection": "Fortress" }));
        assert_eq!(tree(), ["Beach level 2", "Beach level/Night 1"]);
        assert_eq!(list(&root).iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets).count(), 4);
        assert!(create_collection(&root, "a/b/c/d/e/f/g/h/i").is_err() && create_collection(&root, "a//b").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    /// Whether saving with `args` would be accepted, without the scene the other calls share.
    fn accepted_without_overwrite(root: &Path, args: &Value) -> bool {
        let collection = clean_collection_path(args["collection"].as_str().unwrap()).unwrap();
        let (section, subsection, taken) = place_for(&list(root), args["name"].as_str().unwrap(), &collection);
        assert!(taken);
        save_asset(root, &chair_scene(), &[2], options(&section, &subsection, args["name"].as_str().unwrap())).is_ok()
    }

    #[test]
    fn parts_come_from_arguments_or_the_selection() {
        let mut scene = chair_scene();
        assert_eq!(parts_from_args(&scene, &json!({ "group": "Chair" })).unwrap(), [0, 1]);
        assert_eq!(parts_from_args(&scene, &json!({ "names": ["lamp"] })).unwrap(), [2]);
        scene.objects[1].visible = false;
        assert_eq!(parts_from_args(&scene, &json!({ "all": true })).unwrap(), [0, 2]);
        scene.objects[1].visible = true;
        // Active part (the lamp, added last) plus the seat with a selected face.
        assert_eq!(parts_from_args(&scene, &json!({})).unwrap(), [0, 2]);
        assert!(parts_from_args(&scene, &json!({ "object_ids": [99] })).is_err());
        // Empty explicit lists must error instead of silently falling back to the selection.
        assert!(parts_from_args(&scene, &json!({ "object_ids": [] })).is_err());
        assert!(parts_from_args(&scene, &json!({ "names": [] })).is_err());
        scene.clear_all_selections();
        scene.selected_object = None;
        assert!(parts_from_args(&scene, &json!({})).is_err());
    }

    #[test]
    fn library_export_lookup_hidden_section_and_case_rename() {
        let root = std::env::temp_dir().join(format!("rust_modeler_lib_edge_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        let mut scene = chair_scene();
        let (mut camera, mut history, mut ui) = (OrbitCamera::default(), UndoHistory::default(), crate::ui::UiState::default());
        let mut run = |scene: &mut Scene, tool: &str, args: Value| {
            crate::ipc::execute_ipc_command(
                &IpcRequest { tool: tool.into(), args },
                scene,
                &mut camera,
                &mut history,
                &mut ui,
                &mut ViewportShading::StudioLit,
                &mut false,
                &mut true,
            )
        };

        // Save with a fake thumbnail and verify case-only rename keeps the thumbnail.
        let saved = run(&mut scene, "library_save_asset", json!({
            "name": "oak chair", "section": "Furniture", "subsection": "Seating", "group": "Chair", "thumbnail": false
        }));
        assert!(saved.ok, "{}", saved.message);
        let thumb = Path::new(saved.data["path"].as_str().unwrap()).with_file_name("oak chair.png");
        fs::write(&thumb, b"png").unwrap();
        let renamed = run(&mut scene, "library_move_asset", json!({
            "asset": "Furniture/Seating/oak chair", "name": "Oak Chair"
        }));
        assert!(renamed.ok, "{}", renamed.message);
        assert!(Path::new(renamed.data["path"].as_str().unwrap()).with_file_name("Oak Chair.png").exists());

        // library_export `assets` accepts case-insensitive references and short names, and rejects scale <= 0.
        let out = root.join("exported");
        assert!(!run(&mut scene, "library_export", json!({ "directory": out, "assets": ["Oak Chair"], "scale": 0 })).ok);
        let exported = run(&mut scene, "library_export", json!({
            "directory": out,
            "assets": ["furniture/seating/oak chair"],
        }));
        assert!(exported.ok, "{}", exported.message);
        let exported_short = run(&mut scene, "library_export", json!({
            "directory": out.join("short"),
            "assets": ["oak chair"],
        }));
        assert!(exported_short.ok, "{}", exported_short.message);

        // A hidden directory inside a section prevents deleting sibling empty subsections.
        create_section(&root, "Props", Some("EmptySub")).unwrap();
        fs::create_dir_all(root.join("Props/.hidden")).unwrap();
        assert!(delete_section(&root, "Props", None).is_err());
        assert!(root.join("Props/EmptySub").is_dir(), "refused delete must leave sibling subsections intact");

        // Empty or wrong-typed filters in library_export must error rather than exporting the whole library.
        for bad_args in [
            json!({ "directory": out.join("bad1"), "asset": "" }),
            json!({ "directory": out.join("bad2"), "asset": "   " }),
            json!({ "directory": out.join("bad3"), "asset": 123 }),
            json!({ "directory": out.join("bad4"), "assets": [] }),
            json!({ "directory": out.join("bad5"), "section": "  " }),
            json!({ "directory": out.join("bad6"), "subsection": "" }),
        ] {
            assert!(!run(&mut scene, "library_export", bad_args.clone()).ok, "should reject {bad_args}");
        }

        // Non-ASCII section names match case-insensitively across save, list, and export.
        let saved_u = run(&mut scene, "library_save_asset", json!({
            "name": "Stuhl", "section": "Möbel", "subsection": "Sitzplätze", "group": "Chair", "thumbnail": false
        }));
        assert!(saved_u.ok, "{}", saved_u.message);
        let listed_u = run(&mut scene, "library_list", json!({ "section": "möbel" }));
        assert!(listed_u.ok && listed_u.data["sections"].as_array().unwrap().len() == 1);
        let exported_u = run(&mut scene, "library_export", json!({
            "directory": out.join("unicode"),
            "section": "möbel",
            "subsection": "sitzplätze",
        }));
        assert!(exported_u.ok, "{}", exported_u.message);

        // Disk-mutating library tools are disallowed during background operations and non-cancellable.
        for tool in DISK_WRITES {
            assert!(crate::ipc::writes_external_files(tool), "{tool}");
            assert!(!crate::ipc::allowed_during_operation(tool), "{tool}");
        }
        assert!(crate::ipc::allowed_during_operation("library_list"));
        assert!(crate::ipc::allowed_during_operation("library_show"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn bundled_example_assets_seed_once_and_validate() {
        let bundled = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/library");
        assert!(bundled.is_dir(), "bundled example assets missing at {}", bundled.display());

        let fresh = temp_root("seed_fresh");
        let copied = seed_examples_from(&fresh, &bundled).unwrap();
        assert!(copied >= 4, "expected at least 4 bundled examples, got {copied}");

        let sections = list(&fresh);
        let assets: Vec<AssetInfo> = sections
            .iter()
            .flat_map(|s| &s.subsections)
            .flat_map(|s| &s.assets)
            .cloned()
            .collect();
        assert_eq!(assets.len(), copied);
        for info in &assets {
            assert!(info.thumbnail.is_some(), "{} is missing a thumbnail", info.reference());
            assert!(!info.collections.is_empty(), "{} should be in a collection", info.reference());
            let loaded = load_asset(info).unwrap_or_else(|e| panic!("{} invalid: {e}", info.reference()));
            assert!(!loaded.objects.is_empty());
        }
        let cols = collections(&fresh, &sections);
        assert!(cols.iter().any(|c| c.name == "Examples"));

        // Deleting all seeded examples must stay deleted on the next launch.
        for info in &assets {
            delete_asset(&fresh, info).unwrap();
        }
        let count_assets = |dir: &Path| {
            list(dir).iter().flat_map(|s| &s.subsections).map(|s| s.assets.len()).sum::<usize>()
        };
        assert_eq!(count_assets(&fresh), 0);
        assert_eq!(seed_examples_from(&fresh, &bundled).unwrap(), 0);
        assert_eq!(count_assets(&fresh), 0);

        // A library that already has user assets is left completely untouched.
        let existing = temp_root("seed_existing");
        let scene = chair_scene();
        save_asset(&existing, &scene, &[0, 1], options("Custom", "General", "My Chair")).unwrap();
        assert_eq!(seed_examples_from(&existing, &bundled).unwrap(), 0);
        assert!(find_asset(&existing, "My Chair").is_ok());
        assert!(find_asset(&existing, "Oak Barrel").is_err());

        let _ = fs::remove_dir_all(&fresh);
        let _ = fs::remove_dir_all(&existing);
    }

    #[test]
    fn sync_copies_reloads_updated_asset_preserving_placement_and_ids() {
        let root = temp_root("sync_preserve");
        let original = chair_scene();
        let saved = save_asset(&root, &original, &[0, 1], options("Furniture", "Seating", "Chair")).unwrap();
        let asset_v1 = load_asset(&saved).unwrap();

        let mut scene = Scene::empty();
        let copy1 = insert_asset(&mut scene, &asset_v1, Vec3::new(1.0, 0.0, 2.0), 90.0, 1.0);
        let copy2 = insert_asset(&mut scene, &asset_v1, Vec3::new(-3.0, 0.5, 1.0), 180.0, 1.5);
        let copy1_seat_id = scene.objects[copy1[0]].id;
        let copy1_back_id = scene.objects[copy1[1]].id;
        let copy2_seat_id = scene.objects[copy2[0]].id;
        let copy2_back_id = scene.objects[copy2[1]].id;

        let base_of = |s: &Scene, idxs: &[usize]| {
            let parts: Vec<SceneObject> = idxs.iter().map(|&i| s.objects[i].clone()).collect();
            let (min, max) = bounds_of(&parts).unwrap();
            Vec3::new((min.x + max.x) * 0.5, min.y, (min.z + max.z) * 0.5)
        };
        let copy1_base = base_of(&scene, &copy1);
        let copy2_base = base_of(&scene, &copy2);
        let copy1_link = scene.objects[copy1[0]].library.clone().unwrap();
        let copy2_link = scene.objects[copy2[0]].library.clone().unwrap();
        let copy1_turn = turn_of(&scene, &copy1_link);
        let copy2_turn = turn_of(&scene, &copy2_link);

        // Update the library asset: recolor parts and add an Armrest.
        let mut updated_scene = chair_scene();
        updated_scene.objects[0].color = [0.2, 0.6, 0.9];
        updated_scene.objects[1].color = [0.2, 0.6, 0.9];
        let arm = updated_scene.add_mesh_object("Armrest", crate::mesh::Mesh::cube(0.1), [0.9, 0.8, 0.2]);
        updated_scene.objects[arm].transform.translation = Vec3::new(0.25, 0.55, 0.0);
        let mut opts = options("Furniture", "Seating", "Chair");
        opts.overwrite = true;
        save_asset(&root, &updated_scene, &[0, 1, arm], opts).unwrap();

        let report = sync_copies(&root, &mut scene, None, false).unwrap();
        assert_eq!(report.copies_checked, 2);
        assert_eq!(report.copies_updated, 2);
        assert_eq!(report.copies_unchanged, 0);
        assert!(report.assets_missing.is_empty());
        assert_eq!(scene.objects.len(), 6);

        let group_indices = |s: &Scene, prefix: &str| -> Vec<usize> {
            s.objects
                .iter()
                .enumerate()
                .filter(|(_, o)| o.name.starts_with(prefix))
                .map(|(i, _)| i)
                .collect()
        };
        let g1 = group_indices(&scene, "Chair/");
        let g2 = group_indices(&scene, "Chair 2/");
        assert_eq!(g1.len(), 3);
        assert_eq!(g2.len(), 3);

        // Matching part IDs are preserved across sync.
        let ids1: HashSet<u64> = g1.iter().map(|&i| scene.objects[i].id).collect();
        let ids2: HashSet<u64> = g2.iter().map(|&i| scene.objects[i].id).collect();
        assert!(ids1.contains(&copy1_seat_id) && ids1.contains(&copy1_back_id));
        assert!(ids2.contains(&copy2_seat_id) && ids2.contains(&copy2_back_id));

        // Base positions, yaw rotations, scales and updated colours are preserved.
        assert!((base_of(&scene, &g1) - copy1_base).length() < 1e-3);
        assert!((base_of(&scene, &g2) - copy2_base).length() < 1e-3);
        let g1_link = scene.objects[g1[0]].library.clone().unwrap();
        let g2_link = scene.objects[g2[0]].library.clone().unwrap();
        assert!(turn_of(&scene, &g1_link).dot(copy1_turn).abs() > 1.0 - 1e-4);
        assert!(turn_of(&scene, &g2_link).dot(copy2_turn).abs() > 1.0 - 1e-4);
        assert!((scale_of(&scene, &g1_link) - 1.0).abs() < 1e-3);
        assert!((scale_of(&scene, &g2_link) - 1.5).abs() < 1e-3);
        assert!(g1.iter().any(|&i| scene.objects[i].name == "Chair/Armrest"));
        assert!(g2.iter().any(|&i| scene.objects[i].name == "Chair 2/Armrest"));
        assert_eq!(scene.objects[g1[0]].color, [0.2, 0.6, 0.9]);
        assert_eq!(scene.objects[g2[0]].color, [0.2, 0.6, 0.9]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sync_copies_is_idempotent_and_filters_by_selection_and_asset() {
        let root = temp_root("sync_filter");
        let original = chair_scene();
        let saved = save_asset(&root, &original, &[0, 1], options("Furniture", "Seating", "Chair")).unwrap();
        let asset_v1 = load_asset(&saved).unwrap();

        let mut scene = Scene::empty();
        // Empty scene returns an error.
        assert!(sync_copies(&root, &mut scene, None, false).is_err());

        let copy1 = insert_asset(&mut scene, &asset_v1, Vec3::ZERO, 0.0, 1.0);
        let _copy2 = insert_asset(&mut scene, &asset_v1, Vec3::new(3.0, 0.0, 0.0), 0.0, 1.0);

        // Already up to date -> idempotent no-op.
        let r0 = sync_copies(&root, &mut scene, None, false).unwrap();
        assert_eq!(r0.copies_checked, 2);
        assert_eq!(r0.copies_updated, 0);
        assert_eq!(r0.copies_unchanged, 2);

        // Recolor asset in library.
        let mut v2 = chair_scene();
        v2.objects[0].color = [0.9, 0.1, 0.1];
        v2.objects[1].color = [0.9, 0.1, 0.1];
        let mut opts = options("Furniture", "Seating", "Chair");
        opts.overwrite = true;
        save_asset(&root, &v2, &[0, 1], opts).unwrap();

        // Select only copy 1 and sync selected.
        scene.selected_object = Some(copy1[0]);
        let r1 = sync_copies(&root, &mut scene, None, true).unwrap();
        assert_eq!(r1.copies_checked, 1);
        assert_eq!(r1.copies_updated, 1);
        assert_eq!(
            scene.objects.iter().find(|o| o.name == "Chair/Seat").unwrap().color,
            [0.9, 0.1, 0.1]
        );
        assert_ne!(
            scene.objects.iter().find(|o| o.name == "Chair 2/Seat").unwrap().color,
            [0.9, 0.1, 0.1]
        );

        // Sync by asset name updates the remaining copy.
        let r2 = sync_copies(&root, &mut scene, Some("Chair"), false).unwrap();
        assert_eq!(r2.copies_checked, 2);
        assert_eq!(r2.copies_updated, 1);
        assert_eq!(r2.copies_unchanged, 1);
        assert_eq!(
            scene.objects.iter().find(|o| o.name == "Chair 2/Seat").unwrap().color,
            [0.9, 0.1, 0.1]
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn library_sync_copies_tool_records_single_undo_step_only_when_changed() {
        let root = temp_root("sync_undo");
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        let original = chair_scene();
        let saved = save_asset(&root, &original, &[0, 1], options("Furniture", "Seating", "Chair")).unwrap();
        let asset_v1 = load_asset(&saved).unwrap();

        let mut scene = Scene::empty();
        let copy = insert_asset(&mut scene, &asset_v1, Vec3::ZERO, 0.0, 1.0);
        let old_color = scene.objects[copy[0]].color;
        let mut history = UndoHistory::default();
        let mut ui = crate::ui::UiState::default();

        // Sync when unchanged pushes no undo entry.
        let req = IpcRequest { tool: "library_sync_copies".into(), args: json!({ "all": true }) };
        let resp = dispatch(&req, &mut scene, &mut history, &mut ui).unwrap();
        assert!(resp.ok);
        assert_eq!(resp.data["copies_updated"], 0);
        assert!(!history.can_undo());

        // Update asset and sync -> exactly one undo step, and undo restores old color.
        let mut v2 = chair_scene();
        v2.objects[0].color = [0.1, 0.8, 0.3];
        v2.objects[1].color = [0.1, 0.8, 0.3];
        let mut opts = options("Furniture", "Seating", "Chair");
        opts.overwrite = true;
        save_asset(&root, &v2, &[0, 1], opts).unwrap();

        let resp = dispatch(&req, &mut scene, &mut history, &mut ui).unwrap();
        assert!(resp.ok);
        assert_eq!(resp.data["copies_updated"], 1);
        assert_eq!(history.undo_stack.len(), 1);
        assert_eq!(scene.objects[0].color, [0.1, 0.8, 0.3]);

        assert!(history.undo(&mut scene).is_some());
        assert_eq!(scene.objects[0].color, old_color);

        let _ = fs::remove_dir_all(&root);
    }
}

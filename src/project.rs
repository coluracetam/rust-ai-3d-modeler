//! Versioned project files and crash-safe persistence shared by the GUI and agents.
use crate::{camera::OrbitCamera, scene::Scene};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Serialize, Deserialize)]
pub struct Project {
    pub format_version: u32,
    pub scene: Scene,
    pub camera: OrbitCamera,
}

/// `~/game` -> `/home/me/game`, or `C:\Users\me\game` on Windows (`~user/game` is left alone).
pub fn expand_home(path: &str) -> String {
    let path = path.trim();
    let Some(rest) = path.strip_prefix('~') else {
        return path.to_string();
    };
    let is_sep = rest.starts_with('/') || (cfg!(windows) && rest.starts_with('\\'));
    if !rest.is_empty() && !is_sep {
        return path.to_string();
    }
    match home_dir() {
        Some(home) => {
            let trimmed = if cfg!(windows) {
                rest.trim_start_matches(['/', '\\'])
            } else {
                rest.trim_start_matches('/')
            };
            if trimmed.is_empty() {
                home.to_string_lossy().into_owned()
            } else {
                home.join(trimmed).to_string_lossy().into_owned()
            }
        }
        None => path.to_string(),
    }
}

fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn absolute_path(path: &str) -> Result<String, String> {
    let expanded = expand_home(path);
    let absolute = std::path::absolute(Path::new(&expanded)).map_err(|e| e.to_string())?;
    Ok(lexical_normalize(&absolute).to_string_lossy().into_owned())
}

pub fn backup_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_os_string();
    p.push(".bak");
    p.into()
}

pub fn atomic_write(path: &Path, bytes: &[u8], backup: bool) -> Result<(), String> {
    write_atomically(path, bytes, |temp| {
        if backup && path.exists() {
            back_up(path)?;
        }
        fs::rename(temp, path)
    })
    .map_err(|e| format!("Could not save {}: {e}", path.display()))
}

/// Makes the file at `path`, which is about to be replaced, its own backup.
///
/// A second name for it costs the same however large the project is, where a copy would write all
/// of it again on every autosave. The backup is replaced in one step, so there is always a whole one.
fn back_up(path: &Path) -> io::Result<()> {
    // A link to a symlink would not hold the project itself.
    let linked = match fs::symlink_metadata(path)?.is_file() {
        true => create_temp(path, |temp| fs::hard_link(path, temp)).ok(),
        false => None,
    };
    let (temp, ready) = match linked {
        Some((temp, ())) => (temp, Ok(())),
        // Some drives (exFAT, network shares) have no hard links.
        None => {
            let (temp, mut file) = create_temp(path, |temp| fs::File::create_new(temp))?;
            let copied = fs::File::open(path)
                .and_then(|mut from| io::copy(&mut from, &mut file))
                .and_then(|_| file.sync_all());
            (temp, copied)
        }
    };
    let result = ready.and_then(|()| fs::rename(&temp, backup_path(path)));
    // Still there after an error, or when the backup already was this file.
    let _ = fs::remove_file(&temp);
    result
}

fn parent_of(path: &Path) -> &Path {
    path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

/// Creates a file with an unused temporary name next to `path`.
fn create_temp<T>(path: &Path, create: impl Fn(&Path) -> io::Result<T>) -> io::Result<(PathBuf, T)> {
    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);
    loop {
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let temp = parent_of(path).join(format!(".rust-modeler-{}-{id}.tmp", std::process::id()));
        match create(&temp) {
            Ok(created) => return Ok((temp, created)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
}

fn write_atomically(
    path: &Path,
    bytes: &[u8],
    publish: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let (temp, mut file) = create_temp(path, |temp| fs::File::create_new(temp))?;
    let write_result = (|| {
        file.write_all(bytes)?;
        file.sync_all()
    })();
    // Close the temporary file before renaming or hard-linking it (required on Windows).
    drop(file);
    let result = write_result.and_then(|()| publish(&temp));
    let _ = fs::remove_file(&temp);
    result?;
    #[cfg(unix)]
    fs::File::open(parent_of(path))?.sync_all()?;
    Ok(())
}

pub fn save(path: &Path, scene: &Scene, camera: &OrbitCamera) -> Result<(), String> {
    let project = Project {
        format_version: 1,
        scene: scene.clone(),
        camera: camera.clone(),
    };
    let data = serde_json::to_vec(&project).map_err(|e| e.to_string())?;
    atomic_write(path, &data, true)
}

fn validate_camera(camera: &OrbitCamera) -> Result<(), String> {
    if !camera.target.is_finite()
        || !camera.distance.is_finite()
        || camera.distance <= 0.0
        || !camera.yaw.is_finite()
        || !camera.pitch.is_finite()
        || !camera.aspect.is_finite()
        || camera.aspect <= 0.0
        || !(0.01..3.13).contains(&camera.fov_y_radians)
        || !camera.z_near.is_finite()
        || !camera.z_far.is_finite()
        || camera.z_near <= 0.0
        || camera.z_far <= camera.z_near
    {
        return Err("Invalid project camera".into());
    }
    Ok(())
}

fn validate_scene_cameras(scene: &Scene) -> Result<(), String> {
    if let Some(last) = &scene.last_camera {
        validate_camera(last)?;
    }
    for view in &scene.saved_views {
        validate_camera(&view.camera)?;
    }
    Ok(())
}

fn resolve_relative_paths(scene: &mut Scene, path: &Path) {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    for revision in &mut scene.revisions {
        for screenshot in &mut revision.screenshots {
            if !screenshot.is_empty() && Path::new(screenshot).is_relative() {
                *screenshot = parent.join(&*screenshot).to_string_lossy().into_owned();
            }
        }
    }
    for comment in &mut scene.comments {
        for attachment in &mut comment.attachments {
            if !attachment.is_empty() && Path::new(attachment).is_relative() {
                *attachment = parent.join(&*attachment).to_string_lossy().into_owned();
            }
        }
    }
}

pub fn load(path: &Path) -> Result<Project, String> {
    let data = fs::read(path).map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    if let Ok(mut project) = serde_json::from_slice::<Project>(&data) {
        if project.format_version != 1 {
            return Err("Unsupported project version".into());
        }
        project.scene.validate()?;
        validate_camera(&project.camera)?;
        validate_scene_cameras(&project.scene)?;
        project.scene.preview_revision = None;
        // Shared project files may reference images relative to the project directory.
        resolve_relative_paths(&mut project.scene, path);
        return Ok(project);
    }
    let mut scene: Scene =
        serde_json::from_slice(&data).map_err(|e| format!("Invalid project: {e}"))?;
    scene.validate()?;
    validate_scene_cameras(&scene)?;
    scene.preview_revision = None;
    resolve_relative_paths(&mut scene, path);
    let mut camera = scene.last_camera.clone().unwrap_or_default();
    if scene.last_camera.is_none() {
        crate::ui::frame_all(&scene, &mut camera);
    }
    Ok(Project {
        format_version: 1,
        scene,
        camera,
    })
}

pub fn autosave_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_os_string();
    p.push(".autosave");
    p.into()
}

// ---------------------------------------------------------------------------------------
// The projects folder: where projects made in the app live, so nobody has to type a path.

/// The user's home directory (`$HOME` on Unix; `%USERPROFILE%`, `%HOMEDRIVE%%HOMEPATH%`,
/// or `%HOME%` on Windows).
pub fn home_dir() -> Option<PathBuf> {
    let env = |key: &str| std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    #[cfg(windows)]
    {
        env("USERPROFILE")
            .or_else(|| match (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH")) {
                (Some(drive), Some(path)) if !drive.is_empty() && !path.is_empty() => {
                    let mut full = drive;
                    full.push(path);
                    Some(PathBuf::from(full))
                }
                _ => None,
            })
            .or_else(|| env("HOME"))
    }
    #[cfg(not(windows))]
    {
        env("HOME")
    }
}

/// App data folder: `$XDG_DATA_HOME/rust_modeler`, else `%LOCALAPPDATA%\rust_modeler` on Windows
/// or `~/.local/share/rust_modeler` on Unix.
///
/// Tests get a folder of their own, so they never touch the projects, library or unsaved work
/// of whoever runs them.
pub fn data_dir() -> PathBuf {
    if cfg!(test) {
        return std::env::temp_dir().join("rust_modeler_test_data");
    }
    let env = |key: &str| std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    #[cfg(windows)]
    let base = env("XDG_DATA_HOME")
        .or_else(|| env("LOCALAPPDATA"))
        .or_else(|| env("APPDATA"))
        .or_else(|| home_dir().map(|home| home.join("AppData").join("Local")));
    #[cfg(not(windows))]
    let base = env("XDG_DATA_HOME")
        .or_else(|| home_dir().map(|home| home.join(".local").join("share")));
    base.unwrap_or_else(|| PathBuf::from(".")).join("rust_modeler")
}

/// A folder set in the environment.
#[cfg(not(test))]
pub fn env_folder(key: &str) -> Option<PathBuf> {
    std::env::var_os(key).filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Tests share one environment and run side by side, so each sets folders for its own thread.
#[cfg(test)]
pub fn env_folder(key: &str) -> Option<PathBuf> {
    TEST_FOLDERS.with_borrow(|folders| folders.get(key).cloned())
}

#[cfg(test)]
pub fn set_test_folder(key: &'static str, folder: &Path) {
    TEST_FOLDERS.with_borrow_mut(|folders| folders.insert(key, folder.to_path_buf()));
}

#[cfg(test)]
thread_local! {
    static TEST_FOLDERS: std::cell::RefCell<std::collections::HashMap<&'static str, PathBuf>> = Default::default();
}

/// The scene being worked on, saved or not: written after every change and loaded on start.
pub fn live_scene_path() -> PathBuf {
    data_dir().join("scene.json")
}

/// Projects folder: `$RUST_MODELER_PROJECTS`, else `projects` in the app's data folder.
pub fn projects_dir() -> PathBuf {
    let dir = env_folder("RUST_MODELER_PROJECTS")
        .unwrap_or_else(|| data_dir().join("projects"));
    if dir.is_absolute() {
        dir
    } else {
        std::env::current_dir().unwrap_or_default().join(dir)
    }
}

const PROJECT_EXT: &str = ".spatial.json";
const RECENT_FILE: &str = "recent.json";

#[derive(Clone, Debug, Serialize)]
pub struct ProjectInfo {
    /// File name without `.spatial.json`.
    pub name: String,
    pub path: String,
    /// Seconds since the Unix epoch.
    pub modified: u64,
    pub size: u64,
    pub thumbnail: Option<String>,
    /// Lives in the projects folder (deleting it moves the file to the folder's trash);
    /// otherwise it is a file elsewhere that was opened or saved from the app.
    pub managed: bool,
}

/// The name of a project file without its ending.
pub fn project_name(path: &Path) -> String {
    let file = path.file_name().unwrap_or_default().to_string_lossy();
    file.strip_suffix(PROJECT_EXT).or(file.strip_suffix(".json")).unwrap_or(&file).to_string()
}

fn project_info(dir: &Path, path: &Path, managed: bool) -> Option<ProjectInfo> {
    let meta = fs::metadata(path).ok().filter(|m| m.is_file())?;
    let thumbnail = thumbnail_paths_in(dir, path).into_iter().find(|p| p.exists());
    Some(ProjectInfo {
        name: project_name(path),
        path: path.to_string_lossy().into_owned(),
        modified: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs()),
        size: meta.len(),
        thumbnail: thumbnail.map(|p| p.to_string_lossy().into_owned()),
        managed,
    })
}

fn is_managed_filename(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(PROJECT_EXT) && !n.starts_with('.'))
}

fn recent_paths(dir: &Path) -> Vec<String> {
    fs::read(dir.join(RECENT_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Every project in `dir`, plus projects elsewhere that were opened or saved from the app,
/// most recently changed first.
pub fn list_projects(dir: &Path) -> Vec<ProjectInfo> {
    let mut projects: Vec<ProjectInfo> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_managed_filename(path))
        .filter_map(|path| project_info(dir, &path, true))
        .collect();
    for path in recent_paths(dir) {
        if !projects.iter().any(|p| same_project(&p.path, &path)) {
            projects.extend(project_info(dir, Path::new(&path), false));
        }
    }
    projects.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.name.cmp(&b.name)));
    projects
}

/// Keeps a project saved or opened outside the projects folder on the Projects screen.
pub fn remember_recent(dir: &Path, path: &str) {
    let p = Path::new(path);
    let canonical = fs::canonicalize(p).ok();
    let in_dir = p.parent() == Some(dir)
        || canonical
            .as_deref()
            .and_then(Path::parent)
            .is_some_and(|parent| fs::canonicalize(dir).is_ok_and(|dir| dir == parent));
    if in_dir && is_managed_filename(p) {
        return;
    }
    let mut recent = recent_paths(dir);
    recent.retain(|p| !same_project(p, path));
    recent.insert(0, path.to_string());
    recent.truncate(30);
    if fs::create_dir_all(dir).is_ok() {
        if let Ok(bytes) = serde_json::to_vec_pretty(&recent) {
            let _ = atomic_write(&dir.join(RECENT_FILE), &bytes, false);
        }
    }
}

pub fn same_project(a: &str, b: &str) -> bool {
    a == b || fs::canonicalize(a).is_ok_and(|a| fs::canonicalize(b).is_ok_and(|b| a == b))
}

pub fn clean_project_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    let name = if name.is_empty() { "Untitled project" } else { name };
    crate::library::clean_name(name, "project")
}

/// Save a complete new project with a validated name without replacing another file.
pub fn create_project(
    dir: &Path,
    name: &str,
    scene: &Scene,
    camera: &OrbitCamera,
) -> Result<String, String> {
    let name = clean_project_name(name)?;
    fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let mut project = Project {
        format_version: 1,
        scene: scene.clone(),
        camera: camera.clone(),
    };
    for number in 1u64.. {
        let candidate = if number == 1 { name.clone() } else { format!("{name} {number}") };
        let path = dir.join(format!("{candidate}{PROJECT_EXT}"));
        if path.symlink_metadata().is_ok() {
            continue;
        }
        let text = path.to_string_lossy().into_owned();
        project.scene.project_path = Some(text.clone());
        let bytes = serde_json::to_vec(&project).map_err(|e| e.to_string())?;
        // A hard link publishes the complete file and fails if another writer claimed the name.
        // Fall back to `create_new` on filesystems (e.g. FAT32/exFAT/FUSE) without hard-link support.
        let publish = write_atomically(&path, &bytes, |temp| match fs::hard_link(temp, &path) {
            Ok(()) => Ok(()),
            Err(e) if matches!(e.kind(), io::ErrorKind::Unsupported | io::ErrorKind::PermissionDenied) => {
                let mut file = fs::File::create_new(&path)?;
                let write_res = file.write_all(&bytes).and_then(|()| file.sync_all());
                drop(file);
                if write_res.is_err() {
                    let _ = fs::remove_file(&path);
                }
                write_res
            }
            Err(e) => Err(e),
        });
        match publish {
            Ok(()) => return Ok(text),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Could not save {}: {e}", path.display())),
        }
    }
    unreachable!("project name suffixes exhausted")
}

/// The file offered for a project that has none: its title in the projects folder, with a number
/// when another project has that name.
pub fn suggested_path(title: &str) -> PathBuf {
    let name = clean_project_name(title).unwrap_or_else(|_| "Untitled project".into());
    (1u64..)
        .map(|n| if n == 1 { name.clone() } else { format!("{name} {n}") })
        .map(|name| projects_dir().join(format!("{name}{PROJECT_EXT}")))
        .find(|path| path.symlink_metadata().is_err())
        .expect("a free number")
}

fn stable_path_hash(path: &Path) -> u64 {
    let normalized = fs::canonicalize(path).unwrap_or_else(|_| {
        // The file is not there (yet). Folder links above it still count, such as /var on a Mac.
        let path = lexical_normalize(&std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()));
        let found = path.ancestors().skip(1).find_map(|above| Some((above, fs::canonicalize(above).ok()?)));
        match found {
            Some((above, real)) => real.join(path.strip_prefix(above).unwrap_or(&path)),
            None => path,
        }
    });
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in normalized.to_string_lossy().as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Where a project's preview picture is kept (one folder for all projects, so files saved
/// elsewhere do not get pictures dropped next to them).
fn thumbnail_path_in(dir: &Path, project: &Path) -> PathBuf {
    dir.join(".thumbnails").join(format!("{:016x}.png", stable_path_hash(project)))
}

/// Where a project's preview can be: under its present name, or the one older versions gave it.
/// Those stay in use until the next save draws a new picture.
fn thumbnail_paths_in(dir: &Path, project: &Path) -> [PathBuf; 2] {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    project.hash(&mut hasher);
    let old = dir.join(".thumbnails").join(format!("{:016x}.png", hasher.finish()));
    [thumbnail_path_in(dir, project), old]
}

/// Renders the project's preview from the current camera. Needs a GPU adapter; callers
/// treat failure as "no picture".
pub fn render_thumbnail(scene: &Scene, camera: &OrbitCamera, project: &Path) -> Result<(), String> {
    let [path, old] = thumbnail_paths_in(&projects_dir(), project);
    if scene.objects.iter().all(|o| !o.visible || o.mesh.faces.is_empty()) {
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(&old);
        return Err("Nothing to draw".into());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let (width, height) = (480, 360);
    let mut camera = camera.clone();
    camera.aspect = width as f32 / height as f32;
    crate::renderer::render_scene_headless_to_png(
        &camera,
        scene,
        crate::renderer::ViewportShading::StudioLit,
        false,
        false,
        width,
        height,
        &path,
    )?;
    let _ = fs::remove_file(&old);
    Ok(())
}

/// Removes a project from the Projects screen. A project in the projects folder moves to
/// its `.trash` (with its backup and autosave); a file elsewhere is only forgotten.
pub fn delete_project(dir: &Path, info: &ProjectInfo) -> Result<(), String> {
    let path = Path::new(&info.path);
    if !info.managed {
        let mut recent = recent_paths(dir);
        recent.retain(|p| !same_project(p, &info.path));
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec_pretty(&recent).map_err(|e| e.to_string())?;
        return atomic_write(&dir.join(RECENT_FILE), &bytes, false);
    }
    let trash = dir.join(".trash");
    fs::create_dir_all(&trash).map_err(|e| e.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let file = path.file_name().ok_or("Not a project file")?.to_string_lossy().into_owned();
    // Named after the file, so looked up while it is still there.
    let thumbnails = thumbnail_paths_in(dir, path);
    // The project file goes last so a failure part-way never hides a project that still exists.
    let autosave = autosave_path(path);
    for source in [backup_path(&autosave), autosave, backup_path(path), path.to_path_buf()] {
        if source.exists() {
            let suffix = source.to_string_lossy()[info.path.len()..].to_string();
            fs::rename(&source, trash.join(format!("{stamp} {file}{suffix}")))
                .map_err(|e| format!("Could not move {}: {e}", source.display()))?;
        }
    }
    for thumbnail in thumbnails {
        let _ = fs::remove_file(thumbnail);
    }
    Ok(())
}

/// Saves a project that has no file yet to a new one in the projects folder, named after its title.
pub fn create_file(scene: &mut Scene, camera: &OrbitCamera) -> Result<String, String> {
    // Older projects can have titles that aren't valid filenames.
    let name = clean_project_name(&scene.project_name).unwrap_or_else(|_| "Untitled project".into());
    let path = create_project(&projects_dir(), &name, scene, camera)?;
    scene.project_path = Some(path.clone());
    Ok(path)
}

/// Moves a file that `create_file` made to the trash, when the batch that did it is undone.
pub fn take_back_file(path: &str) {
    let dir = projects_dir();
    if let Some(info) = project_info(&dir, Path::new(path), true) {
        let _ = delete_project(&dir, &info);
    }
}

/// Saves the project being left so switching never loses work: to its own file, or, when it
/// has content but was never saved, to a new file in the projects folder. Returns that file.
/// One that is not in the library yet is added there; only Save replaces what is there.
pub fn save_before_switching(scene: &mut Scene, camera: &OrbitCamera, thumbnail: bool) -> Result<Option<String>, String> {
    if let Ok(kept) = crate::library::keep_project(&crate::library::root(), scene, crate::library::Keep::Leave)
        && let Some(info) = kept.without_picture()
    {
        let _ = crate::library::render_project_thumbnail(info, scene);
    }
    let text = match &scene.project_path {
        Some(path) => {
            save(Path::new(path), scene, camera)?;
            path.clone()
        }
        None if scene.is_blank() => return Ok(None),
        None => create_file(scene, camera)?,
    };
    scene.project_path = Some(text.clone());
    remember_recent(&projects_dir(), &text);
    if thumbnail {
        let _ = render_thumbnail(scene, camera, Path::new(&text));
    }
    Ok(Some(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;

    #[test]
    fn a_first_start_leaves_no_project_behind() {
        let dir = std::env::temp_dir().join(format!("rust_modeler_first_start_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        set_test_folder("RUST_MODELER_PROJECTS", &dir);
        set_test_folder("RUST_MODELER_LIBRARY", &dir.join("library"));
        // What the window starts with when there is no last scene.
        let mut scene = Scene::empty();
        assert!(scene.is_blank());
        assert_eq!(save_before_switching(&mut scene, &OrbitCamera::default(), false), Ok(None));
        assert!(list_projects(&dir).is_empty());
        // A comment alone is worth keeping.
        scene.add_general_comment("Build a harbour");
        assert!(!scene.is_blank());
        assert!(save_before_switching(&mut scene, &OrbitCamera::default(), false).unwrap().is_some());
        assert_eq!(list_projects(&dir).len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_new_project_can_be_saved_without_naming_a_file() {
        use crate::ipc::{IpcRequest, execute_ipc_command};
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("rust_modeler_first_save_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        set_test_folder("RUST_MODELER_PROJECTS", &dir);
        set_test_folder("RUST_MODELER_LIBRARY", &dir.join("library"));
        let save = |scene: &mut Scene, args: serde_json::Value| {
            let request = IpcRequest { tool: "save_project".into(), args };
            let (mut camera, mut history) = (OrbitCamera::default(), crate::history::UndoHistory::default());
            let (ui, shading) = (&mut crate::ui::UiState::default(), &mut crate::renderer::ViewportShading::StudioLit);
            execute_ipc_command(&request, scene, &mut camera, &mut history, ui, shading, &mut false, &mut true)
        };
        let castle = || {
            let mut scene = Scene::empty();
            scene.project_name = "Castle".into();
            scene.add_mesh_object("Gate", Mesh::cube(1.0), [0.5; 3]);
            scene
        };

        // It goes to the projects folder, which does not exist yet, under its own name.
        let mut first = castle();
        let saved = save(&mut first, json!({}));
        let path = dir.join("Castle.spatial.json");
        assert!(saved.ok, "{}", saved.message);
        assert_eq!((saved.data["path"].as_str(), first.project_path.as_deref()), (path.to_str(), path.to_str()));
        assert_eq!(load(&path).unwrap().scene.objects.len(), 1);

        // From then on that is its file.
        first.add_mesh_object("Wall", Mesh::cube(1.0), [0.5; 3]);
        assert_eq!(save(&mut first, json!({})).data["path"].as_str(), path.to_str());
        assert_eq!(load(&path).unwrap().scene.objects.len(), 2);

        // Another project with the same name does not replace it.
        let mut second = castle();
        assert_eq!(save(&mut second, json!({})).data["path"].as_str(), dir.join("Castle 2.spatial.json").to_str());
        assert_eq!(load(&path).unwrap().scene.objects.len(), 2);

        // A file that cannot be written leaves the project where it was, and an empty name is refused.
        assert!(!save(&mut first, json!({ "path": dir.join("missing/Castle.spatial.json") })).ok);
        assert_eq!(first.project_path.as_deref(), path.to_str());
        assert!(!save(&mut first, json!({ "path": " " })).ok);
        assert_eq!(list_projects(&dir).len(), 2);

        // A batch that is undone leaves no file behind, so the next try gets the plain name. A file the
        // project already had stays.
        let batch = |scene: &mut Scene, part: &str| {
            let commands = json!({"commands": [{"tool": "save_project"}, {"tool": "set_material", "args": {"name": part, "roughness": 0.3}}]});
            let request = IpcRequest { tool: "batch".into(), args: commands };
            let (mut camera, mut history) = (OrbitCamera::default(), crate::history::UndoHistory::default());
            let (ui, shading) = (&mut crate::ui::UiState::default(), &mut crate::renderer::ViewportShading::StudioLit);
            execute_ipc_command(&request, scene, &mut camera, &mut history, ui, shading, &mut false, &mut true)
        };
        let mut harbour = castle();
        harbour.project_name = "Harbour".into();
        let path = dir.join("Harbour.spatial.json");
        assert!(!batch(&mut harbour, "Nobody").ok);
        assert!(harbour.project_path.is_none() && !path.exists());
        assert_eq!((list_projects(&dir).len(), fs::read_dir(dir.join(".trash")).unwrap().count()), (2, 1));
        assert!(batch(&mut harbour, "Gate").ok);
        assert_eq!(harbour.project_path.as_deref(), path.to_str());
        assert!(!batch(&mut harbour, "Nobody").ok);
        assert!(path.exists() && harbour.project_path.as_deref() == path.to_str());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The GUI's new / switch flow: every project gets a file, and the one being left is saved.
    #[test]
    fn switching_projects_saves_the_one_being_left() {
        use crate::ipc::{IpcRequest, execute_ipc_command};
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("rust_modeler_switch_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        crate::project::set_test_folder("RUST_MODELER_PROJECTS", &dir);
        let library = dir.join("library");
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &library);

        let mut scene = Scene::empty();
        scene.project_name = "Castle".into();
        scene.add_mesh_object("Tower/Wall", Mesh::cube(1.0), [0.5; 3]);
        scene.add_mesh_object("Tower/Roof", Mesh::cube(1.0), [0.5; 3]);
        scene.add_mesh_object("Gate", Mesh::cube(1.0), [0.5; 3]);
        let mut camera = OrbitCamera::default();
        let mut history = crate::history::UndoHistory::default();
        let mut ui = crate::ui::UiState::default();
        let mut run = |scene: &mut Scene, tool: &str, args: serde_json::Value| {
            execute_ipc_command(
                &IpcRequest { tool: tool.into(), args },
                scene,
                &mut camera,
                &mut history,
                &mut ui,
                &mut crate::renderer::ViewportShading::StudioLit,
                &mut false,
                &mut true,
            )
        };

        // Deleting a group is one undo step.
        assert!(!run(&mut scene, "delete_object", json!({ "object_ids": [] })).ok);
        assert!(!run(&mut scene, "delete_object", json!({ "group": 42 })).ok);
        assert_eq!(scene.objects.len(), 3);
        let deleted = run(&mut scene, "delete_object", json!({ "group": "Tower" }));
        assert!(deleted.ok && deleted.message.contains("'Tower' (2 parts)"), "{}", deleted.message);
        assert_eq!(scene.objects.len(), 1);
        assert!(run(&mut scene, "undo", json!({})).ok);
        assert_eq!(scene.objects.len(), 3);
        let ids = json!([scene.objects[0].id, scene.objects[2].id]);
        assert!(run(&mut scene, "delete_object", json!({ "object_ids": ids })).ok);
        assert_eq!(scene.objects[0].name, "Tower/Roof");

        // The never-saved Castle is kept in the projects folder when a new project starts.
        let started = run(&mut scene, "new_project", json!({ "name": "Castle", "save": true, "save_current": true }));
        assert!(started.ok, "{}", started.message);
        let castle = dir.join("Castle.spatial.json");
        let shelf = dir.join("Castle 2.spatial.json");
        assert!(castle.is_file() && shelf.is_file());
        assert_eq!(scene.project_path.as_deref(), shelf.to_str());
        assert!(scene.objects.is_empty());
        assert_eq!(load(&castle).unwrap().scene.objects[0].name, "Tower/Roof");

        // Work in the new project is saved when switching back; the same name gets a new file.
        scene.add_mesh_object("Shelf", Mesh::cube(1.0), [0.5; 3]);
        let alias = dir.join(".").join("Castle 2.spatial.json");
        let reopened = run(&mut scene, "open_project", json!({ "path": alias, "save_current": true }));
        assert_eq!(reopened.message, "That project is already open");
        assert_eq!(scene.objects[0].name, "Shelf");
        let opened = run(&mut scene, "open_project", json!({ "path": castle, "save_current": true }));
        assert!(opened.ok, "{}", opened.message);
        assert_eq!((scene.project_name.as_str(), scene.objects.len()), ("Castle", 1));
        assert_eq!(load(&shelf).unwrap().scene.objects.len(), 1);
        let saved_asset = run(&mut scene, "library_save_asset", json!({ "name": "Castle", "section": "Props", "all": true, "thumbnail": false }));
        assert!(saved_asset.ok, "{}", saved_asset.message);

        let missing = run(&mut scene, "new_project", json!({ "asset": "Missing", "save": true, "save_current": true }));
        assert!(!missing.ok);
        assert_eq!(scene.project_path.as_deref(), castle.to_str());
        let bad_folder = dir.join("not-a-folder");
        fs::write(&bad_folder, "keep me").unwrap();
        crate::project::set_test_folder("RUST_MODELER_PROJECTS", &bad_folder);
        let failed = run(&mut scene, "new_project", json!({ "asset": saved_asset.data["asset"], "save": true, "save_current": true }));
        assert!(!failed.ok);
        assert_eq!(scene.project_path.as_deref(), castle.to_str());
        assert_eq!(scene.objects[0].name, "Tower/Roof");
        crate::project::set_test_folder("RUST_MODELER_PROJECTS", &dir);

        let again = run(&mut scene, "new_project", json!({ "asset": saved_asset.data["asset"], "save": true, "save_current": true }));
        assert!(again.ok, "{}", again.message);
        let asset_project = again.data["project_path"].as_str().unwrap();
        assert!(asset_project.ends_with("Castle 3.spatial.json"));
        assert_eq!(scene.objects[0].name, "Castle");
        assert_eq!(load(Path::new(asset_project)).unwrap().scene.objects[0].name, "Castle");

        let listed = run(&mut scene, "list_projects", json!({}));
        assert_eq!(listed.data["projects"].as_array().unwrap().len(), 3);
        assert_eq!(listed.data["current_project_path"], again.data["project_path"]);
        // Without the GUI's flags the tools behave as before: unsaved, nothing written.
        let plain = run(&mut scene, "new_project", json!({ "name": "Scratch" }));
        assert!(plain.ok && scene.project_path.is_none());
        assert_eq!(list_projects(&dir).len(), 3);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn projects_folder_lists_names_and_trashes() {
        let dir = std::env::temp_dir().join(format!("rust_modeler_projects_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert!(list_projects(&dir).is_empty());

        let mut scene = Scene::empty();
        scene.add_mesh_object("Tower", Mesh::cube(1.0), [0.5; 3]);
        let camera = OrbitCamera::default();
        let first = PathBuf::from(create_project(&dir, "Castle", &scene, &camera).unwrap());
        assert!(first.ends_with("Castle.spatial.json"));
        save(&first, &scene, &camera).unwrap(); // writes the .bak
        let autosave = autosave_path(&first);
        save(&autosave, &scene, &camera).unwrap();
        save(&autosave, &scene, &camera).unwrap(); // writes the .autosave.bak
        assert!(clean_project_name("../escape").is_err());
        assert_eq!(clean_project_name("  ").unwrap(), "Untitled project");

        // A project saved elsewhere shows up once it is remembered, and is only forgotten.
        let outside = std::env::temp_dir().join(format!("rust_modeler_outside_{}.spatial.json", std::process::id()));
        save(&outside, &scene, &camera).unwrap();
        remember_recent(&dir, &outside.to_string_lossy());
        remember_recent(&dir, &first.to_string_lossy());
        let listed = list_projects(&dir);
        assert_eq!(listed.len(), 2);
        let castle = listed.iter().find(|p| p.name == "Castle").unwrap();
        assert!(castle.managed);
        let other = listed.iter().find(|p| !p.managed).unwrap();
        delete_project(&dir, other).unwrap();
        assert!(outside.exists());
        delete_project(&dir, castle).unwrap();
        assert!(!first.exists() && list_projects(&dir).is_empty());
        assert!(!backup_path(&autosave).exists());
        assert_eq!(fs::read_dir(dir.join(".trash")).unwrap().count(), 4);
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_file(&outside);
        let _ = fs::remove_file(backup_path(&outside));
    }

    #[test]
    fn concurrent_creates_preserve_both_projects() {
        let dir = std::env::temp_dir().join(format!("rust_modeler_create_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let create = |title: &str| {
            let mut scene = Scene::empty();
            scene.project_name = title.into();
            create_project(&dir, "Shared", &scene, &OrbitCamera::default()).unwrap()
        };
        let (first, second) = std::thread::scope(|scope| {
            let first = scope.spawn(|| create("First"));
            let second = scope.spawn(|| create("Second"));
            (first.join().unwrap(), second.join().unwrap())
        });
        assert_ne!(first, second);
        assert_eq!(load(Path::new(&first)).unwrap().scene.project_name, "First");
        assert_eq!(load(Path::new(&second)).unwrap().scene.project_name, "Second");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_project_in_a_linked_folder_has_one_picture() {
        let dir = std::env::temp_dir().join(format!("rust_modeler_proj_link_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("real")).unwrap();
        std::os::unix::fs::symlink(dir.join("real"), dir.join("link")).unwrap();
        let picture = |path: &str| thumbnail_path_in(&dir, &dir.join(path));
        // Before the file is there, through a folder that is missing, and after it was saved.
        let before = picture("link/chair.spatial.json");
        assert_eq!(before, picture("real/chair.spatial.json"));
        assert_eq!(before, picture("link/missing/../chair.spatial.json"));
        assert_ne!(before, picture("link/table.spatial.json"));
        fs::write(dir.join("real/chair.spatial.json"), b"{}").unwrap();
        assert_eq!(before, picture("link/chair.spatial.json"));
        assert_eq!(before, picture("link/missing/../chair.spatial.json"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn expand_home_and_load_validate_attachments_and_camera() {
        if let Some(home) = home_dir() {
            assert_eq!(Path::new(&expand_home("~")), home);
            assert_eq!(Path::new(&expand_home(" ~/models/chair.glb ")), home.join("models/chair.glb"));
            assert_eq!(expand_home("~other/file"), "~other/file");
        }
        let dir = std::env::temp_dir().join(format!("rust_modeler_proj_edge_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shared.spatial.json");

        // Relative comment attachments resolve against the project directory.
        let mut scene = Scene::empty();
        scene.add_general_comment("Reference").attachments = vec!["refs/sketch.png".into()];
        scene.comments[0].attachments = vec!["refs/sketch.png".into()];
        save(&path, &scene, &OrbitCamera::default()).unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(
            loaded.scene.comments[0].attachments[0],
            dir.join("refs/sketch.png").to_string_lossy()
        );

        // Invalid camera aspect is rejected.
        let bad_cam = OrbitCamera { aspect: 0.0, ..OrbitCamera::default() };
        save(&path, &scene, &bad_cam).unwrap();
        assert!(load(&path).is_err());

        // Legacy bare-Scene files clear preview_revision, resolve relative attachments, and validate cameras.
        let mut legacy = Scene::empty();
        legacy.preview_revision = Some((1, true));
        legacy.add_general_comment("Legacy ref");
        legacy.comments[0].attachments = vec!["refs/old.png".into(), "".into()];
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        let loaded_legacy = load(&path).unwrap();
        assert!(loaded_legacy.scene.preview_revision.is_none());
        assert_eq!(
            loaded_legacy.scene.comments[0].attachments[0],
            dir.join("refs/old.png").to_string_lossy()
        );
        assert_eq!(loaded_legacy.scene.comments[0].attachments[1], "");

        // Invalid saved_views or legacy last_camera are rejected.
        legacy.last_camera = Some(OrbitCamera { distance: -1.0, ..OrbitCamera::default() });
        fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert!(load(&path).is_err());
        legacy.last_camera = None;
        legacy.saved_views.push(crate::scene::SavedView {
            name: "Broken".into(),
            camera: OrbitCamera { fov_y_radians: 9.0, ..OrbitCamera::default() },
        });
        save(&path, &legacy, &OrbitCamera::default()).unwrap();
        assert!(load(&path).is_err());

        // create_project rejects path traversal directly, and thumbnail_path_in normalizes `..`.
        assert!(create_project(&dir, "../escape", &Scene::empty(), &OrbitCamera::default()).is_err());
        let dotted = dir.join("sub").join("..").join("shared.spatial.json");
        assert_eq!(thumbnail_path_in(&dir, &path), thumbnail_path_in(&dir, &dotted));

        // Plain .json files saved inside projects_dir are remembered in recent.json and listed.
        let plain_json = dir.join("plain.json");
        save(&plain_json, &Scene::empty(), &OrbitCamera::default()).unwrap();
        remember_recent(&dir, &plain_json.to_string_lossy());
        assert!(list_projects(&dir).iter().any(|p| p.name == "plain"));

        // Rendering a thumbnail for an empty scene removes any stale thumbnail.
        crate::project::set_test_folder("RUST_MODELER_PROJECTS", &dir);
        let stale = thumbnail_path_in(&dir, &path);
        fs::create_dir_all(stale.parent().unwrap()).unwrap();
        fs::write(&stale, b"stale").unwrap();
        assert!(render_thumbnail(&Scene::empty(), &OrbitCamera::default(), &path).is_err());
        assert!(!stale.exists());

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_backup_is_the_file_before_the_save_without_copying_it() {
        let dir = std::env::temp_dir().join(format!("rust_modeler_backup_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.spatial.json");
        let bak = backup_path(&path);
        let read = |p: &Path| fs::read_to_string(p).unwrap();
        atomic_write(&path, b"one", true).unwrap();
        assert!(!bak.exists());
        for (now, before) in [("two", "one"), ("three", "two")] {
            #[cfg(unix)]
            let old = std::os::unix::fs::MetadataExt::ino(&fs::metadata(&path).unwrap());
            atomic_write(&path, now.as_bytes(), true).unwrap();
            assert_eq!((read(&path).as_str(), read(&bak).as_str()), (now, before));
            // Copying a large project on every autosave would double what is written to the disk.
            #[cfg(unix)]
            assert_eq!(std::os::unix::fs::MetadataExt::ino(&fs::metadata(&bak).unwrap()), old);
        }

        // Stopped between the two steps of a save, both names stand for the same file.
        fs::remove_file(&bak).unwrap();
        fs::hard_link(&path, &bak).unwrap();
        atomic_write(&path, b"four", true).unwrap();
        assert_eq!((read(&path).as_str(), read(&bak).as_str()), ("four", "three"));

        // Where the file cannot be linked it is copied: here the backup must not be a symlink too.
        #[cfg(unix)]
        {
            let link = dir.join("link.spatial.json");
            std::os::unix::fs::symlink(&path, &link).unwrap();
            atomic_write(&link, b"five", true).unwrap();
            assert!(fs::symlink_metadata(backup_path(&link)).unwrap().is_file());
            assert_eq!((read(&link).as_str(), read(&backup_path(&link)).as_str()), ("five", "four"));
            assert_eq!(read(&path), "four");
        }
        let left: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(!left.iter().any(|n| n.to_string_lossy().ends_with(".tmp")), "{left:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn previews_named_by_older_versions_are_still_shown() {
        use std::hash::{Hash, Hasher};
        let dir = std::env::temp_dir().join(format!("rust_modeler_old_previews_{}", std::process::id()));
        fs::create_dir_all(dir.join(".thumbnails")).unwrap();
        let path = dir.join("Desk.spatial.json");
        save(&path, &Scene::empty(), &OrbitCamera::default()).unwrap();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        path.hash(&mut hasher);
        let old = dir.join(".thumbnails").join(format!("{:016x}.png", hasher.finish()));
        let shown = || list_projects(&dir)[0].thumbnail.clone().map(PathBuf::from);
        assert_eq!(shown(), None);
        fs::write(&old, b"old").unwrap();
        assert_eq!(shown(), Some(old.clone()));

        // A new picture takes its place, and deleting the project leaves neither.
        let new = thumbnail_path_in(&dir, &path);
        fs::write(&new, b"new").unwrap();
        assert_eq!(shown(), Some(new.clone()));
        delete_project(&dir, &list_projects(&dir)[0]).unwrap();
        assert!(!old.exists() && !new.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}

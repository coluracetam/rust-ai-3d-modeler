//! Keeps the manual in `docs/` true: the page of agent tools is written from the tool list, and
//! the names of buttons, commands and tools on the other pages have to exist in the app.
//!
//! After changing a tool, write its page again:
//! `UPDATE_GUIDE=1 cargo test --locked guide`
use serde_json::Value;
use std::collections::HashSet;
use std::fmt::Write;

const REPOSITORY: &str = "https://github.com/coluracetam/rust-ai-3d-modeler";

/// Every tool, in the order of the page.
const GROUPS: &[(&str, &str, &[&str])] = &[
    ("Comments", "How an agent gets your comments and answers them.", &[
        "wait_for_feedback", "get_comments", "select_comment_region", "report_progress", "update_comment",
        "resolve_comment", "reattach_comment", "send_comments", "delete_comment",
    ]),
    ("Revisions", "Work that you compare and decide about in one go.", &[
        "begin_revision", "finish_revision", "get_revisions", "preview_revision", "accept_revision",
        "request_changes", "revert_revision", "cancel_revision",
    ]),
    ("Look and check", "None of these change the model.", &[
        "get_scene_info", "capture_views", "capture_viewport", "capture_studio", "set_camera_and_viewport",
        "query_geometry", "measure", "check_mesh",
    ]),
    ("Make parts", "", &["add_primitive", "add_extrude", "add_lathe", "add_sweep", "add_loft", "add_sdf_mesh", "add_mesh"]),
    ("Place and copy parts", "", &[
        "transform_object", "align_object", "duplicate_object", "mirror_object", "array_object",
        "scatter_object", "set_parent", "set_pivot", "instantiate_object", "make_unique", "delete_object", "clear_scene",
    ]),
    ("Change a shape", "", &["edit_mesh", "boolean", "deform_object", "join_objects", "separate_object", "sculpt_stroke", "voxel_brush", "voxel_remesh"]),
    ("Change how a part is made", "Make parts with a script, and change parts that remember how they were made. They do until their mesh is edited.", &[
        "run_geometry_script", "update_part_recipe", "set_modifiers", "add_modifier", "remove_modifier", "apply_modifiers",
    ]),
    ("Colour and texture", "", &["set_material", "paint_faces", "set_texture"]),
    ("Select", "", &["select_object", "select_faces", "clear_selection"]),
    ("Projects and files", "", &[
        "new_project", "open_project", "save_project", "list_projects", "import_model", "export_model",
    ]),
    ("Asset library", "", &[
        "library_list", "library_show", "library_save_asset", "library_insert_asset", "library_export",
        "library_create_section", "library_move_asset", "library_delete_asset", "library_delete_section",
        "library_edit_collection", "library_delete_collection",
    ]),
    ("The app itself", "", &["launch_gui_window", "batch", "undo", "redo", "cancel_operation"]),
];

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Escaped, with `names` in the type for code.
fn prose(text: &str) -> String {
    escape(text).split('`').enumerate().map(|(i, s)| if i % 2 == 1 { format!("<code>{s}</code>") } else { s.into() }).collect()
}

/// What an argument takes, in words.
fn takes(schema: &Value) -> String {
    if let Some(choices) = schema["enum"].as_array() {
        let choices: Vec<_> = choices
            .iter()
            .map(|c| format!("<code>{}</code>", escape(&c.as_str().map_or_else(|| c.to_string(), String::from))))
            .collect();
        return choices.join(", ");
    }
    let limit = |key: &str| schema[key].as_f64();
    let mut text = match schema["type"].as_str().unwrap_or_default() {
        "integer" => "whole number".to_string(),
        "number" => "number".into(),
        "string" => "text".into(),
        "boolean" => "true or false".into(),
        "array" => {
            let items = match schema["items"]["type"].as_str().unwrap_or_default() {
                "integer" => "whole numbers",
                "number" => "numbers",
                "string" => "texts",
                "array" => "points",
                _ => "items",
            };
            match schema["minItems"].as_u64().filter(|n| Some(*n) == schema["maxItems"].as_u64()) {
                Some(n) => format!("{n} {items}"),
                None => format!("list of {items}"),
            }
        }
        "object" => "group of values".into(),
        other => panic!("say in words what “{other}” takes"),
    };
    match (limit("minimum"), limit("maximum"), limit("exclusiveMinimum")) {
        (Some(low), Some(high), _) => write!(text, " from {low} to {high}").unwrap(),
        (Some(low), None, _) => write!(text, ", at least {low}").unwrap(),
        (None, Some(high), _) => write!(text, ", at most {high}").unwrap(),
        (None, None, Some(low)) => write!(text, " above {low}").unwrap(),
        _ => {}
    }
    text
}

/// What the arguments mean that the tool list only names, because an agent understands them.
fn meaning(tool: &str, argument: &str) -> &'static str {
    match (tool, argument) {
        ("update_comment", "author") => "Who writes, <code>Agent</code> if left out. <code>You</code> stands for the user.",
        ("update_comment", "reply") => "What to write in the conversation.",
        ("update_comment", "status") => "Where the comment stands. A comment in a revision that waits for you changes with the revision instead.",
        ("begin_revision", "label") => "The title you see in the window.",
        ("finish_revision", "summary") => "What changed, in words for you.",
        ("finish_revision", "screenshots") => "Paths of pictures that show the result.",
        ("preview_revision", "before") => "Show the model before the revision (the default) or after it.",
        ("preview_revision", "live") => "Go back to the scene as it is.",
        ("capture_views", "cell_width" | "cell_height") => "Size of one picture in pixels. Usually 640 by 480.",
        ("capture_views", "orthographic") => "Without perspective. Off by default.",
        ("capture_views", "views") => "Up to nine views.",
        ("capture_views", "show_grid") => "With the floor grid. As in the window if left out.",
        ("capture_views" | "capture_studio", "path") => "The PNG file to write. A temporary file if left out.",
        ("capture_studio", "compare_revision") => "The number of a revision to show before and after.",
        ("capture_studio", "width") => "In pixels, from 1100 to 2560. Usually 1440.",
        ("capture_studio", "height") => "In pixels, from 700 to 1600. Usually 960.",
        ("capture_studio", "tab") => "0 shows the comments, 1 the revisions.",
        ("query_geometry", "scope") => "What to list. The selected faces if there are any, else the whole part.",
        ("measure", "other_object_id") => "The part to measure to, by its number.",
        ("add_extrude", "height") => "How tall it is, 1 by default.",
        ("add_extrude", "profile") => "The outline seen from above, as pairs of X and Z.",
        ("add_extrude", "top_scale") => "Size of the top compared with the bottom, 1 by default.",
        ("add_extrude", "twist_deg") => "How far the top is turned against the bottom.",
        ("add_extrude" | "add_sweep" | "add_loft", "cap") => "Close the ends. On by default.",
        ("add_extrude" | "add_loft" | "add_mesh" | "add_sdf_mesh", "scale") => "Stretch along X, Y and Z, 1 by default.",
        ("add_lathe", "segments") => "Steps around the axis, 32 by default. More is rounder.",
        ("add_sweep", "closed") => "Join the end to the start, for a ring.",
        ("add_sweep", "end_scale") => "Size at the end compared with the start, 1 by default.",
        ("add_sweep", "profile") => "The cross-section, as pairs of numbers. For a round one, use <code>radius</code>.",
        ("add_sweep", "radius") => "Half the thickness, 0.1 by default.",
        ("add_sweep", "sides") => "Corners of the round cross-section, 12 by default.",
        ("add_sweep", "twist_deg") => "How far it turns around itself on the way.",
        ("add_loft", "sections") => "The rings from one end to the other.",
        ("add_loft", "closed") => "Join the last ring to the first.",
        ("add_mesh", "fix_winding") => "Turn a closed shape that is inside out. On by default.",
        ("add_mesh", "flat_shading") => "Show every face flat instead of rounding the light over them. On by default.",
        ("run_geometry_script", "position") => "Where to put everything the script makes.",
        ("run_geometry_script", "rotation_deg") => "How to turn everything the script makes.",
        ("run_geometry_script", "scale") => "How to stretch everything the script makes.",
        ("add_modifier", "name") => "The part, by its name. Give this or its number.",
        ("align_object", "gap") => "Space to leave, 0 by default.",
        ("align_object", "target_object_id") => "The part to line up with, by its number. Not needed for <code>ground</code>.",
        ("align_object", "x" | "y" | "z") => "What to do along this axis. Left out, it stays where it is.",
        ("mirror_object", "axis") => "The direction to reflect in, X by default.",
        ("mirror_object", "merge") => "Add the other half to the same part. On by default.",
        ("array_object", "count") => "How many there are in the end, with the first one.",
        ("array_object", "merge") => "Make one part of them all. Off by default.",
        ("array_object", "offset") => "The step from one copy to the next, 1 along X by default.",
        ("array_object", "scale") => "How much bigger each copy is than the one before, 1 by default.",
        ("scatter_object", "target_object_id") => "The part to spread them on, by its number.",
        ("scatter_object", "align_to_normal") => "Stand them up on the surface. On by default.",
        ("scatter_object", "count") => "How many, 20 by default and at most 5000.",
        ("scatter_object", "merge") => "Make one part of them all. On by default.",
        ("scatter_object", "random_yaw") => "Turn each one by chance. On by default.",
        ("scatter_object", "scale") => "Size of the copies compared with the original.",
        ("scatter_object", "scale_min" | "scale_max") => "Give both for copies of different sizes.",
        ("scatter_object", "seed") => "Another number gives another arrangement.",
        ("scatter_object", "selected_only") => "Only on the selected faces. On when some are selected.",
        ("scatter_object", "name") => "A name for the copies.",
        ("boolean", "operation") => "Join them, cut the second out of the first (the default), or keep only what they share.",
        ("boolean", "tool_object_id") => "The second part, by its number.",
        ("boolean", "keep_tool") => "Keep the second part too. Off by default.",
        ("deform_object", "mode") => "What to do with it.",
        ("deform_object", "angle_deg") => "For bend and twist, 45 by default.",
        ("deform_object", "factor") => "For taper: the size at the end, 0.5 by default.",
        ("deform_object", "toward") => "For bend: the direction it leans.",
        ("voxel_brush", "operation") => "What the brush does.",
        ("paint_faces", "blend") => "How much of the new colour, 1 for all of it.",
        ("paint_faces", "faces") => "Numbers of the faces. The selected ones if left out.",
        ("set_texture", "bold") => "Bold letters. On by default.",
        ("set_texture", "opacity") => "From 0, not visible, to 1.",
        ("select_faces", "mode") => "How to find the faces.",
        ("select_faces", "by") => "For similar: what to compare. The direction by default.",
        ("select_faces", "center" | "radius") => "For sphere: its middle and size.",
        ("select_faces", "crease_deg") => "For surface: the angle where it stops, 32 by default.",
        ("select_faces", "faces") => "For indices: the numbers of the faces.",
        ("select_faces", "from_face" | "to_face") => "For path: the first and the last face.",
        ("select_faces", "max" | "min") => "For box: two opposite corners.",
        ("select_faces", "normal") => "For normal: the direction, up by default.",
        ("select_faces", "min_dot") => "For normal: how close to that direction. 1 is exact, 0.65 the default.",
        ("select_faces", "op") => "Start over (the default), add to the selection, or take away from it.",
        ("select_faces", "seed_face") => "For connected and surface: the face to start from.",
        ("select_faces", "space") => "Whether positions count in the scene (the default) or in the part.",
        ("select_faces", "steps") => "For grow and shrink: how many rings, 1 by default.",
        ("open_project", "path") => "The project file.",
        ("open_project", "recover") => "Load the automatic copy beside that file.",
        ("save_project", "path") => "The file to write. If left out, the one it already has, or a new one in the projects folder.",
        ("save_project", "collection") => "For a project the library does not have yet: the collection or folder it goes to.",
        ("save_project", "library_asset") => "Which asset it is: one to replace, <code>new</code>, or <code>none</code> to leave the library alone.",
        ("batch", "commands") => "The calls, each with a <code>tool</code> and its <code>args</code>. At most 200.",
        ("batch", "stop_on_error") => "Take everything back when one fails. On by default.",
        (tool, "name") if tool.starts_with("add_") => "A name for the new part.",
        (_, "name") => "The part, by its name. Give this or its number.",
        (_, "object_id") => "The part, by its number.",
        (_, "comment_id") => "The number of the comment.",
        (_, "revision_id") => "The number of the revision.",
        (_, "color") => "Red, green and blue, each from 0 to 1.",
        (_, "position") => "Where it goes: X, Y and Z in metres.",
        (_, "rotation_deg") => "How far it turns around X, Y and Z, in degrees.",
        _ => panic!("say in src/guide.rs what “{argument}” of “{tool}” means"),
    }
}

fn tools_page() -> String {
    let list = crate::mcp_content::tools_with_hints();
    let tool = |name: &str| list.as_array().unwrap().iter().find(|t| t["name"] == name).unwrap_or_else(|| panic!("no tool “{name}”"));
    let mut contents = String::new();
    let mut body = String::new();
    for (title, about, names) in GROUPS {
        let id = title.to_lowercase().replace(' ', "-");
        write!(contents, "    <p>{title}</p>\n    <ul>\n").unwrap();
        write!(body, "\n<section id=\"{id}\">\n<h2>{title}</h2>\n").unwrap();
        if !about.is_empty() {
            writeln!(body, "<p>{about}</p>").unwrap();
        }
        for name in *names {
            let tool = tool(name);
            writeln!(contents, "      <li><a href=\"#{name}\">{name}</a></li>").unwrap();
            writeln!(body, "<h3 id=\"{name}\"><code>{name}</code></h3>").unwrap();
            writeln!(body, "<p>{}</p>", prose(tool["description"].as_str().unwrap())).unwrap();
            if tool["annotations"]["destructiveHint"] == true {
                writeln!(body, "<p><b>Undo does not bring this back.</b></p>").unwrap();
            }
            let schema = &tool["inputSchema"];
            let Some(arguments) = schema["properties"].as_object().filter(|a| !a.is_empty()) else {
                continue;
            };
            let needed = |a: &str| schema["required"].as_array().is_some_and(|r| r.iter().any(|x| x == a));
            let mut arguments: Vec<_> = arguments.iter().collect();
            arguments.sort_by_key(|(a, _)| !needed(a));
            body.push_str("<div class=\"wide\"><table class=\"arguments\">\n<thead><tr><th>Argument</th><th>Takes</th><th>Meaning</th></tr></thead>\n<tbody>\n");
            for (argument, schema) in arguments {
                let meaning = schema["description"].as_str().map_or_else(|| meaning(name, argument).to_string(), prose);
                let mark = if needed(argument) { " <b>needed</b>" } else { "" };
                writeln!(body, "<tr><td><code>{argument}</code>{mark}</td><td>{}</td><td>{}</td></tr>", takes(schema), meaning).unwrap();
            }
            body.push_str("</tbody></table></div>\n");
        }
        contents.push_str("    </ul>\n");
        body.push_str("</section>\n");
    }
    let count: usize = GROUPS.iter().map(|g| g.2.len()).sum();
    format!(
        r##"<!doctype html>
<html lang="en">
<!-- Written by src/guide.rs from the app's tool list. To change it, change the tool and run: UPDATE_GUIDE=1 cargo test --locked guide -->
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Every agent tool · Anima Engine</title>
<meta name="description" content="All {count} tools that Anima Engine gives an AI agent, with everything each one accepts.">
<meta name="color-scheme" content="light dark">
<link rel="icon" href="guide/icon.svg" type="image/svg+xml">
<link rel="preload" href="guide/fonts/FiraSans-Regular.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="guide/site.css">
<script src="guide/site.js" defer></script>
</head>
<body>
<a class="skip" href="#content">Skip to the text</a>
<header class="top">
  <a class="brand" href="./"><img src="guide/icon.svg" alt="" width="30" height="30">Anima Engine</a>
  <nav aria-label="Pages">
    <a href="./">Guide</a>
    <a href="controls.html">Every control</a>
    <a href="tools.html" aria-current="page">Agent tools</a>
    <a href="{REPOSITORY}">GitHub</a>
  </nav>
</header>
<div class="page">
<details class="toc" open>
  <summary>Contents</summary>
  <nav aria-label="Contents">
{contents}  </nav>
</details>

<main id="content">
<h1>Every agent tool</h1>
<p>These are the {count} tools the app gives your agent, in the words the agent reads. You don't need them to work with the app: say what you want, and the agent picks the tools. This page is for when you want to know what is possible, or write a script.</p>
<ul>
  <li><b>Lengths</b> are in metres, and Y points up. Angles are in degrees.</li>
  <li><b>Colours</b> are red, green and blue, each from 0 to 1.</li>
  <li><b>To pick a part,</b> tools take its number (<code>object_id</code>) or its <code>name</code>. Most use the selected part when neither is given.</li>
  <li><b>To try one yourself,</b> run it from a terminal in the project folder:</li>
</ul>
<pre><code>./target/debug/rust_modeler --cmd '{{"tool":"get_scene_info","args":{{}}}}'</code></pre>
{body}</main>
</div>
<footer>
  <p>Something missing or wrong? <a href="{REPOSITORY}/issues">Tell us on GitHub</a>.</p>
</footer>
</body>
</html>
"##
    )
}

fn page(name: &str) -> String {
    std::fs::read_to_string(format!("{}/docs/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap_or_else(|e| panic!("docs/{name}: {e}"))
}

/// The pieces of `text` between two marks.
fn between<'a>(text: &'a str, open: &'a str, close: &'a str) -> impl Iterator<Item = &'a str> {
    text.split(open).skip(1).filter_map(move |rest| rest.split_once(close).map(|r| r.0))
}

#[test]
fn guide_lists_every_tool() {
    let listed: Vec<&str> = GROUPS.iter().flat_map(|g| g.2).copied().collect();
    let tools = crate::mcp::mcp_tool_definitions();
    for tool in tools.as_array().unwrap() {
        let name = tool["name"].as_str().unwrap();
        assert_eq!(listed.iter().filter(|n| **n == name).count(), 1, "put the tool “{name}” in one group in src/guide.rs");
    }
    let page_now = tools_page();
    if std::env::var_os("UPDATE_GUIDE").is_some() {
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/tools.html"), &page_now).unwrap();
    }
    assert!(page("tools.html") == page_now, "docs/tools.html is out of date, run: UPDATE_GUIDE=1 cargo test --locked guide");
}

#[test]
fn guide_names_buttons_and_commands_as_the_app_does() {
    let app = [
        include_str!("ui.rs"),
        include_str!("ui/theme.rs"),
        include_str!("ui/scene_panel.rs"),
        include_str!("ui/library_view.rs"),
        include_str!("ui/projects_view.rs"),
        include_str!("ui/review.rs"),
        include_str!("ui/viewport.rs"),
        include_str!("ui/dialogs.rs"),
        include_str!("ui/feedback.rs"),
        include_str!("ui/agent.rs"),
        include_str!("gltf.rs"),
    ]
    .concat();
    let texts: Vec<&str> = app.split('"').collect();
    let controls = page("controls.html").replace("&amp;", "&");
    for name in between(&controls, "<b>", "</b>") {
        // A command with a changing part is written with dots there.
        let found = name.split(" … ").all(|part| {
            let part = part.trim_end_matches(": …");
            texts.iter().any(|t| t.contains(part))
        });
        assert!(found || name == "×", "docs/controls.html speaks of “{name}”, which is not in the app");
    }
    let commands = between(&app, "let mut commands: Vec<", "];").next().unwrap();
    let mut count = 0;
    for line in commands.lines().filter(|l| l.trim_start().starts_with("(icon::")) {
        let label = line.split('"').nth(1).unwrap();
        // "Send {} to the agent" is on the page as "Send … to the agent".
        let label = label.replace("{}", "…");
        assert!(controls.contains(&format!("<b>{label}</b>")), "docs/controls.html lacks the command “{label}”");
        count += 1;
    }
    assert!(count > 30, "found only {count} commands");
}

#[test]
fn guide_links_lead_somewhere() {
    let pages = ["index.html", "controls.html", "tools.html"];
    // Not read from the disk, where the other test may just be writing it.
    let page = |name: &str| if name == "tools.html" { tools_page() } else { page(name) };
    let ids: HashSet<String> = pages
        .iter()
        .flat_map(|p| between(&page(p), " id=\"", "\"").map(|id| format!("{p}#{id}")).collect::<Vec<_>>())
        .collect();
    for from in pages {
        let html = page(from);
        for link in ["href=\"", "src=\"", "poster=\""].iter().flat_map(|key| between(&html, key, "\"")) {
            if link.starts_with("https://") {
                continue;
            }
            let (file, id) = link.split_once('#').unwrap_or((link, ""));
            let file = match file {
                "" => from,
                "./" => "index.html",
                file => file,
            };
            assert!(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs").join(file).exists(), "{from} links to {link}");
            assert!(id.is_empty() || ids.contains(&format!("{file}#{id}")), "{from} links to {link}");
        }
    }
}

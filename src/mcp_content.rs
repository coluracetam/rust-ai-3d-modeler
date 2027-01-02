//! What MCP clients get besides the text of an answer: the pictures a capture has taken, hints
//! about which tools are harmless, and how to work with the app.
use crate::ipc::IpcResponse;
use crate::mcp::mcp_tool_definitions;
use serde_json::{Value, json};
use std::{fs, io};

/// What an agent needs to know before its first call; the details are in each tool's description.
pub const INSTRUCTIONS: &str = "Anima Engine is a 3D modelling app that you control and the user reviews. \
Units are metres and +Y is up. \
To answer the user's feedback: get_comments (or wait_for_feedback to wait for it), select_comment_region for the exact faces they mean, begin_revision with the comment_id, edit, look at the result, finish_revision with a summary. The user then accepts it or asks for changes. A comment with `library` is about the asset library: change that with the library tools, without a revision, and finish with update_comment. \
Keep listening: the user should not have to send you back to the app after every comment. Once they have asked you to work here or to listen, do not end your turn when a revision is finished, a question is asked or no comment is left. Call wait_for_feedback with the last feedback_batch, work on what it returns, and wait again, until the user tells you to stop or it says window_closed. A wait that returns woke=false is normal: call it again without a word. If your program moves the wait to the background, leave it there; it wakes you. \
The user watches the window while you work: call report_progress with a few plain words when you start on a comment and at each new step, above all before you think or write for long. \
Look at your work: capture_views and capture_viewport return the picture itself. Call clear_selection first, because selected parts glow. \
Before finishing, call check_mesh: it finds holes, flipped faces and parts that float or are too heavy for a game. \
Refer to parts by object_id, name related parts Group/Part and move, copy or colour them together with `group`, send long build sequences through batch, and look in library_list before modelling something common.";

/// Tools that change nothing at all: no scene, no project, no library and no file.
const LOOK_ONLY: &[&str] = &[
    "get_scene_info",
    "get_comments",
    "get_revisions",
    "list_projects",
    "library_list",
    "query_geometry",
    "measure",
    "check_mesh",
    "wait_for_feedback",
    "report_progress",
];
/// Tools whose effect undo does not bring back.
const NOT_UNDOABLE: &[&str] = &["delete_comment", "library_delete_asset", "library_delete_section", "library_delete_collection"];

/// The tool list with hints that let a client run harmless calls without asking the user.
pub fn tools_with_hints() -> Value {
    let mut tools = mcp_tool_definitions();
    for tool in tools.as_array_mut().into_iter().flatten() {
        let name = &tool["name"].as_str().unwrap_or_default().to_string()[..];
        let look_only = LOOK_ONLY.contains(&name);
        let destructive = NOT_UNDOABLE.contains(&name);
        if is_capture(name) {
            let about = tool["description"].as_str().unwrap_or_default();
            tool["description"] = json!(format!("{about} The result contains the picture, no need to open the file."));
        }
        tool["annotations"] = if look_only {
            json!({ "readOnlyHint": true, "openWorldHint": false })
        } else {
            json!({ "readOnlyHint": false, "destructiveHint": destructive, "openWorldHint": false })
        };
    }
    tools
}

/// An answer as text for an agent, which pays for every character it reads: on one line, with
/// numbers no longer than they have to be.
pub fn compact(mut answer: Value) -> String {
    shorten_numbers(&mut answer);
    answer.to_string()
}

/// Writes the 32-bit numbers of the scene the way they were given: 0.78, where JSON's 64 bits make
/// 0.7799999713897705 of it. Both are the same number to the app.
pub fn shorten_numbers(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(shorten_numbers),
        Value::Object(fields) => fields.values_mut().for_each(shorten_numbers),
        Value::Number(number) if number.is_f64() => {
            let wide = number.as_f64().unwrap_or_default();
            let narrow = wide as f32;
            if f64::from(narrow) == wide
                && let Some(short) = narrow.to_string().parse().ok().and_then(serde_json::Number::from_f64)
            {
                *number = short;
            }
        }
        _ => {}
    }
}

/// Longest side of a picture sent to an agent. Models shrink larger ones, so more only costs time.
const MAX_PICTURE_SIDE: u32 = 1568;
/// Pictures sent with one batch; the files of the others are still there.
const MAX_PICTURES: usize = 4;

fn is_capture(tool: &str) -> bool {
    matches!(tool, "capture_viewport" | "capture_views" | "capture_studio")
}

/// The pictures to send along with the answer to `tool`.
pub fn pictures(tool: &str, response: &IpcResponse) -> Vec<Value> {
    captured_files(tool, response).iter().filter_map(|path| picture(path)).collect()
}

/// The images a call has just written: one for a capture, the last few for a batch of them.
fn captured_files(tool: &str, response: &IpcResponse) -> Vec<String> {
    let path = |data: &Value| data["path"].as_str().map(String::from);
    if is_capture(tool) && response.ok {
        return path(&response.data).into_iter().collect();
    }
    if tool != "batch" {
        return Vec::new();
    }
    let mut files: Vec<String> = Vec::new();
    for result in response.data["results"].as_array().into_iter().flatten().rev() {
        if result["ok"] == true
            && result["undone"] != true
            && is_capture(result["tool"].as_str().unwrap_or_default())
            && let Some(file) = path(&result["data"])
            // Several captures into one file: only the last one is still in it.
            && !files.contains(&file)
            && files.len() < MAX_PICTURES
        {
            files.push(file);
        }
    }
    files.reverse();
    files
}

/// An image file as MCP content, so the agent sees it without opening the file itself.
fn picture(path: &str) -> Option<Value> {
    use base64::Engine;
    let mut png = fs::read(path).ok()?;
    let image = image::load_from_memory(&png).ok()?;
    if image.width().max(image.height()) > MAX_PICTURE_SIDE {
        png.clear();
        image
            .resize(MAX_PICTURE_SIDE, MAX_PICTURE_SIDE, image::imageops::FilterType::Triangle)
            .write_to(&mut io::Cursor::new(&mut png), image::ImageFormat::Png)
            .ok()?;
    }
    Some(json!({
        "type": "image",
        "data": base64::engine::general_purpose::STANDARD.encode(&png),
        "mimeType": "image/png",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_png(name: &str, width: u32, height: u32) -> String {
        let path = std::env::temp_dir().join(format!("rust_modeler_{}_{name}.png", std::process::id()));
        image::RgbaImage::from_pixel(width, height, image::Rgba([200, 90, 40, 255])).save(&path).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn size(content: &Value) -> (u32, u32) {
        use base64::Engine;
        assert_eq!((&content["type"], &content["mimeType"]), (&json!("image"), &json!("image/png")));
        let data = content["data"].as_str().unwrap();
        let png = base64::engine::general_purpose::STANDARD.decode(data).unwrap();
        let image = image::load_from_memory(&png).unwrap();
        (image.width(), image.height())
    }

    #[test]
    fn numbers_are_short_and_stay_the_same_number() {
        let given = [0.78f32, 0.85, -3.4, 8.2, 1.0, 0.0, 1e-7, 1e9, 123456.79, f32::MIN_POSITIVE, f32::MAX, 1.0 / 3.0];
        let answer = json!({ "data": { "given": given, "share": 0.842f64, "third": 1.0f64 / 3.0, "id": u64::MAX, "text": "0.7799999713897705" } });
        let text = compact(answer);
        assert!(text.starts_with(r#"{"data":{"given":[0.78,0.85,-3.4,8.2,1.0,0.0,"#), "{text}");

        let read: Value = serde_json::from_str(&text).unwrap();
        let back: Vec<f32> = serde_json::from_value(read["data"]["given"].clone()).unwrap();
        assert_eq!(back, given);
        // Numbers with more than 32 bits, whole numbers and text are not touched.
        assert_eq!(read["data"]["share"], 0.842);
        assert_eq!(read["data"]["third"], 1.0 / 3.0);
        assert_eq!(read["data"]["id"], u64::MAX);
        assert_eq!(read["data"]["text"], "0.7799999713897705");
    }

    #[test]
    fn captures_come_back_as_pictures() {
        let small = write_png("small", 320, 200);
        let large = write_png("large", 3136, 1000);
        let capture = |path: &str| IpcResponse::success("Rendered", json!({ "path": path }));

        for tool in ["capture_viewport", "capture_views", "capture_studio"] {
            assert_eq!(captured_files(tool, &capture(&small)), std::slice::from_ref(&small));
        }
        assert_eq!(size(&picture(&small).unwrap()), (320, 200));
        assert_eq!(size(&picture(&large).unwrap()), (1568, 500), "large pictures are shrunk");
        assert!(picture("/nowhere/at/all.png").is_none());

        // Other tools name files too, and a failed capture may leave an old picture behind.
        assert!(captured_files("save_project", &capture(&small)).is_empty());
        let mut failed = IpcResponse::error("No GPU");
        failed.data = json!({ "path": small });
        assert!(captured_files("capture_viewport", &failed).is_empty());

        let done = |tool: &str, path: &str| json!({ "tool": tool, "ok": true, "data": { "path": path } });
        let mut results = vec![
            done("capture_viewport", &small),
            done("save_project", "x.json"),
            done("capture_views", &large),
            done("capture_viewport", &small),
        ];
        let batch = |results: &[Value]| IpcResponse::success("Ran", json!({ "results": results }));
        assert_eq!(captured_files("batch", &batch(&results)), [large.clone(), small.clone()]);
        results.extend((0..9).map(|i| done("capture_viewport", &format!("{i}.png"))));
        assert_eq!(captured_files("batch", &batch(&results)), ["5.png", "6.png", "7.png", "8.png"]);

        // Rolled-back batch captures must not be attached.
        let rolled_back = IpcResponse::error("failed later");
        let mut rolled_back = rolled_back;
        rolled_back.data = json!({
            "results": [
                { "tool": "capture_viewport", "ok": true, "undone": true, "data": { "path": small } }
            ]
        });
        assert!(captured_files("batch", &rolled_back).is_empty());

        for path in [small, large] {
            fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn hints_name_real_tools_and_never_call_an_edit_harmless() {
        let tools = tools_with_hints();
        let tools = tools.as_array().unwrap();
        for name in LOOK_ONLY.iter().chain(NOT_UNDOABLE) {
            assert!(tools.iter().any(|t| t["name"] == *name), "{name}");
        }
        for tool in tools {
            let name = tool["name"].as_str().unwrap();
            if tool["annotations"]["readOnlyHint"] == true {
                assert!(crate::ipc::is_read_only(name) && !crate::ipc::is_export(name), "{name}");
            }
        }
        for name in ["get_comments", "wait_for_feedback", "check_mesh", "finish_revision", "batch"] {
            assert!(INSTRUCTIONS.contains(name) && tools.iter().any(|t| t["name"] == name), "{name}");
        }
    }
}

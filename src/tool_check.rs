//! Checks a tool call before it runs, so a mistake in it is an error and not a surprise.
//!
//! The rules are the schemas agents already get from `tools/list` (`mcp::mcp_tool_definitions`):
//! an argument the tool does not have, one it needs that is missing, a value of the wrong kind, or
//! a part that does not exist is refused with a message that says what to change. Option names (`enum`) are left to the
//! handlers, which know older spellings too. An argument set to `null` counts as left out.
use crate::scene::Scene;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

/// Arguments that work but are not advertised: what the window sends, and older names.
const UNLISTED: &[(&str, &[&str])] = &[
    ("save_project", &["thumbnail"]),
    ("open_project", &["thumbnail"]),
    ("new_project", &["thumbnail"]),
    ("undo", &["history_id"]),
    ("select_comment_region", &["id"]),
    ("resolve_comment", &["id", "agent_reply"]),
];

fn schemas() -> &'static HashMap<String, Value> {
    static SCHEMAS: OnceLock<HashMap<String, Value>> = OnceLock::new();
    SCHEMAS.get_or_init(|| {
        let Value::Array(tools) = crate::mcp::mcp_tool_definitions() else {
            return HashMap::new();
        };
        tools
            .into_iter()
            .filter_map(|mut tool| {
                let name = tool["name"].as_str()?.to_string();
                Some((name, tool["inputSchema"].take()))
            })
            .collect()
    })
}

/// Refuses a call that names an unknown argument, leaves out one the tool needs, or has a value of
/// the wrong kind or a missing part.
/// Tools without a schema (commands of the app itself) are not checked.
pub fn check(tool: &str, args: &Value, scene: &Scene) -> Result<(), String> {
    check_args(tool, args)?;
    let listed = match tool {
        "texture_and_bake" => "set_material",
        other => other,
    };
    let properties = schemas().get(listed).map(|schema| &schema["properties"]);
    if let Some(properties) = properties.filter(|p| !p["object_id"].is_null()) {
        if crate::groups::given(args) {
            crate::groups::check(scene, args)?;
        } else {
            check_part(scene, args, !properties["group"].is_null())?;
        }
    }
    crate::tool_effect::check(tool, args, scene)
}

/// The part of `check` that needs no scene.
pub fn check_args(tool: &str, args: &Value) -> Result<(), String> {
    let tool = match tool {
        "texture_and_bake" => "set_material",
        "focus_comment" => "select_comment_region",
        other => other,
    };
    let Some(schema) = schemas().get(tool) else {
        return Ok(());
    };
    let none = Map::new();
    let given = match args {
        Value::Null => &none,
        Value::Object(given) => given,
        other => return Err(format!("The arguments of {tool} must be an object, got {}", show(other))),
    };
    let properties = schema["properties"].as_object().unwrap_or(&none);
    for (key, value) in given.iter().filter(|(_, v)| !v.is_null()) {
        if let Some(spec) = properties.get(key) {
            check_value(spec, value).map_err(|(place, problem)| format!("`{key}{place}` {problem}"))?;
        } else if !UNLISTED.iter().any(|(t, keys)| *t == tool && keys.contains(&key.as_str())) {
            let names = || properties.keys().map(String::as_str);
            return Err(match closest(key, names()) {
                Some(name) => format!("{tool} has no argument `{key}`; did you mean `{name}`?"),
                None if properties.is_empty() => format!("{tool} takes no arguments, got `{key}`"),
                None => format!(
                    "{tool} has no argument `{key}`. It takes: {}",
                    names().collect::<Vec<_>>().join(", ")
                ),
            });
        }
    }
    let has = |key: &str| given.get(key).is_some_and(|v| !v.is_null());
    for key in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        // The older name of `comment_id`, where a tool still takes it.
        if !has(key) && !(key == "comment_id" && has("id")) {
            return Err(format!("{tool} needs `{key}`{}", what_fits(&properties[key])));
        }
    }
    Ok(())
}

/// The values an argument takes, to go after its name.
fn what_fits(spec: &Value) -> String {
    if let Some(options) = spec["enum"].as_array() {
        let options: Vec<&str> = options.iter().filter_map(Value::as_str).collect();
        return format!(", one of: {}", options.join(", "));
    }
    let kind = match spec["type"].as_str() {
        Some("string") => "text",
        Some("integer") => "a whole number",
        Some("number") => "a number",
        Some("array") => "a list",
        _ => return String::new(),
    };
    format!(" ({kind})")
}

/// What is wrong with a value, and where inside it (`[3][1]`, or empty for the value itself).
fn check_value(spec: &Value, value: &Value) -> Result<(), (String, String)> {
    let fail = |problem: String| Err((String::new(), problem));
    let wrong_kind = |wanted: &str| fail(format!("must be {wanted}, got {}", show(value)));
    match spec["type"].as_str() {
        Some("string") if !value.is_string() => return wrong_kind("text"),
        Some("boolean") if !value.is_boolean() => return wrong_kind("true or false"),
        Some("object") => {
            let Some(obj) = value.as_object() else {
                return wrong_kind("an object");
            };
            if let Some(properties) = spec["properties"].as_object() {
                if let Some(required) = spec["required"].as_array() {
                    for req in required.iter().filter_map(Value::as_str) {
                        if obj.get(req).is_none_or(Value::is_null) {
                            return fail(format!("needs `{req}`"));
                        }
                    }
                }
                for (key, val) in obj.iter().filter(|(_, v)| !v.is_null()) {
                    if let Some(prop_spec) = properties.get(key) {
                        check_value(prop_spec, val)
                            .map_err(|(place, problem)| (format!(".{key}{place}"), problem))?;
                    } else if spec["additionalProperties"] != true {
                        let names = || properties.keys().map(String::as_str);
                        return Err((
                            format!(".{key}"),
                            match closest(key, names()) {
                                Some(name) => format!("is not a known field; did you mean `{name}`?"),
                                None => format!(
                                    "is not a known field. Allowed: {}",
                                    names().collect::<Vec<_>>().join(", ")
                                ),
                            },
                        ));
                    }
                }
            }
        }
        // Handlers read whole numbers as unsigned; the ones with fixed choices also take negative whole numbers.
        Some("integer") if spec["enum"].is_null() && value.as_u64().is_none() => {
            return wrong_kind("a whole number, 0 or more");
        }
        Some("integer") if !spec["enum"].is_null() && value.as_i64().is_none() && value.as_u64().is_none() => {
            return wrong_kind("a whole number");
        }
        Some("integer" | "number") => {
            let Some(number) = value.as_f64().filter(|n| (*n as f32).is_finite()) else {
                return wrong_kind("a number");
            };
            if let Some(least) = spec["minimum"].as_f64().filter(|least| number < *least) {
                return fail(format!("must be at least {least}, got {number}"));
            }
            if let Some(least) = spec["exclusiveMinimum"].as_f64().filter(|least| number <= *least) {
                return fail(format!("must be more than {least}, got {number}"));
            }
            if let Some(most) = spec["maximum"].as_f64().filter(|most| number > *most) {
                return fail(format!("must be at most {most}, got {number}"));
            }
        }
        Some("array") => {
            let Some(items) = value.as_array() else {
                return wrong_kind("a list");
            };
            let least = spec["minItems"].as_u64().unwrap_or(0) as usize;
            let most = spec["maxItems"].as_u64().map_or(usize::MAX, |n| n as usize);
            if items.len() < least || items.len() > most {
                let wanted = if least == most {
                    format!("{least}")
                } else if items.len() < least {
                    format!("at least {least}")
                } else {
                    format!("at most {most}")
                };
                return fail(format!("needs {wanted} values, got {}", items.len()));
            }
            for (i, item) in items.iter().enumerate() {
                check_value(&spec["items"], item)
                    .map_err(|(place, problem)| (format!("[{i}]{place}"), problem))?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Refuses an `object_id` or `name` that is not exactly one part. Without this the tools would
/// fall back to the selected part, and change or delete something the caller never named.
fn check_part(scene: &Scene, args: &Value, takes_group: bool) -> Result<(), String> {
    if let Some(id) = args["object_id"].as_u64() {
        if scene.objects.iter().any(|o| o.id == id) {
            return Ok(());
        }
        return Err(format!("No part has id {id}. get_scene_info lists the parts and their ids"));
    }
    let Some(name) = args["name"].as_str() else {
        return Ok(());
    };
    let lower = name.to_lowercase();
    let ids: Vec<String> = scene
        .objects
        .iter()
        .filter(|o| o.name.to_lowercase() == lower)
        .map(|o| o.id.to_string())
        .collect();
    match ids.len() {
        1 => Ok(()),
        0 if takes_group && scene.objects.iter().any(|o| o.name.to_lowercase().starts_with(&format!("{lower}/"))) => {
            Err(format!("'{name}' is a group, not a part. Pass it as `group`"))
        }
        0 => Err(match closest(name, scene.objects.iter().map(|o| o.name.as_str())) {
            Some(other) => format!("No part is named '{name}'; did you mean '{other}'?"),
            None => format!("No part is named '{name}'. get_scene_info lists the parts and their ids"),
        }),
        n => Err(format!(
            "{n} parts are named '{name}'. Pass object_id instead, one of: {}",
            ids.join(", ")
        )),
    }
}

/// The message for a tool that does not exist.
pub fn unknown_tool(tool: &str) -> String {
    match closest(tool, schemas().keys().map(String::as_str)) {
        Some(name) => format!("Unknown MCP tool '{tool}'; did you mean '{name}'?"),
        None => format!("Unknown MCP tool '{tool}'"),
    }
}

fn show(value: &Value) -> String {
    let text = value.to_string();
    if text.chars().count() <= 40 {
        return text;
    }
    format!("{}…", text.chars().take(40).collect::<String>())
}

/// The candidate a misspelt word most likely stands for: few letters off, or a longer or shorter
/// form of it (`pos` for `position`, `id` for `object_id`).
pub fn closest<'a>(word: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let word = word.to_lowercase();
    let length = word.chars().count();
    candidates
        .filter_map(|candidate| {
            let other = candidate.to_lowercase();
            let typos = edit_distance(&word, &other);
            let form = length >= 2
                && [&other, &word].iter().zip([&word, &other]).any(|(long, short)| {
                    short.len() >= 2 && (long.starts_with(short.as_str()) || long.ends_with(&format!("_{short}")))
                });
            (typos <= (length / 3).clamp(1, 3) || form).then_some((typos, candidate))
        })
        // Sorted by name as well, so the suggestion does not depend on the order of a map.
        .min()
        .map(|(_, candidate)| candidate)
}

/// Letters to add, drop, change or swap with their neighbour to turn `a` into `b`.
fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut rows = vec![(0..=b.len()).collect::<Vec<usize>>()];
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let change = rows[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]);
            let mut best = change.min(rows[i - 1][j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            row.push(best);
        }
        rows.push(row);
    }
    rows[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::OrbitCamera;
    use crate::history::UndoHistory;
    use crate::ipc::{IpcRequest, IpcResponse, execute_ipc_command};
    use crate::mesh::Mesh;
    use crate::renderer::ViewportShading;
    use crate::ui::UiState;
    use serde_json::json;

    struct Editor {
        scene: Scene,
        history: UndoHistory,
    }

    impl Editor {
        /// Two parts with the second one selected, as after adding them.
        fn new() -> Self {
            let mut scene = Scene::empty();
            for name in ["Base", "Lid"] {
                scene.add_mesh_object(name, Mesh::cube(2.0), [0.5; 3]);
            }
            scene.objects[1].mesh.selected_faces.insert(5);
            Self { scene, history: UndoHistory::default() }
        }

        fn call(&mut self, tool: &str, args: Value) -> IpcResponse {
            execute_ipc_command(
                &IpcRequest { tool: tool.into(), args },
                &mut self.scene,
                &mut OrbitCamera::default(),
                &mut self.history,
                &mut UiState::default(),
                &mut ViewportShading::StudioLit,
                &mut false,
                &mut true,
            )
        }

        /// What a refused call must leave alone.
        fn state(&self) -> (String, Option<u64>, usize) {
            (
                serde_json::to_string(&self.scene.objects).unwrap(),
                self.history.undo_id(),
                self.history.redo_stack.len(),
            )
        }

        fn refused(&mut self, tool: &str, args: Value) -> String {
            let before = self.state();
            let response = self.call(tool, args.clone());
            assert!(!response.ok, "{tool} {args}: {}", response.message);
            assert!(self.state() == before, "{tool} {args} left something behind");
            response.message
        }
    }

    /// Some value that fits, with what an object needs and nothing more.
    fn sample(spec: &Value) -> Value {
        match spec["type"].as_str() {
            _ if spec["enum"].is_array() => spec["enum"][0].clone(),
            Some("object") => {
                let needed = spec["required"].as_array().into_iter().flatten().filter_map(Value::as_str);
                needed.map(|key| (key.to_string(), sample(&spec["properties"][key]))).collect::<Map<_, _>>().into()
            }
            Some("array") => vec![sample(&spec["items"]); 3].into(),
            Some("string") => json!("Sample"),
            Some("boolean") => json!(true),
            _ => json!(2),
        }
    }

    /// A call with everything the tool needs, and what it needs to get to its options.
    fn sample_args(tool: &str, scene: &Scene) -> Value {
        let other = scene.objects[0].id;
        let file = std::env::temp_dir().join("rust_modeler_never_written.glb");
        let mut args = sample(&schemas()[tool]);
        let special = match tool {
            "boolean" => json!({"tool_object_id": other}),
            "align_object" => json!({"target_object_id": other}),
            "deform_object" => json!({"mode": "bend"}),
            "add_extrude" | "add_lathe" | "add_sweep" => json!({"profile": [[0, 0], [1, 0], [1, 1]]}),
            "add_sdf_mesh" => json!({"sdf": {"op": "sphere"}}),
            "run_geometry_script" => json!({"code": "return cube(1)"}),
            "select_faces" => json!({"mode": "all"}),
            "set_texture" => json!({"text": "A", "side": "front"}),
            "sculpt_stroke" => json!({"point": [1, 1, 1]}),
            "voxel_brush" => json!({"center": [1, 1, 1]}),
            "export_model" => json!({"path": file}),
            "library_export" => json!({"directory": std::env::temp_dir()}),
            _ => json!({}),
        };
        args.as_object_mut().unwrap().extend(special.as_object().unwrap().clone());
        args
    }

    #[test]
    fn a_part_that_does_not_exist_is_never_replaced_by_the_selected_one() {
        let mut tools = 0;
        for (tool, schema) in schemas() {
            let properties = &schema["properties"];
            if properties["object_id"].is_null() {
                continue;
            }
            tools += 1;
            let mut e = Editor::new();
            let mut args = sample_args(tool, &e.scene);
            args["name"] = json!("Bsae");
            assert!(e.refused(tool, args.clone()).contains("did you mean 'Base'"), "{tool}");
            args["name"] = json!("Chimney");
            assert!(e.refused(tool, args.clone()).contains("No part is named 'Chimney'"), "{tool}");
            args["object_id"] = json!(9999);
            assert!(e.refused(tool, args).contains("No part has id 9999"), "{tool}");
        }
        assert!(tools > 20);

        // Two parts with one name: ask which, instead of taking the first.
        let mut e = Editor::new();
        e.scene.objects[1].name = "base".into();
        let ids = [e.scene.objects[0].id, e.scene.objects[1].id];
        let message = e.refused("delete_object", json!({"name": "Base"}));
        assert!(message.contains(&format!("{}, {}", ids[0], ids[1])), "{message}");
        assert!(e.call("delete_object", json!({"object_id": ids[1]})).ok);
        assert!(e.call("delete_object", json!({"name": "BASE"})).ok);
    }

    #[test]
    fn mistakes_in_arguments_are_explained() {
        for (tool, args, wanted) in [
            ("add_primitive", json!({"shape": "cube", "pos": [1, 2, 3]}), "no argument `pos`; did you mean `position`?"),
            ("add_primitive", json!({"shape": "cube", "colour": [1, 0, 0]}), "did you mean `color`?"),
            ("add_primitive", json!({"shape": "cube", "position": "1,2,3"}), "`position` must be a list, got \"1,2,3\""),
            ("add_primitive", json!({"shape": "cube", "position": [1, 2]}), "`position` needs 3 values, got 2"),
            ("add_primitive", json!({"shape": "cube", "position": [1, 2, "x"]}), "`position[2]` must be a number"),
            ("add_primitive", json!({"shape": "cube", "size": 1e60}), "`size` must be a number"),
            ("add_primitive", json!({"shape": "sphere", "subdivisions": 100000}), "`subdivisions` must be at most 512"),
            ("add_primitive", json!({"shape": "cube", "size": -1}), "`size` must be more than 0"),
            ("add_primitive", json!({"shape": "torus", "minor_radius": 0}), "`minor_radius` must be more than 0"),
            ("add_sweep", json!({"path": [[0, 0, 0], [0, 1, 0]], "radius": 0}), "`radius` must be more than 0"),
            ("add_primitive", json!({"shape": "sphere", "subdivisions": 8.5}), "`subdivisions` must be a whole number"),
            ("array_object", json!({"count": 1}), "`count` must be at least 2"),
            ("add_mesh", json!({"vertices": [[0, 0, 0], [1, 0]], "faces": [[0, 1, 2]]}), "`vertices[1]` needs 3 values, got 2"),
            ("add_lathe", json!({"profile": [[1, 0], [1]]}), "`profile[1]` needs at least 2 values, got 1"),
            ("delete_object", json!({"id": 1}), "did you mean `object_id`?"),
            ("undo", json!({"steps": 3}), "undo takes no arguments, got `steps`"),
            ("transform_object", json!({"visible": "no"}), "`visible` must be true or false"),
            ("transform_object", json!([1]), "must be an object"),
            ("transfrom_object", json!({}), "did you mean 'transform_object'?"),
        ] {
            let message = Editor::new().refused(tool, args);
            assert!(message.contains(wanted), "{tool}: {message}");
        }
        // Left out, set to null and repeated by hand all mean the same.
        let mut e = Editor::new();
        assert!(e.call("add_primitive", json!({"shape": "cube", "position": null, "name": null})).ok);
        assert!(e.call("get_scene_info", Value::Null).ok);
        assert!(e.call("set_texture", json!({"text": "A", "side": "front", "rotate_deg": -90})).ok);
        // What the window itself sends.
        let id = e.history.undo_id();
        assert!(e.call("undo", json!({"history_id": id})).ok);
        for tool in ["save_project", "open_project", "new_project"] {
            let mut args = sample_args(tool, &e.scene);
            args["thumbnail"] = json!(true);
            check_args(tool, &args).unwrap();
        }
        // Nested object schemas (such as batch commands) validate keys and required fields,
        // and enum-constrained integers still reject fractional numbers.
        let bad_args = Editor::new()
            .refused("batch", json!({"commands": [{"tool": "delete_object", "arguments": {"object_id": 1}}]}));
        assert!(bad_args.contains("not a known field") && bad_args.contains("args"), "{bad_args}");
        assert!(
            Editor::new()
                .refused("batch", json!({"commands": [{"tool": "delete_object", "arg": {"object_id": 1}}]}))
                .contains("did you mean `args`?")
        );
        assert!(
            Editor::new()
                .refused("batch", json!({"commands": [{"args": {}}]}))
                .contains("needs `tool`")
        );
        assert!(
            Editor::new()
                .refused("set_texture", json!({"text": "A", "side": "front", "rotate_deg": 90.5}))
                .contains("must be a whole number")
        );
        assert!(
            Editor::new()
                .refused("capture_studio", json!({"tab": 1.5}))
                .contains("must be a whole number")
        );
    }

    #[test]
    fn a_missing_argument_is_named_before_anything_happens() {
        let mut needed = 0;
        for (tool, schema) in schemas() {
            for key in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                needed += 1;
                let mut e = Editor::new();
                let mut args = sample_args(tool, &e.scene);
                args.as_object_mut().unwrap().remove(key);
                let before = e.state();
                let message = e.refused(tool, args);
                assert!(message.contains(&format!("{tool} needs `{key}`")), "{tool} without {key}: {message}");
                assert!(e.state() == before, "{tool} without {key} changed the scene");
            }
        }
        assert!(needed > 30, "{needed}");
        // It says what fits, takes null for left out, and knows the older name of `comment_id`.
        let cut = Editor::new().refused("boolean", json!({"object_id": 1, "tool_object_id": 2, "operation": null}));
        assert!(cut.ends_with("needs `operation`, one of: union, subtract, intersect"), "{cut}");
        assert!(check_args("add_primitive", &Value::Null).unwrap_err().contains("`shape`"));
        check_args("resolve_comment", &json!({"id": 1})).unwrap();
    }

    #[test]
    fn every_option_refuses_a_value_it_does_not_have() {
        let (mut options, mut accepted) = (0, Vec::new());
        for (tool, schema) in schemas() {
            let properties = &schema["properties"];
            for (key, spec) in properties.as_object().into_iter().flatten() {
                if spec["type"] != "string" || spec["enum"].is_null() || tool == "update_comment" {
                    continue;
                }
                options += 1;
                let mut e = Editor::new();
                let mut args = sample_args(tool, &e.scene);
                args[key] = json!("bogus");
                let response = e.call(tool, args);
                if response.ok || !response.message.contains("bogus") {
                    accepted.push(format!("{tool} {key}: {}", response.message));
                }
            }
        }
        assert!(accepted.is_empty(), "{accepted:#?}");
        assert!(options > 20);
    }

    #[test]
    fn an_edit_never_leaves_a_scene_that_cannot_be_opened_again() {
        let flat = json!([0, 1, 1]);
        for (tool, args) in [
            ("transform_object", json!({"scale": flat})),
            ("add_primitive", json!({"shape": "cube", "scale": flat})),
            ("add_mesh", json!({"vertices": [[0, 0, 0], [1, 0, 0], [0, 1, 0]], "faces": [[0, 1, 2]], "scale": flat})),
            ("batch", json!({"commands": [{"tool": "transform_object", "args": {"scale": flat}}]})),
        ] {
            let message = Editor::new().refused(tool, args);
            assert!(message.contains("scale of") && message.contains("0.001"), "{tool}: {message}");
        }

        // A file an older version wrote opens again, with the part flat.
        let mut e = Editor::new();
        e.scene.objects[0].transform.scale.y = 0.0;
        let saved = serde_json::to_string(&e.scene).unwrap();
        let mut opened: Scene = serde_json::from_str(&saved).unwrap();
        opened.validate().unwrap();
        assert_eq!(opened.objects[0].transform.scale.to_array(), [1.0, 0.001, 1.0]);
        opened.objects[0].mesh.positions[0].x = f32::NAN;
        assert!(opened.validate().is_err());
    }

    #[test]
    fn a_failed_edit_or_batch_leaves_parts_and_undo_steps_alone() {
        let mut e = Editor::new();
        assert!(e.call("add_primitive", json!({"shape": "cube", "name": "Knob"})).ok);
        assert!(e.call("undo", json!({})).ok);
        assert_eq!(e.history.redo_stack.len(), 1);
        // Changes the face selection before it finds out that it cannot run.
        e.refused("edit_mesh", json!({"operation": "extrude", "select_faces": []}));
        e.refused("edit_mesh", json!({"operation": "bogus", "select_faces": [1]}));

        let add = |name: &str| json!({"tool": "add_primitive", "args": {"shape": "cube", "name": name}});
        let commands = json!([add("One"), add("Two"), {"tool": "delete_object", "args": {"name": "Tow"}}, add("Three")]);
        let before = e.state();
        let response = e.call("batch", json!({"commands": commands}));
        assert!(!response.ok && e.state() == before);
        assert!(response.message.contains("command 3 of 4 and undid the ones before it"), "{}", response.message);
        assert_eq!(response.data["results"][0]["undone"], true);
        assert!(response.data["results"][2]["undone"].is_null());

        // Asked to go on, it keeps what worked.
        let response = e.call("batch", json!({"commands": commands, "stop_on_error": false}));
        assert!(response.ok);
        let names: Vec<&str> = e.scene.objects.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, ["Base", "Lid", "One", "Two", "Three"]);
    }

    #[test]
    fn vertex_colours_can_be_reset() {
        let mut e = Editor::new();
        assert!(e.call("paint_faces", json!({"color": [1, 0, 0], "exact": false})).ok);
        assert!(e.scene.objects[1].mesh.colors.iter().any(|c| *c == [1.0, 0.0, 0.0]));
        assert!(e.call("set_material", json!({"reset_vertex_colors": true})).ok);
        assert!(e.scene.objects[1].mesh.colors.iter().all(|c| *c == [1.0; 3]));
    }
}

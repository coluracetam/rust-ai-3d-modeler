use crate::camera::OrbitCamera;
use crate::history::UndoHistory;
use crate::ipc::{IpcRequest, IpcResponse, execute_ipc_command};
use crate::listen::Listener;
use crate::renderer::ViewportShading;
use crate::scene::Scene;
use crate::ui::UiState;
use serde_json::{Value, json};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

/// Sends an `IpcRequest` to the running GUI over the platform IPC channel.
pub fn send_to_live_gui(req: &IpcRequest) -> Option<IpcResponse> {
    crate::ipc_transport::send_request(req)
}

/// How points of a list are joined, for the `curve` arguments.
fn curve(of: &str) -> Value {
    json!({"type": "string", "enum": ["polyline", "catmull_rom", "bezier"], "description": format!("How to join the points of {of}: straight lines (default), a smooth curve through all of them, or cubic Bezier pieces (point, handle, handle, point, ...).")})
}

/// An outline given by its kind and sizes (`curves::sample_2d_shape`).
fn outline_shape() -> Value {
    let size = || json!({"type": "number", "exclusiveMinimum": 0});
    let count = || json!({"type": "integer", "minimum": 1});
    json!({
        "type": "object",
        "description": "An outline by its kind instead of its points. circle: radius, segments. ellipse: rx, ry, segments. polygon: sides, radius. rounded_rect: width, height, radius, corner_segments. star: points, outer_radius, inner_radius. gear: teeth, outer_radius, inner_radius, tooth_width (0..1, how much of the rim is teeth). arch (stands on 0, for doors and windows): width, height, arch_height, segments. center [x, y] moves it.",
        "properties": {
            "type": {"type": "string", "enum": ["circle", "ellipse", "polygon", "rounded_rect", "star", "gear", "arch"]},
            "center": {"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2},
            "radius": {"type": "number", "minimum": 0},
            "rx": size(), "ry": size(), "width": size(), "height": size(), "arch_height": size(),
            "outer_radius": size(), "inner_radius": size(), "tooth_width": size(),
            "segments": count(), "sides": count(), "corner_segments": count(), "points": count(), "teeth": count()
        },
        "required": ["type"]
    })
}

/// An outline drawn piece by piece (`curves::sample_path_commands_2d`).
fn outline_commands() -> Value {
    let point = || json!({"type": "array", "items": {"type": "number"}, "minItems": 2, "maxItems": 2});
    json!({
        "type": "array",
        "description": "An outline drawn piece by piece: {cmd: move, to}, {cmd: line, to}, {cmd: quad, c, to}, {cmd: cubic, c1, c2, to}, {cmd: arc, center, radius, start_deg, end_deg}. Curves take steps.",
        "items": {
            "type": "object",
            "properties": {
                "cmd": {"type": "string", "enum": ["move", "line", "quad", "cubic", "arc"]},
                "to": point(), "c": point(), "c1": point(), "c2": point(), "center": point(),
                "radius": {"type": "number", "exclusiveMinimum": 0},
                "start_deg": {"type": "number"}, "end_deg": {"type": "number"},
                "steps": {"type": "integer", "minimum": 1}
            },
            "required": ["cmd"]
        }
    })
}

/// A modifier, for the tools that set them.
fn modifier() -> Value {
    json!({
        "type": "object",
        "description": format!("`type`, `enabled` (default true) and the options of the tool that does the same once (edit_mesh, deform_object, mirror_object, array_object, boolean). {}.", crate::parametric::modifier_options()),
        "properties": {
            "type": {"type": "string", "enum": crate::parametric::modifier_kinds()},
            "enabled": {"type": "boolean"}
        },
        "additionalProperties": true,
        "required": ["type"]
    })
}

/// The tools agents get from `tools/list`. `tool_check` holds every call to these schemas.
pub fn mcp_tool_definitions() -> Value {
    let mut tools = tool_definitions();
    for tool in tools.as_array_mut().into_iter().flatten() {
        let Some(properties) = tool["inputSchema"]["properties"].as_object_mut() else {
            continue;
        };
        for (name, spec) in properties {
            // Every list of plain numbers is a point, a size or a colour; an outline is a list of
            // 2D points, any other list of lists holds 3D points.
            let (list, least, most) = match name.as_str() {
                "region" => (spec, 4, Some(4)),
                "profile" => (&mut spec["items"], 2, None),
                "scale_curve" => (&mut spec["items"], 2, Some(2)),
                "sections" => (&mut spec["items"]["items"], 3, Some(3)),
                _ if spec["items"]["type"] == "array" => (&mut spec["items"], 3, Some(3)),
                _ => (spec, 3, Some(3)),
            };
            if list["type"] == "array" && list["items"]["type"] == "number" {
                list["minItems"] = json!(least);
                if let Some(most) = most {
                    list["maxItems"] = json!(most);
                }
            }
        }
    }
    tools
}

fn tool_definitions() -> Value {
    json!([
        { "name":"delete_comment", "description":"Delete a comment after its pending revision has been reviewed.", "inputSchema":{"type":"object","properties":{"comment_id":{"type":"integer"}},"required":["comment_id"]} },
        { "name":"clear_selection", "description":"Clear every face selection, the selected part and the focused comment. Selected parts glow and selected faces are tinted in the viewport and in capture_viewport/capture_studio images, so clear the selection before taking review screenshots. Does not change geometry.", "inputSchema":{"type":"object","properties":{}} },
        { "name":"cancel_operation", "description":"Cancel a running GUI operation and discard its result without changing live geometry.", "inputSchema":{"type":"object","properties":{}} },
        { "name":"capture_studio", "description":"Capture the full studio UI and viewport as a PNG for visual review. With compare_revision, the viewport shows a before/after wipe of that revision (before on the left of `split`, after on the right) - useful as a finish_revision screenshot.", "inputSchema":{"type":"object","properties":{"path":{"type":"string"},"width":{"type":"integer"},"height":{"type":"integer"},"tab":{"type":"integer","enum":[0,1]},"compare_revision":{"type":"integer"},"split":{"type":"number","description":"Divider position 0..1 (default 0.5)."}}} },
        { "name":"save_project", "description":"Save the full project, camera, comments, selections and revisions atomically with a backup. Leave out path to save to the file the project already has, or, for a project that was never saved, to a new file in the projects folder named after the project. The answer gives the path. The project is also saved to the asset library: added the first time, in no collection unless one was chosen, and updated there after that. When the library has another asset of that name it is not changed, and the answer lists it under library.candidates.", "inputSchema":{"type":"object","properties":{"path":{"type":"string"},"collection":{"type":"string","description":"For a project that is not in the library yet: the collection or folder it goes to ('Castle game/Props'). Made when it is missing."},"library_asset":{"type":"string","description":"Which library asset the project is: its reference (Section/Subsection/Name) to replace it, 'new' to add one more, or 'none' to leave the library as it is. Leave it out to use the asset the project already is."}}} },
        { "name":"new_project", "description":"Start a new project, empty by default or populated from a library asset. Undo restores the previous project. Pass save: true to create its file in the projects folder at once (the response gives project_path), and save_current: true to save the project being left first.", "inputSchema":{"type":"object","properties":{"name":{"type":"string","description":"Optional project title (defaults to the asset name or 'Untitled project')."},"asset":{"type":"string","description":"Library asset reference (Section/Subsection/Name) to copy into the new project."},"collection":{"type":"string","description":"The collection or folder in the library ('Castle game/Props') that the project goes to when it is first saved. Without one it is in no collection."},"save":{"type":"boolean","description":"Create the project file in the projects folder now."},"save_current":{"type":"boolean","description":"Save the current project before leaving it (a never-saved project with content goes to the projects folder)."}}} },
        { "name":"open_project", "description":"Open a project, or recover its autosave. Existing work remains undoable. Use list_projects to find project files.", "inputSchema":{"type":"object","properties":{"path":{"type":"string"},"recover":{"type":"boolean"},"save_current":{"type":"boolean","description":"Save the current project before leaving it."}},"required":["path"]} },
        { "name":"list_projects", "description":"List the projects in the projects folder and other project files recently opened or saved, most recently changed first, with the path of the project that is open now.", "inputSchema":{"type":"object","properties":{}} },
        { "name":"begin_revision", "description":"Start one named, cancellable geometry revision, linked to the user comments it answers. When several open comments belong together or are small, answer them in one revision: the user reviews them in one go. Finish it for user review.", "inputSchema":{"type":"object","properties":{"label":{"type":"string"},"comment_id":{"type":"integer"},"comment_ids":{"type":"array","items":{"type":"integer"},"description":"Every comment this revision answers."}},"required":["label"]} },
        { "name":"finish_revision", "description":"Submit grouped changes for review with a summary and optional screenshot paths. The user can compare, accept or revert.", "inputSchema":{"type":"object","properties":{"revision_id":{"type":"integer","description":"Default: the one in progress."},"summary":{"type":"string"},"screenshots":{"type":"array","items":{"type":"string"}},"replies":{"type":"array","description":"What you did for each comment, shown in its own thread (without one, a linked comment gets the summary). Naming a comment here also links it to the revision.","items":{"type":"object","properties":{"comment_id":{"type":"integer"},"text":{"type":"string"}},"required":["comment_id","text"]}}},"required":["summary"]} },
        { "name":"get_revisions", "description":"List revision status, changed object IDs, summaries and screenshot paths.", "inputSchema":{"type":"object","properties":{}} },
        { "name":"preview_revision", "description":"Compare a revision before or after without changing live geometry; live=true exits comparison.", "inputSchema":{"type":"object","properties":{"revision_id":{"type":"integer"},"before":{"type":"boolean"},"live":{"type":"boolean"}}} },
        { "name":"accept_revision", "description":"Accept a ready revision and the comments it answers.", "inputSchema":{"type":"object","properties":{"revision_id":{"type":"integer"}},"required":["revision_id"]} },
        { "name":"revert_revision", "description":"Revert a pending revision without deleting comments; rejects conflicts with newer geometry edits.", "inputSchema":{"type":"object","properties":{"revision_id":{"type":"integer"},"author":{"type":"string","description":"Set to You when the user decided this; it is then noted in the linked threads."}},"required":["revision_id"]} },
        { "name":"cancel_revision", "description":"Cancel an in-progress revision and restore its starting geometry between tool calls.", "inputSchema":{"type":"object","properties":{"revision_id":{"type":"integer","description":"Default: the one in progress."}}} },
        { "name":"update_comment", "description":"Update a comment lifecycle status or append a discussion reply, for example a question to the user when a comment is unclear. The user's answer wakes wait_for_feedback.", "inputSchema":{"type":"object","properties":{"comment_id":{"type":"integer"},"status":{"type":"string","enum":["open","in_progress","ready_for_review","accepted"]},"reply":{"type":"string"},"author":{"type":"string"}},"required":["comment_id"]} },
        { "name":"report_progress", "description":"Tell the user in a few plain words what you are doing right now, e.g. 'Drawing the leather texture'. The window shows it on the comment, on its pin and at the top until the next one or until the revision is finished. Call it when you start on a comment and at each new step, above all before you think or write for a long time: without it the user only sees 'Thinking'. It changes nothing in the scene.", "inputSchema":{"type":"object","properties":{"text":{"type":"string","description":"What you are doing now, as the user would say it, in at most about 60 characters."},"comment_id":{"type":"integer","description":"The comment this is for."},"step":{"type":"integer","minimum":1,"description":"Which step this is, counting from 1."},"steps":{"type":"integer","minimum":1,"description":"How many steps there are. Give it together with step."}},"required":["text"]} },
        { "name":"reattach_comment", "description":"Attach an existing comment to the user's current selected regions after topology changes.", "inputSchema":{"type":"object","properties":{"comment_id":{"type":"integer"}},"required":["comment_id"]} },
        {
            "name": "get_scene_info",
            "description": "Inspect the current 3D scene: all objects (IDs, names, transforms, materials, vertex/face counts, bounding boxes), active selection, interaction mode, and camera/viewport state. With more than 40 parts each comes with its id, name, triangles and world bounds only: pass group or object_ids for everything about the parts you work on.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "group": { "type": "string", "description": "Describe only the parts named 'Group/…'." },
                    "object_ids": { "type": "array", "items": { "type": "integer" }, "description": "Describe only these parts, by id." },
                    "offset": { "type": "integer", "minimum": 0, "description": "Skip this many parts first. An answer lists at most 200." }
                }
            }
        },
        {
            "name": "launch_gui_window",
            "description": "Launch the interactive 3D Modeler GUI window if it is not already running, so all MCP operations are visible live on screen. A new window opens in the asset library; the scene shows as soon as you change it, or when the user clicks Continue.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "clear_scene",
            "description": "Remove all objects from the 3D scene (undoable).",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "add_primitive",
            "description": "Create and add a new 3D primitive mesh or volumetric SDF voxel object to the scene.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "shape": {
                        "type": "string",
                        "enum": ["cube", "sphere", "cylinder", "plane", "torus", "voxel_sphere"],
                        "description": "Primitive type to add."
                    },
                    "name": {
                        "type": "string",
                        "description": "Optional object name in the Scene Outliner."
                    },
                    "size": {
                        "type": "number", "exclusiveMinimum": 0,
                        "description": "Overall size/extent (default 1.8)."
                    },
                    "radius": {
                        "type": "number", "exclusiveMinimum": 0,
                        "description": "Radius for sphere, cylinder, torus, or voxel_sphere."
                    },
                    "minor_radius": {
                        "type": "number", "exclusiveMinimum": 0,
                        "description": "Tube radius for torus."
                    },
                    "height": {
                        "type": "number", "exclusiveMinimum": 0,
                        "description": "Height for cylinder (default 2.0)."
                    },
                    "subdivisions": {
                        "type": "integer",
                        "maximum": 512,
                        "description": "Segment/ring count or voxel grid resolution (default 16; 12..64 for voxel_sphere)."
                    },
                    "position": {
                        "type": "array",
                        "items": { "type": "number" },
                        "minItems": 3,
                        "maxItems": 3,
                        "description": "World position [x, y, z]."
                    },
                    "rotation_deg": {
                        "type": "array",
                        "items": { "type": "number" },
                        "minItems": 3,
                        "maxItems": 3,
                        "description": "Euler rotation in degrees [rx, ry, rz]."
                    },
                    "scale": {
                        "type": "array",
                        "items": { "type": "number" },
                        "minItems": 3,
                        "maxItems": 3,
                        "description": "Scale [sx, sy, sz]."
                    },
                    "color": {
                        "type": "array",
                        "items": { "type": "number" },
                        "minItems": 3,
                        "maxItems": 3,
                        "description": "RGB base color in [0..1], e.g. [0.85, 0.45, 0.30]."
                    }
                },
                "required": ["shape"]
            }
        },
        {
            "name": "transform_object",
            "description": "Move, rotate, scale, rename, or toggle visibility of a scene object (by object_id, name, or currently selected object), or of several as one body: pass group (every part named 'Group/…', such as a chair or an inserted library asset) or object_ids. Several parts turn and scale around `pivot`, so use this instead of working out a new place for each part.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_id": { "type": "integer", "description": "Target object ID (optional, defaults to selected object)." },
                    "name": { "type": "string", "description": "Target object name (optional)." },
                    "group": { "type": "string", "description": "Change every part named 'Group/…' together." },
                    "object_ids": { "type": "array", "items": { "type": "integer" }, "description": "Change these parts together, by id." },
                    "pivot": { "type": "array", "items": { "type": "number" }, "description": "With group or object_ids: the point [x, y, z] they turn and scale around, such as a hinge. Default: the centre of their base." },
                    "new_name": { "type": "string", "description": "Rename the object, or the group." },
                    "position": { "type": "array", "items": { "type": "number" }, "description": "Absolute position [x, y, z]. With group or object_ids: where their pivot goes." },
                    "translate_delta": { "type": "array", "items": { "type": "number" }, "description": "Relative translation offset [dx, dy, dz]." },
                    "rotation_deg": { "type": "array", "items": { "type": "number" }, "description": "Absolute Euler rotation [rx, ry, rz] in degrees. One part only." },
                    "rotate_delta_deg": { "type": "array", "items": { "type": "number" }, "description": "Relative Euler rotation offset in degrees. With group or object_ids: the turn around the world axes." },
                    "scale": { "type": "array", "items": { "type": "number" }, "description": "Scale [sx, sy, sz]. With group or object_ids: how many times larger they get, [1, 1, 1] for no change." },
                    "visible": { "type": "boolean", "description": "Show or hide object." }
                }
            }
        },
        {
            "name": "set_material",
            "description": "Update an object's PBR material, tri-planar procedural 3D shader pattern, emissive glow, or bake mesh Ambient Occlusion (AO), curvature edge wear, height gradients, and upward-facing moss/snow/weathering coats. Pass group or object_ids to change several parts in one go.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "group": { "type": "string", "description": "Change every part named 'Group/…', each by itself: a gradient runs from the bottom to the top of each part." },
                    "object_ids": { "type": "array", "items": { "type": "integer" }, "description": "Change these parts, by id." },
                    "color": { "type": "array", "items": { "type": "number" }, "description": "Primary RGB color [r, g, b] in 0.0..1.0." },
                    "secondary_color": { "type": "array", "items": { "type": "number" }, "description": "Secondary RGB color [r, g, b] for procedural patterns (mortar, veins, runes, wood rings)." },
                    "roughness": { "type": "number", "description": "Surface roughness in 0.05..1.0." },
                    "metallic": { "type": "number", "description": "Metallic factor in 0.0..1.0." },
                    "flat_shading": { "type": "boolean", "description": "True for faceted low-poly shading, false for smooth normals with sharp edges (see sharp_angle_deg)." },
                    "sharp_angle_deg": { "type": "number", "description": "Edges where the surface turns by more than this many degrees are shaded sharp, gentler ones smooth (default 40). 180 smooths everything; lower it to keep the facets of coarse round parts." },
                    "pattern": {
                        "type": "string",
                        "enum": ["none", "checker", "bricks", "stone_blocks", "wood_grain", "marble", "hex_grid", "rune_circuit"],
                        "description": "Tri-planar 3D procedural texture shader pattern."
                    },
                    "texture_scale": { "type": "number", "description": "Procedural pattern frequency in 0.1..30.0 (default 2.5). Higher values make details smaller. Use bake_texture to keep the pattern in a .glb." },
                    "emission_color": { "type": "array", "items": { "type": "number" }, "description": "Emissive glow RGB color [r, g, b] in 0.0..1.0." },
                    "emission_strength": { "type": "number", "description": "Emissive glow intensity in 0.0..5.0 (0 = no glow)." },
                    "reset_vertex_colors": { "type": "boolean", "description": "Reset per-vertex colors to pure white before baking/painting." },
                    "bake_ao": { "type": "boolean", "description": "Bake 3D mesh concavity Ambient Occlusion and convex ridge edge wear into vertex colors. Edge wear needs points inside the faces: subdivide a plain box first." },
                    "ao_strength": { "type": "number", "description": "Ambient occlusion darkening strength in 0.0..1.0 (default 0.55)." },
                    "wear_strength": { "type": "number", "description": "Convex edge wear highlight strength in 0.0..1.0 (default 0.45)." },
                    "crevice_color": { "type": "array", "items": { "type": "number" }, "description": "RGB tint in deep crevices/concavities, multiplied by the part's color (default [0.16, 0.16, 0.20])." },
                    "wear_color": { "type": "array", "items": { "type": "number" }, "description": "RGB tint on sharp convex edges, multiplied by the part's color; above 1 is lighter (default [1.32, 1.28, 1.22])." },
                    "bottom_color": { "type": "array", "items": { "type": "number" }, "description": "Final RGB color at the bottom of a vertical gradient. Leave it out to keep the part's own color there." },
                    "top_color": { "type": "array", "items": { "type": "number" }, "description": "Final RGB color at the top of a vertical gradient. Leave it out to keep the part's own color there." },
                    "gradient_blend": { "type": "number", "description": "Vertical gradient blend factor in 0.0..1.0 (default 0.35)." },
                    "top_coat_color": { "type": "array", "items": { "type": "number" }, "description": "Final RGB color of a coat on the surfaces that face up in the scene (e.g. moss, snow, dust, gold leaf). Place the part first." },
                    "top_coat_threshold": { "type": "number", "description": "Normal Y threshold for upward-facing top coat in -1.0..1.0 (default 0.45)." },
                    "top_coat_strength": { "type": "number", "description": "Top coat blend opacity in 0.0..1.0 (default 0.65)." }
                }
            }
        },
        {
            "name": "select_object",
            "description": "Select an object in the scene by object_id or name.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_id": { "type": "integer" },
                    "name": { "type": "string" }
                }
            }
        },
        {
            "name": "duplicate_object",
            "description": "Duplicate the selected or specified object, or several together. A copy of the group 'Chair' becomes the group 'Chair 2', with the same part names in it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "group": { "type": "string", "description": "Copy every part named 'Group/…'." },
                    "object_ids": { "type": "array", "items": { "type": "integer" }, "description": "Copy these parts, by id." },
                    "offset": { "type": "array", "items": { "type": "number" }, "description": "Where the copy goes, seen from the original [dx, dy, dz]. Default [0.6, 0, 0.6] for one part, and beside the original along X for several." }
                }
            }
        },
        {
            "name": "delete_object",
            "description": "Delete the selected or specified object from the scene. Pass object_ids or group to delete several parts (for example a whole inserted library asset) as one undo step. What moved with a deleted part moves with that one's parent from then on.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "object_ids": { "type": "array", "items": { "type": "integer" }, "description": "Delete these parts, by id." },
                    "group": { "type": "string", "description": "Delete every part named 'Group/…'." },
                    "delete_children": { "type": "boolean", "description": "Also delete everything that moves with them (see set_parent). Default false." }
                }
            }
        },
        {
            "name": "edit_mesh",
            "description": "Perform polygonal mesh modeling operations: select faces by index or normal direction, extrude faces (each connected region along its own normal), inset faces, bevel (chamfer) the border of the selected region by `width`, bevel_edges (bevel every edge sharper than `angle_deg`, flat or rounded with `segments`; closed parts stay closed), solidify (give an open surface or the selected faces walls of `thickness`), bisect (cut along a plane, and with clear_inner or clear_outer take one side away), loop-cut/subdivide, or translate/rotate/scale/delete selected faces. Also: bridge (join exactly two selected faces of equal corner count with a tube of quads), fill_holes (cap open boundaries), weld (merge duplicate vertices within `tolerance`), flip_normals (selected faces, or all), smooth (relax selected vertices: `strength`, `iterations`), subdivide_smooth (Catmull-Clark rounding, `levels` 1-4), decimate (thin the part to `ratio` of its triangles or to a number of `triangles`, keeping corners, silhouette and painted borders), and invert_selection / grow_selection / shrink_selection (`steps`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "operation": {
                        "type": "string",
                        "enum": [
                            "select_by_normal",
                            "select_all",
                            "clear_selection",
                            "extrude",
                            "inset",
                            "bevel",
                            "bevel_edges",
                            "solidify",
                            "bisect",
                            "subdivide",
                            "translate_selected",
                            "scale_selected",
                            "rotate_selected",
                            "delete_selected",
                            "bridge",
                            "fill_holes",
                            "weld",
                            "flip_normals",
                            "smooth",
                            "subdivide_smooth",
                            "decimate",
                            "invert_selection",
                            "grow_selection",
                            "shrink_selection"
                        ],
                        "description": "Mesh editing operation to perform. Lengths are in meters at the size the part has in the scene, also when its scale stretched it; directions follow the part's own axes."
                    },
                    "select_faces": {
                        "type": "array",
                        "items": { "type": "integer" },
                        "description": "Optional list of face indices to select prior to executing the operation."
                    },
                    "select_faces_by_normal": {
                        "type": "array",
                        "items": { "type": "number" },
                        "description": "Optional direction vector [nx, ny, nz] to select faces pointing in that direction (e.g. [0, 1, 0] for top faces)."
                    },
                    "min_dot": {
                        "type": "number",
                        "description": "Minimum dot product threshold for select_faces_by_normal (default 0.65)."
                    },
                    "distance": {
                        "type": "number",
                        "description": "Extrusion distance along normal in meters (for 'extrude', default 0.45)."
                    },
                    "width": { "type": "number", "description": "Width of the bevel in meters, for 'bevel' (default 0.05) and 'bevel_edges' (default 0.03)." },
                    "segments": { "type": "integer", "minimum": 1, "maximum": 6, "description": "Steps of a 'bevel_edges' bevel: 1 is flat (default), more are round." },
                    "angle_deg": { "type": "number", "minimum": 0, "maximum": 180, "description": "'bevel_edges' bevels edges where the surface turns by at least this angle (default 30, or any angle when it is for selected faces)." },
                    "selected_only": { "type": "boolean", "description": "Use 'bevel_edges' only on the edges of the selected faces, and 'solidify' only on these faces (default true when faces are selected)." },
                    "thickness": { "type": "number", "exclusiveMinimum": 0, "description": "Thickness of the walls in meters for 'solidify' (default 0.05)." },
                    "offset": { "type": "number", "minimum": -1, "maximum": 1, "description": "Where 'solidify' puts the walls: -1 behind the surface, 0 half on each side (default), 1 in front of it." },
                    "plane_point": { "type": "array", "items": { "type": "number" }, "description": "A point of the plane for 'bisect', in the part's local space (default its origin)." },
                    "plane_normal": { "type": "array", "items": { "type": "number" }, "description": "The direction the plane for 'bisect' faces, in the part's local space (default up)." },
                    "clear_inner": { "type": "boolean", "description": "'bisect' takes away what is behind the plane." },
                    "clear_outer": { "type": "boolean", "description": "'bisect' takes away what is in front of the plane, where plane_normal points." },
                    "fill": { "type": "boolean", "description": "'bisect' closes the cut with a face (default true when a side is taken away)." },
                    "inset_factor": {
                        "type": "number",
                        "description": "Inset proportion in 0.05..0.90 (for 'inset', default 0.28)."
                    },
                    "depth": {
                        "type": "number",
                        "description": "Inset depth offset along normal in meters (for 'inset', default 0.0)."
                    },
                    "delta": {
                        "type": "array",
                        "items": { "type": "number" },
                        "description": "Translation vector [dx, dy, dz] in meters along the part's own axes, for 'translate_selected'."
                    },
                    "scale": {
                        "type": "array",
                        "items": { "type": "number" },
                        "description": "Scale factor [sx, sy, sz] for 'scale_selected'."
                    },
                    "rotation_deg": {
                        "type": "array",
                        "items": { "type": "number" },
                        "description": "Euler angles [rx, ry, rz] in degrees for 'rotate_selected'."
                    },
                    "tolerance": { "type": "number", "description": "Merge distance for 'weld' (default 0.0001)." },
                    "strength": { "type": "number", "description": "0..1 for 'smooth' (default 0.5)." },
                    "iterations": { "type": "integer", "description": "Passes for 'smooth' (default 2)." },
                    "levels": { "type": "integer", "description": "Rounds of 'subdivide_smooth' (default 1, max 4)." },
                    "ratio": { "type": "number", "description": "Fraction of the triangles to keep for 'decimate' (default 0.5)." },
                    "triangles": { "type": "integer", "description": "Number of triangles to reduce to for 'decimate', instead of `ratio`. The result says how few the shape needs." },
                    "steps": { "type": "integer", "description": "Rings for grow_selection / shrink_selection (default 1)." }
                },
                "required": ["operation"]
            }
        },
        {
            "name": "sculpt_stroke",
            "description": "Apply a 3D sculpting brush dab or multi-point stroke (draw, inflate, smooth, flatten, grab, pinch, crease) with optional symmetry and Dyntopo auto-tessellation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "brush": {
                        "type": "string",
                        "enum": ["draw", "inflate", "smooth", "flatten", "grab", "pinch", "crease"],
                        "description": "Sculpt brush type."
                    },
                    "point": {
                        "type": "array",
                        "items": { "type": "number" },
                        "description": "Local 3D point [x, y, z] on the mesh surface."
                    },
                    "points": {
                        "type": "array",
                        "items": {
                            "type": "array",
                            "items": { "type": "number" }
                        },
                        "description": "Optional array of 3D points [[x,y,z], ...] for a continuous stroke."
                    },
                    "normal": {
                        "type": "array",
                        "items": { "type": "number" },
                        "description": "Brush normal direction [nx, ny, nz] for every point (defaults to the direction the surface faces at each point)."
                    },
                    "grab_delta": {
                        "type": "array",
                        "items": { "type": "number" },
                        "description": "Displacement vector [dx, dy, dz] when using the 'grab' brush."
                    },
                    "radius": { "type": "number", "description": "Brush radius (default 0.5)." },
                    "strength": { "type": "number", "description": "Brush strength in 0.05..1.0 (default 0.45)." },
                    "invert": { "type": "boolean", "description": "Invert brush to carve/push inward." },
                    "symmetry_x": { "type": "boolean", "description": "Mirror stroke across X axis." },
                    "symmetry_y": { "type": "boolean", "description": "Mirror stroke across Y axis." },
                    "symmetry_z": { "type": "boolean", "description": "Mirror stroke across Z axis." },
                    "dyntopo": { "type": "boolean", "description": "Enable Dynamic Topology local subdivision under brush." },
                    "detail_size": { "type": "number", "description": "Dyntopo maximum edge length (default 0.3 x radius, at least 0.05 x radius)." }
                },
                "required": ["brush"]
            }
        },
        {
            "name": "voxel_brush",
            "description": "Apply volumetric SDF Voxel CSG operations (add_sphere, subtract_sphere, add_box, subtract_box, smooth_field, paint_color) and extract either Smooth Surface Nets or Blocky Voxel geometry. A mesh part is converted into voxels first, keeping its shape and colours; the grid grows when an added shape reaches past it. Check `warnings` in the result for detail that was too thin.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "operation": {
                        "type": "string",
                        "enum": ["add_sphere", "subtract_sphere", "add_box", "subtract_box", "smooth_field", "paint_color"]
                    },
                    "center": {
                        "type": "array",
                        "items": { "type": "number" },
                        "description": "Local 3D center [x, y, z] for the voxel operation. Pass this or centers."
                    },
                    "centers": {
                        "type": "array",
                        "items": {
                            "type": "array",
                            "items": { "type": "number" }
                        },
                        "description": "Optional list of 3D centers [[x,y,z], ...] to apply in batch."
                    },
                    "radius": { "type": "number", "description": "Brush radius (default 0.5)." },
                    "color": { "type": "array", "items": { "type": "number" }, "description": "Voxel RGB color [r, g, b]." },
                    "symmetry_x": { "type": "boolean", "description": "Mirror across X axis." },
                    "meshing_mode": {
                        "type": "string",
                        "enum": ["smooth", "blocky"],
                        "description": "Surface extraction mode: 'smooth' (Dual Surface Nets) or 'blocky' (Minecraft/MagicaVoxel cubes)."
                    },
                    "resolution": { "type": "integer", "description": "Voxels along the longest side when a mesh part is converted, 12..128 (default 48). Ignored for parts that already are voxels." }
                },
                "required": ["operation"]
            }
        },
        {
            "name": "voxel_remesh",
            "description": "Remesh an object into one closed, uniform quad mesh at a given voxel grid resolution using Dual Surface Nets. Overlapping pieces are merged, small holes are closed and vertex colours are kept. Features thinner than a voxel are lost: check `warnings` in the result.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "object_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "resolution": { "type": "integer", "description": "Grid resolution in 12..128 (default 32)." }
                }
            }
        },
        {
            "name": "set_camera_and_viewport",
            "description": "Control the 3D viewport camera (orbit angles, target, zoom distance, first-person eye/look_at placement, view presets, ortho/persp), viewport shading mode (lit, clay, wireframe), and interaction mode.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "array", "items": { "type": "number" }, "description": "Camera look-at target [x, y, z]." },
                    "distance": { "type": "number", "description": "Camera orbit distance." },
                    "yaw_deg": { "type": "number", "description": "Horizontal orbit angle in degrees." },
                    "pitch_deg": { "type": "number", "description": "Vertical orbit angle in degrees (-85..85)." },
                    "eye": { "type": "array", "items": { "type": "number" }, "description": "First-person camera position [x, y, z] (like the GUI fly mode). Applied after target/distance/yaw/pitch." },
                    "look_at": { "type": "array", "items": { "type": "number" }, "description": "Point [x, y, z] to look at from `eye` (or from the current eye if `eye` is omitted). Without it, `eye` keeps the current view direction." },
                    "orthographic": { "type": "boolean", "description": "True for orthographic projection, false for perspective." },
                    "preset": { "type": "string", "enum": ["front", "right", "top"], "description": "Snap camera to standard view." },
                    "shading": { "type": "string", "enum": ["lit", "clay", "wireframe"], "description": "Viewport shading style." },
                    "wireframe_overlay": { "type": "boolean", "description": "Show wireframe edges on top of solid meshes." },
                    "show_grid": { "type": "boolean", "description": "Toggle ground reference grid." },
                    "mode": { "type": "string", "enum": ["object", "edit_mesh", "sculpt", "voxel"], "description": "Switch active editor mode." }
                }
            }
        },
        {
            "name": "set_lighting",
            "description": "Adjust the scene's studio lighting, directional shadows, ACES tone-mapping exposure, or backface inspection tint. Pass a preset and/or override individual properties.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "preset": { "type": "string", "enum": ["studio", "warm", "cool", "dramatic", "flat"], "description": "Named lighting preset applied before any explicit overrides." },
                    "key_direction": { "type": "array", "items": { "type": "number" }, "description": "Direction [x, y, z] toward the key light (must be non-zero)." },
                    "key_color": { "type": "array", "items": { "type": "number" }, "description": "Key light RGB color [r, g, b] in 0.0..1.0." },
                    "key_intensity": { "type": "number", "description": "Key light intensity in 0.0..4.0." },
                    "fill_color": { "type": "array", "items": { "type": "number" }, "description": "Fill light RGB color [r, g, b] in 0.0..1.0." },
                    "fill_intensity": { "type": "number", "description": "Fill light intensity in 0.0..2.0." },
                    "ambient_intensity": { "type": "number", "description": "Hemisphere ambient intensity in 0.0..2.0." },
                    "exposure": { "type": "number", "description": "ACES tone-mapping exposure in 0.25..4.0 (default 1.0)." },
                    "shadows": { "type": "boolean", "description": "Enable or disable directional key-light shadow mapping." },
                    "shadow_strength": { "type": "number", "description": "Shadow darkness in 0.0..1.0 (default 0.65)." },
                    "show_backfaces": { "type": "boolean", "description": "Tint back-facing triangles coral-red to inspect flipped normals." }
                }
            }
        },
        {
            "name": "undo",
            "description": "Undo the last modeling/sculpting action. A whole batch counts as one.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "redo",
            "description": "Redo the previously undone action.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "export_model",
            "description": "Export the scene, or the parts chosen with object_ids, names, group or selection, to a file (.glb, .obj or .stl). .glb is the game-ready format for Godot and Blender: named nodes ('Group/Part' names become parent nodes), PBR materials, vertex colours and flat or smooth normals. For Godot, write it inside the project folder (the response then includes its res:// path) and consider merge and collision. .obj keeps part names and colours (written after each vertex), .stl only the shape, for 3D printing; both take scale and origin, while merge, collision, max_triangles and bake_texture need a .glb.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Destination file path ending in .obj, .stl, or .glb." },
                    "merge": { "type": "boolean", "description": "Join parts that share a material into one mesh (far fewer draw calls in a game). Default false: every part stays its own node." },
                    "collision": { "type": "string", "enum": ["none", "box", "convex", "part_boxes", "mesh"], "description": "Add collision nodes that Godot's importer turns into a StaticBody3D: one box, one convex hull, a box per part, or the exact triangles (static geometry only). Default none." },
                    "origin": { "type": "string", "enum": ["keep", "base"], "description": "'base' moves the model so the centre of its base is at the origin (a good pivot for placing props). Default keep." },
                    "scale": { "type": "number", "description": "Uniform scale (default 1; the app and Godot both work in metres)." },
                    "max_triangles": { "type": "integer", "description": "Triangle budget for the whole model. Dense parts are simplified to fit (the scene itself is not changed). The response reports triangles and source_triangles." },
                    "bake_texture": { "type": "boolean", "description": "Bake paint, procedural patterns, text and image layers into one texture embedded in the .glb. This keeps detail at low triangle budgets. Parts are simplified towards max_triangles, hidden faces are dropped (between parts only with merge) and the result uses UVs and a base colour texture. Identical parts share texture space. Shapes are never simplified past recognition, so a very small budget may not be reached (see warnings). The response reports textures, texture_size, texture_bytes and texels_per_metre." },
                    "texture_size": { "type": "integer", "description": "Largest side of the baked texture in pixels: 1024, 2048 (default) or 4096. A smaller texture is written when it holds all the painted detail." },
                    "root_name": { "type": "string", "description": "Name of the root node (default: the file name)." },
                    "target": { "type": "string", "enum": ["godot", "blender"], "description": "Which importer to write for. Default: godot when the path is inside a Godot project, otherwise plain glTF (right for Blender)." },
                    "all": { "type": "boolean", "description": "Export every visible part (the default when no parts are chosen)." },
                    "object_ids": { "type": "array", "items": { "type": "integer" }, "description": "Export only these parts, by id." },
                    "names": { "type": "array", "items": { "type": "string" }, "description": "Export only these parts, by name." },
                    "group": { "type": "string", "description": "Export only the parts named 'Group/…'." },
                    "selection": { "type": "boolean", "description": "Export only the current selection." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "import_model",
            "description": "Import a 3D file (.glb, .obj or .stl) into the scene. A file with several objects becomes a group of parts, 'Name/Part', with their own names, places, colours, roughness, metalness and glow; the response lists them. PNG images inside a .glb give each corner its colour, so fine detail on large faces is lost; other images are not read. Warnings say what was left out.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Source file path (.glb, .obj or .stl)." },
                    "name": { "type": "string", "description": "Name of the part, or of the group when there are several (default: the file name)." },
                    "scale": { "type": "number", "description": "Uniform scale (default 1). The app works in metres: use 0.001 for a file in millimetres, as most .stl files are." },
                    "merge": { "type": "boolean", "description": "Join everything into one part, with its colours painted on. Default false." }
                },
                "required": ["path"]
            }
        },
        {
            "name": "capture_viewport",
            "description": "Render the 3D scene from the current or specified camera angle to a PNG image file so the AI agent can visually inspect its 3D modeling, composition, proportions, lighting, and textures.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Destination PNG file path (defaults to 'rust_modeler_viewport.png' in the system temp folder)." },
                    "width": { "type": "integer", "minimum": 16, "maximum": 4096, "description": "Image width in pixels (default 960)." },
                    "height": { "type": "integer", "minimum": 16, "maximum": 4096, "description": "Image height in pixels (default 640)." },
                    "target": { "type": "array", "items": { "type": "number" }, "description": "Optional camera look-at target [x, y, z] override for the screenshot." },
                    "distance": { "type": "number", "description": "Optional camera orbit distance override." },
                    "yaw_deg": { "type": "number", "description": "Optional camera horizontal orbit angle in degrees." },
                    "pitch_deg": { "type": "number", "description": "Optional camera vertical orbit angle in degrees." },
                    "shading": { "type": "string", "enum": ["lit", "clay", "wireframe"], "description": "Optional shading mode override." },
                    "wireframe_overlay": { "type": "boolean", "description": "Optional wireframe overlay toggle." },
                    "show_grid": { "type": "boolean", "description": "Optional ground reference grid toggle." },
                    "frame": { "type": "string", "enum": ["scene", "selection", "object", "comment"], "description": "Aim and zoom the camera so this fills the image (keeps the current viewing direction; yaw_deg/pitch_deg still apply): the whole scene, the current selection, one part (object_id/name) or group, or a comment's region (comment_id). Use frame=comment for a close-up of what the user asked about. Naming a part or a group is enough for frame=object." },
                    "object_id": { "type": "integer" },
                    "name": { "type": "string" },
                    "group": { "type": "string", "description": "Frame every part named 'Group/…'." },
                    "comment_id": { "type": "integer" },
                    "padding": { "type": "number", "description": "Zoom margin for `frame`, default 1.25 (1.0 = tight)." }
                }
            }
        },
        {
            "name": "get_comments",
            "description": "Retrieve spatial comments left by the user on specific sections of the 3D model, including target object_id, 3D world/local anchor coordinates, surface normal, local bounding box, and selected face indices. A region of more than 256 faces comes with selected_faces_count instead of the list: select_comment_region selects it, and query_geometry then lists the faces. A comment with `library` is about a collection, folder or asset of the asset library instead, and library_note says how to answer it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_resolved": { "type": "boolean", "description": "Whether to include resolved comments (default false)." },
                    "include_drafts": { "type": "boolean", "description": "Also include comments the user has not sent yet (default false; do not act on drafts)." }
                }
            }
        },
        { "name":"mirror_object", "description":"Mirror a part across the plane through its local origin normal to `axis`. merge=true (default) adds the reflected half to the same mesh (build half a symmetric part, then mirror; the wall between the halves is removed and faces that are symmetric already are not doubled); merge=false creates a separate mirrored part.", "inputSchema":{"type":"object","properties":{"object_id":{"type":"integer"},"name":{"type":"string"},"axis":{"type":"string","enum":["x","y","z"]},"merge":{"type":"boolean"}}} },
        { "name":"array_object", "description":"Repeat a part `count` times. Each copy applies the step (rotate by rotation_deg about the part's local origin, or its pivot if it has one, scale, then move by `offset`, all in the part's local frame) to the previous one, so offset [1,0,0] makes a row and rotation_deg [0,30,0] with offset [0,0,0] makes a radial ring around the origin. merge=false (default) creates separate parts; merge=true combines them into one mesh, and solid copies that stand against each other (a row of planks, a grid of blocks) into one closed solid without walls inside.", "inputSchema":{"type":"object","properties":{"object_id":{"type":"integer"},"name":{"type":"string"},"count":{"type":"integer","minimum":2,"maximum":128},"offset":{"type":"array","items":{"type":"number"}},"rotation_deg":{"type":"array","items":{"type":"number"}},"scale":{"type":"number"},"merge":{"type":"boolean"},"instanced":{"type":"boolean","description":"Separate copies that share one shape, so that editing one changes them all (see instantiate_object)."}},"required":["count"]} },
        { "name":"add_lathe", "description":"Create a solid of revolution (vase, column, bowl, wheel, finial) by revolving a profile of [radius, height] points around the local Y axis. Points with radius 0 close the ends. Pass the profile as `profile` points, smooth with `curve`, or as `profile_commands`.", "inputSchema":{"type":"object","properties":{"profile":{"type":"array","items":{"type":"array","items":{"type":"number"}},"description":"[[radius, height], ...]. End with the first point again for a ring, such as a tyre or a frame."},"profile_commands":outline_commands(),"curve":curve("`profile`"),"curve_steps":{"type":"integer","minimum":1,"description":"Steps of every curved piece, default 8."},"segments":{"type":"integer"},"angle_deg":{"type":"number","description":"How far to turn, default 360. Negative turns the other way."},"cap":{"type":"boolean","description":"Make it solid up to the axis: flat caps on open ends, and cut faces when angle_deg is less than 360 (default true). Use false for a thin curved wall."},"name":{"type":"string"},"color":{"type":"array","items":{"type":"number"}},"position":{"type":"array","items":{"type":"number"}},"rotation_deg":{"type":"array","items":{"type":"number"}}}} },
        { "name":"add_sweep", "description":"Create a tube, rail, branch, cable, handle or molding by sweeping a cross-section along a 3D path. Use `radius`+`sides` for a round tube, or one of `profile` ([[x, y], ...]), `profile_shape` and `profile_commands` for another section. `curve` makes the path smooth. Supports closed loops, twist, tapering via end_scale and a changing thickness via scale_curve.", "inputSchema":{"type":"object","properties":{"path":{"type":"array","items":{"type":"array","items":{"type":"number"}},"description":"[[x, y, z], ...]. Corners are mitred, so straight pieces keep their full width."},"curve":curve("`path`"),"curve_steps":{"type":"integer","minimum":1,"description":"Steps of every curved piece of the path and the section, default 8."},"radius":{"type":"number","exclusiveMinimum":0},"sides":{"type":"integer"},"profile":{"type":"array","items":{"type":"array","items":{"type":"number"}}},"profile_curve":curve("`profile`"),"profile_shape":outline_shape(),"profile_commands":outline_commands(),"scale_curve":{"type":"array","items":{"type":"array","items":{"type":"number"}},"description":"[[t, scale], ...]: the size of the section at shares of the path's length from 0 to 1, instead of end_scale. A scale of 0 at an end makes a point."},"closed":{"type":"boolean"},"cap":{"type":"boolean"},"twist_deg":{"type":"number"},"end_scale":{"type":"number"},"name":{"type":"string"},"color":{"type":"array","items":{"type":"number"}},"position":{"type":"array","items":{"type":"number"}},"rotation_deg":{"type":"array","items":{"type":"number"}}},"required":["path"]} },
        { "name":"boolean", "description":"Constructive solid geometry between two closed parts: union, subtract (cut tool_object out of the target, e.g. windows, holes, grooves) or intersect. The target (object_id/name) receives the result in its own local space; the tool part is removed unless keep_tool=true. Works best on closed, watertight meshes of moderate size.", "inputSchema":{"type":"object","properties":{"object_id":{"type":"integer"},"name":{"type":"string"},"tool_object_id":{"type":"integer"},"operation":{"type":"string","enum":["union","subtract","intersect"]},"keep_tool":{"type":"boolean"}},"required":["tool_object_id","operation"]} },
        {"name": "query_geometry", "description": "Read real geometry instead of guessing from screenshots. Returns a part's world bounds and size plus, for its selected faces (default when any are selected), listed faces or the whole part: each face's index, world centre, world normal, area and corner count, and the connected regions those faces form with their bounds. Use it after select_comment_region to learn exactly where and how big the commented region is, and to find face indices for select_faces/edit_mesh. Read-only.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "scope": {"type": "string", "enum": ["object", "selection", "faces"]}, "faces": {"type": "array", "items": {"type": "integer"}, "description": "Explicit face indices (scope=faces)."}, "max_faces": {"type": "integer", "description": "Faces to list, default 60 (max 2000)."}, "offset": {"type": "integer", "description": "Skip this many faces first, for paging."}, "include_vertices": {"type": "boolean", "description": "Also return each listed face's corner positions and vertex indices."}}}},
        {"name": "measure", "description": "Measure between two parts (bounding boxes: per-axis gap where negative means overlap depth, centre distance and delta) or along a list of world points. Use it to check clearances, alignment and whether parts touch. Read-only.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "other_object_id": {"type": "integer"}, "points": {"type": "array", "items": {"type": "array", "items": {"type": "number"}}, "description": "[[x,y,z], ...] measures the polyline length instead."}}}},
        {"name": "check_mesh", "description": "Health check before finishing a revision. Per part (of more than 40, only those with issues, 40 at a time): watertight, inside-out winding, open boundary edges (holes), non-manifold edges, zero-area faces, number of connected pieces and volume, with the edit_mesh operation that fixes each issue. For the whole scene (no object given) also lists parts whose bounding boxes overlap and floating parts, which neither stand on the ground (y = 0) nor touch something that does, with the gap to the nearest part, plus `weight`: total triangles against a game budget, the heaviest parts and warnings when the model or a part is denser than a game asset should be. Read-only.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "offset": {"type": "integer", "minimum": 0, "description": "Skip this many parts with issues first, when there are too many for one answer. A part that was fixed is no longer counted."}, "triangle_budget": {"type": "integer", "description": "Triangle budget for the whole model (default 100000; a prop is usually under 20000)."}}}},
        {"name": "select_faces", "description": "Select faces the way a user would, without knowing indices in advance. Modes: indices (faces), all, none, box (min/max; with no object it selects across every visible part in world space), sphere (center, radius), connected (the whole connected piece containing seed_face), surface (flood fill from seed_face up to crease_deg), normal (faces pointing along `normal`, min_dot), similar (faces like the current selection by normal, area or color), path (from_face to to_face), invert, grow, shrink (steps). op = replace (default), add or subtract. Coordinates are world space unless space=local. The selection then drives edit_mesh, paint_faces, deform_object and scatter_object.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "mode": {"type": "string", "enum": ["indices", "all", "none", "box", "sphere", "connected", "surface", "normal", "similar", "path", "invert", "grow", "shrink"]}, "op": {"type": "string", "enum": ["replace", "add", "subtract"]}, "faces": {"type": "array", "items": {"type": "integer"}}, "min": {"type": "array", "items": {"type": "number"}}, "max": {"type": "array", "items": {"type": "number"}}, "center": {"type": "array", "items": {"type": "number"}}, "radius": {"type": "number"}, "seed_face": {"type": "integer"}, "crease_deg": {"type": "number"}, "normal": {"type": "array", "items": {"type": "number"}}, "min_dot": {"type": "number"}, "by": {"type": "string", "enum": ["normal", "area", "color"]}, "tolerance": {"type": "number", "description": "similar: degrees for normal (default 8), fraction for area (0.15), RGB distance for color (0.08)."}, "from_face": {"type": "integer"}, "to_face": {"type": "integer"}, "steps": {"type": "integer"}, "space": {"type": "string", "enum": ["world", "local"]}, "show_box": {"type": "boolean", "description": "mode=box without an object: also show the box in the user's viewport."}}, "required": ["mode"]}},
        {"name": "add_mesh", "description": "Create a part directly from vertices and polygon faces - use this instead of writing an .obj file and importing it. Faces are lists of 0-based vertex indices (triangles, quads or n-gons, counter-clockwise seen from outside). Inside-out closed meshes are flipped automatically. The result reports whether the mesh is watertight.", "inputSchema": {"type": "object", "properties": {"vertices": {"type": "array", "items": {"type": "array", "items": {"type": "number"}}, "description": "[[x,y,z], ...] in the part's local space."}, "faces": {"type": "array", "items": {"type": "array", "items": {"type": "integer"}}, "description": "[[i0,i1,i2,...], ...]"}, "vertex_colors": {"type": "array", "items": {"type": "array", "items": {"type": "number"}}, "description": "Optional [r,g,b] per vertex (multiplies `color`)."}, "name": {"type": "string"}, "color": {"type": "array", "items": {"type": "number"}}, "position": {"type": "array", "items": {"type": "number"}}, "rotation_deg": {"type": "array", "items": {"type": "number"}}, "scale": {"type": "array", "items": {"type": "number"}}, "flat_shading": {"type": "boolean"}, "fix_winding": {"type": "boolean"}}, "required": ["vertices", "faces"]}},
        {"name": "add_extrude", "description": "Extrude a 2D outline into a solid: floor plans, walls with windows, brackets, gears, letters, plates, any prism. Give the outline on the ground plane as one of `profile` ([[x,z], ...], convex or concave, either winding, do not repeat the first point), `profile_shape` or `profile_commands`; `holes` are cut through it. The solid rises along +Y by `height`. top_scale tapers the top (0.5 = half size, 0 = a point), twist_deg rotates it, bevel_size takes the edge off the top and the bottom.", "inputSchema": {"type": "object", "properties": {"profile": {"type": "array", "items": {"type": "array", "items": {"type": "number"}}}, "profile_shape": outline_shape(), "profile_commands": outline_commands(), "curve": curve("`profile` and of holes given as points"), "curve_steps": {"type": "integer", "minimum": 1, "description": "Steps of every curved piece, default 8."}, "holes": {"type": "array", "items": {}, "description": "Openings inside the outline, each [[x,z], ...] or an object like profile_shape. They must not touch the edge or each other."}, "bevel_size": {"type": "number", "minimum": 0, "description": "Width of a bevel around the top and the bottom, default 0."}, "bevel_segments": {"type": "integer", "minimum": 1, "maximum": 8, "description": "Steps of that bevel: 1 is flat (default), more are round."}, "height": {"type": "number"}, "top_scale": {"type": "number"}, "twist_deg": {"type": "number"}, "segments": {"type": "integer", "description": "Steps along the height (default 1, or 16 when twisting)."}, "cap": {"type": "boolean"}, "name": {"type": "string"}, "color": {"type": "array", "items": {"type": "number"}}, "position": {"type": "array", "items": {"type": "number"}}, "rotation_deg": {"type": "array", "items": {"type": "number"}}, "scale": {"type": "array", "items": {"type": "number"}}}, "required": ["height"]}},
        {"name": "add_loft", "description": "Skin a surface through cross-sections: hulls, bottles, fuselages, limbs, transitions between shapes. `sections` is a list of rings, each [[x,y,z], ...] in the same winding order and starting on the same side, listed from one end to the other. Rings with fewer points than the others get more. cap closes the ends; closed joins the last section back to the first.", "inputSchema": {"type": "object", "properties": {"sections": {"type": "array", "items": {"type": "array", "items": {"type": "array", "items": {"type": "number"}}}}, "curve": curve("every ring"), "curve_steps": {"type": "integer", "minimum": 1, "description": "Steps of every curved piece, default 6."}, "resample_points": {"type": "integer", "minimum": 3, "maximum": 512, "description": "Give every ring this many points, spread evenly."}, "cap": {"type": "boolean"}, "closed": {"type": "boolean"}, "name": {"type": "string"}, "color": {"type": "array", "items": {"type": "number"}}, "position": {"type": "array", "items": {"type": "number"}}, "rotation_deg": {"type": "array", "items": {"type": "number"}}, "scale": {"type": "array", "items": {"type": "number"}}}, "required": ["sections"]}},
        {"name": "add_sdf_mesh", "description": "Build one closed, organic shape from simple solids that melt into each other: characters, creatures, cushions, rocks, handles, anything with soft transitions. `sdf` is a tree: solids are joined by union, subtract and intersect, and `smooth_k` is how far (in metres) they blend, such as 0.1. Solids can have a `color`, which blends too. Sharp edges come out a little rounded; for boxes and prisms use the other tools. The part keeps the tree as its recipe.", "inputSchema": {"type": "object", "properties": {
            "sdf": {"type": "object", "additionalProperties": true, "properties": {"op": {"type": "string", "enum": crate::sdf::OPS.iter().map(|(op, _)| *op).collect::<Vec<_>>()}}, "required": ["op"], "description": format!("The tree, as in {{\"op\": \"union\", \"smooth_k\": 0.1, \"children\": [{{\"op\": \"sphere\", \"radius\": 0.4}}, {{\"op\": \"capsule\", \"a\": [0, 0, 0], \"b\": [0, 1, 0]}}]}}. Every `op` and its fields: {}. Solids also take `color` [r, g, b]; on a cutter it paints the cut.", crate::sdf::OPS.iter().map(|(op, fields)| format!("{op} ({fields})")).collect::<Vec<_>>().join("; "))},
            "resolution": {"type": "integer", "minimum": 12, "maximum": crate::voxel::VoxelGrid::MAX_RESOLUTION, "description": "Voxels along the longest side (default 48). Details thinner than one or two of them are lost."},
            "bounds_min": {"type": "array", "items": {"type": "number"}, "description": "Cut the shape off outside the box from here to `bounds_max`."},
            "bounds_max": {"type": "array", "items": {"type": "number"}, "description": "The other corner of that box."},
            "smooth_iterations": {"type": "integer", "minimum": 0, "maximum": 10, "description": "Relax the mesh this many times, which also shrinks it a little (default 0)."},
            "max_triangles": {"type": "integer", "minimum": 20, "description": "Simplify the mesh to at most this many triangles. Without it the default resolution gives about 10000, more than most parts need."},
            "name": {"type": "string"}, "color": {"type": "array", "items": {"type": "number"}, "description": "Colour of the part, or of the solids that have none when others do."}, "position": {"type": "array", "items": {"type": "number"}}, "rotation_deg": {"type": "array", "items": {"type": "number"}}, "scale": {"type": "array", "items": {"type": "number"}}
        }, "required": ["sdf"]}},
        {"name": "deform_object", "description": "Bend, twist, taper, roughen or reshape a part (or only its selected faces) along its own axes, at the size it has in the scene. bend curves it along `axis` by angle_deg, curling toward the `toward` axis; twist rotates progressively around `axis`; taper scales the cross-section from 1 at the start of `axis` to `factor` at the end; displace moves the surface in and out by noise, for rock, bark or dented metal; lattice pulls on a grid of handles around the part. Needs enough segments along the axis to deform smoothly - subdivide first if it looks faceted.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "mode": {"type": "string", "enum": ["bend", "twist", "taper", "displace", "lattice"]}, "axis": {"type": "string", "enum": ["x", "y", "z"], "description": "Axis that bend, twist and taper run along (default y)."}, "toward": {"type": "string", "enum": ["x", "y", "z"]}, "angle_deg": {"type": "number"}, "factor": {"type": "number"}, "amplitude": {"type": "number", "description": "For displace: how far the surface moves at most, in meters (default 0.1)."}, "frequency": {"type": "number", "exclusiveMinimum": 0, "description": "For displace: bumps per meter, roughly (default 2)."}, "octaves": {"type": "integer", "minimum": 1, "maximum": 8, "description": "For displace: layers of finer and finer noise (default 3)."}, "seed": {"type": "integer", "description": "For displace: another number gives other bumps."}, "resolution": {"type": "array", "items": {"type": "integer"}, "minItems": 3, "maxItems": 3, "description": "For lattice: handles along x, y and z, each 2 to 5 (default [2, 2, 2])."}, "points": {"type": "array", "items": {"type": "object", "properties": {"ijk": {"type": "array", "items": {"type": "integer"}, "minItems": 3, "maxItems": 3}, "delta": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3}}, "required": ["ijk", "delta"]}, "description": "For lattice: the handles to move, each {ijk: [0, 1, 0], delta: [dx, dy, dz]}; ijk counts from the lowest corner."}, "offsets": {"type": "array", "items": {"type": "array", "items": {"type": "number"}}, "description": "For lattice: [dx, dy, dz] of every handle instead, x fastest, then y, then z."}, "selected_only": {"type": "boolean", "description": "Only move the selected faces (default true when faces are selected)."}}, "required": ["mode"]}},
        {"name": "join_objects", "description": "Make one part out of several (object_ids or a group). It keeps the id, place and material of the first; the others are removed. Colours and texture layers stay. Overlapping walls stay inside: use boolean union to merge solids into one clean surface.", "inputSchema": {"type": "object", "properties": {"object_ids": {"type": "array", "items": {"type": "integer"}, "description": "The parts to join; the first one stays."}, "group": {"type": "string", "description": "Join every part of this group instead."}, "new_name": {"type": "string", "description": "A new name for the joined part."}}}},
        {"name": "separate_object", "description": "Make several parts out of one. mode loose (default) makes every loose piece a part; mode selected splits off the selected faces. The first piece keeps the id, and all keep the place and the material.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "mode": {"type": "string", "enum": ["loose", "selected"], "description": "What to split: every loose piece, or the selected faces."}, "new_name": {"type": "string", "description": "A name for the new parts, numbered when there are several. The name of the part if left out."}}}},
        {"name": "update_part_recipe", "description": "Change the sizes of a part made by add_primitive, add_extrude, add_lathe, add_sweep, add_loft, add_sdf_mesh or a script without building it again: `params` are the arguments of that tool or the parameters of the script, and only the ones you pass change. Its modifiers are applied again. get_scene_info shows the recipe of every part that still has one (the code of a script when you ask for that part alone); editing, painting or sculpting a mesh ends it.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "params": {"type": "object", "description": "The arguments to change, such as {height: 2}. null takes one out."}, "kind": {"type": "string", "enum": ["primitive", "extrude", "lathe", "sweep", "loft", "sdf", "script"], "description": "Make the part with another generator. `params` then needs everything that one needs."}, "code": {"type": "string", "description": "Another script, for a part that a script makes (see run_geometry_script). It keeps the parameters."}, "replace": {"type": "boolean", "description": "Forget the arguments that are not in `params` (default false)."}}}},
        {"name": "set_modifiers", "description": "Give a part a list of modifiers that are applied in order and can be changed later, such as a bevel, an array or a hole. Works on any part. They stay up to date: bevels keep their width when the part is scaled, and a `boolean` follows the part it cuts with (hide that one with transform_object visible: false). Replaces the whole list; an empty one shows the part without any.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "modifiers": {"type": "array", "items": modifier(), "description": modifier()["description"]}}, "required": ["modifiers"]}},
        {"name": "add_modifier", "description": "Add one modifier to the list of a part, see set_modifiers.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "modifier": modifier(), "index": {"type": "integer", "description": "Where in the list, from 0. At the end if left out."}}, "required": ["modifier"]}},
        {"name": "remove_modifier", "description": "Take one modifier of a part back; the others stay.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "index": {"type": "integer", "description": "Which one in the list, from 0."}}, "required": ["index"]}},
        {"name": "apply_modifiers", "description": "Make the part a plain mesh as it looks now. Its recipe and modifiers cannot be changed after that.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}}}},
        {"name": "set_parent", "description": "Make parts move, turn, scale and hide with another one: wheels with a car, a door with its frame, a lamp with a table. Positions stay in world space: give the place where a part really is, also when it moves with another. Leave `parent_id` out, or pass null, to detach parts.", "inputSchema": {"type": "object", "properties": {
            "object_id": {"type": "integer"}, "name": {"type": "string"},
            "group": {"type": "string", "description": "Every part named 'Group/…'. The parent can be one of them."},
            "object_ids": {"type": "array", "items": {"type": "integer"}, "description": "These parts, by id."},
            "parent_id": {"type": "integer", "description": "The part to move with."},
            "keep_world_transform": {"type": "boolean", "description": "true (default): the parts stay where they are. false: the position, rotation and scale they have now count from the parent, so [1, 0, 0] becomes one metre along its x axis."}
        }}},
        {"name": "set_pivot", "description": "Set the point that a part turns and scales around, such as the hinge of a door or the axle of a wheel: then `rotation_deg` swings it. The part's `position` is where its pivot is from now on.", "inputSchema": {"type": "object", "properties": {
            "object_id": {"type": "integer"}, "name": {"type": "string"},
            "pivot": {"type": "array", "items": {"type": "number"}, "description": "The point [x, y, z] in the part's own space, as in local_bounds_min and local_bounds_max of get_scene_info."},
            "preset": {"type": "string", "enum": ["center", "bottom_center", "top_center", "origin"], "description": "A point of the part's own box instead, or the origin of its mesh."},
            "keep_world_position": {"type": "boolean", "description": "true (default): the part stays where it is. false: its `position` stays the same, so the part moves to have its new pivot there."}
        }}},
        {"name": "instantiate_object", "description": "Make linked copies of a part. They share one shape: editing, painting or remeshing any of them, or changing its recipe, changes them all. Place, colour, material and texture layers stay their own. Use it for what repeats, such as wheels, windows or chairs, and make_unique for the one that should differ. For rows, rings and copies on a surface see `instanced` of array_object and scatter_object.", "inputSchema": {"type": "object", "properties": {
            "object_id": {"type": "integer"}, "name": {"type": "string", "description": "With object_id: a name for the copies. Without: the part to copy."},
            "count": {"type": "integer", "minimum": 1, "maximum": 256, "description": "How many copies to make (default 1)."},
            "position": {"type": "array", "items": {"type": "number"}, "description": "Where the first copy goes. Default: one `offset` from the original."},
            "offset": {"type": "array", "items": {"type": "number"}, "description": "From one copy to the next [dx, dy, dz] (default [0.6, 0, 0.6])."},
            "rotation_deg": {"type": "array", "items": {"type": "number"}}, "scale": {"type": "array", "items": {"type": "number"}, "description": "Default: as the original."}, "color": {"type": "array", "items": {"type": "number"}},
            "parent_id": {"type": "integer", "description": "The part that the copies move with. Default: the one that the original moves with."}
        }}},
        {"name": "make_unique", "description": "Give linked copies (see instantiate_object) a shape of their own, so that editing them no longer changes the others.", "inputSchema": {"type": "object", "properties": {
            "object_id": {"type": "integer"}, "name": {"type": "string"},
            "group": {"type": "string", "description": "Every part named 'Group/…'."},
            "object_ids": {"type": "array", "items": {"type": "integer"}, "description": "These parts, by id."}
        }}},
        {"name": "run_geometry_script", "description": "Make one or many parts with a small script, for what needs loops, formulas or chance: spiral stairs, fences, gear trains, shelves, cables. `return` a mesh for one part, or `emit(name, mesh, {color, metallic, position, ...})` every part of a model; with `group` they are one undo step and one group. A script that makes one part is its recipe: update_part_recipe changes its `params` or `code`. A script only sees its parameters, never files or the scene.", "inputSchema": {"type": "object", "properties": {
            "code": {"type": "string", "description": format!("The script. `let a = 1` (then `a = 2`, `a += 1`), `fn leg(x) {{ return ... }}`, `if/else`, `for i in 0..5`, `for p in list`, `while`, `break`, lists `[1, 2]` with `.push(v)`, maps `{{a: 1}}`, `+ - * / %` also for vectors, `// comment`, PI, TAU. Meshes never change: write `m = m.rotate(0, 45, 0)`. Lengths are in metres and Y is up; extrude takes [x, z] points and goes up from 0, lathe takes [radius, y]. {}", crate::script::reference())},
            "params": {"type": "object", "description": "Values for the script, which reads them with `param(\"width\", 2)` or `params.width`."},
            "name": {"type": "string", "description": "A name for the mesh that the script returns."},
            "color": {"type": "array", "items": {"type": "number"}, "description": "The colour of the mesh that the script returns. emit has options for this."},
            "group": {"type": "string", "description": "Put all parts in this group, such as 'Stairs'."},
            "clear_group": {"type": "boolean", "description": "Make the group again: parts with the same name keep their id, comments and material, and parts that the script no longer makes are removed. They go back to where the script puts them, so pass `position` again."},
            "parametric": {"type": "boolean", "description": "Keep the script as the recipe of the part. True by default if it makes one part."},
            "position": {"type": "array", "items": {"type": "number"}}, "rotation_deg": {"type": "array", "items": {"type": "number"}}, "scale": {"type": "array", "items": {"type": "number"}}
        }, "required": ["code"]}},
        {"name": "align_object", "description": "Move a part so its bounding box lines up with another part's (world axes). Per axis give one of: min, center, max (align that side), after / before (place it just outside the target's far / near side, e.g. y=after stacks it on top), or ground (rest on 0, no target needed). `gap` adds clearance. Pass group or object_ids to move several parts as one, and target_group to line up with a whole group, e.g. a lamp on a table.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "group": {"type": "string", "description": "Move every part named 'Group/…' together."}, "object_ids": {"type": "array", "items": {"type": "integer"}, "description": "Move these parts together, by id."}, "target_object_id": {"type": "integer"}, "target_group": {"type": "string", "description": "Line up with the box around this whole group instead of one part."}, "x": {"type": "string", "enum": ["min", "center", "max", "before", "after", "ground"]}, "y": {"type": "string", "enum": ["min", "center", "max", "before", "after", "ground"]}, "z": {"type": "string", "enum": ["min", "center", "max", "before", "after", "ground"]}, "gap": {"type": "number"}}}},
        {"name": "scatter_object", "description": "Spread copies of a part over another part's surface: leaves, rocks, rivets, grass, roof tiles, studs. Copies are placed at random, area-weighted points on the target (only its selected faces when it has a selection), stood along the surface normal with a random spin. The same seed always gives the same layout. merge=true (default) makes one new part; the source part is kept.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "target_object_id": {"type": "integer"}, "count": {"type": "integer"}, "seed": {"type": "integer"}, "scale": {"type": "number"}, "scale_min": {"type": "number"}, "scale_max": {"type": "number"}, "align_to_normal": {"type": "boolean"}, "random_yaw": {"type": "boolean"}, "offset": {"type": "number", "description": "Lift along the surface normal."}, "min_normal_y": {"type": "number", "description": "Only faces whose world normal Y is at least this (0.5 = upward-facing surfaces)."}, "selected_only": {"type": "boolean"}, "merge": {"type": "boolean"}, "instanced": {"type": "boolean", "description": "Separate copies that share the shape of the source part, so that editing one changes them all (see instantiate_object)."}}, "required": ["target_object_id"]}},
        {"name": "paint_faces", "description": "Give specific faces their own colour (the selected faces, or `faces`) without splitting the part: 'make these panels darker', trim, stripes, a coloured band. The boundary stays crisp. color is the final RGB (0..1); blend < 1 mixes with the existing colour. Note set_material bake_ao/reset_vertex_colors repaint vertex colours, so bake first and paint after.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "faces": {"type": "array", "items": {"type": "integer"}}, "color": {"type": "array", "items": {"type": "number"}}, "blend": {"type": "number"}, "exact": {"type": "boolean", "description": "Default true: `color` is the final colour. False multiplies the part's base colour instead."}}, "required": ["color"]}},
        {"name": "set_texture", "description": "Put an image or a line of text on a part WITHOUT adding geometry: book titles, labels, signs, posters, dials, logos. The image is projected onto one side of the part, so the mesh can stay a plain box. Give text (drawn to fit; \\n for a new line) or image_path (a PNG). Place it with side (of the part's bounding box, seen from outside), or on the selected faces (no side), optionally narrowed with region, or with an explicit origin/u/v rectangle in the part's local space. Up to 4 layers per part; reusing a layer name replaces it; clear: true removes layers. Use this instead of subdividing a part to paint detail.", "inputSchema": {"type": "object", "properties": {"object_id": {"type": "integer"}, "name": {"type": "string"}, "text": {"type": "string", "description": "Text to draw, as large as fits: Latin, Greek and Cyrillic letters and common signs. For others use image_path."}, "text_color": {"type": "array", "items": {"type": "number"}, "description": "Text RGB 0..1 (default off-white)."}, "background": {"type": "array", "items": {"type": "number"}, "description": "RGB 0..1 behind the text. Omit for a transparent background so the part's own colour shows."}, "bold": {"type": "boolean"}, "padding": {"type": "number", "description": "Empty border as a fraction of the shorter side (default 0.12)."}, "resolution": {"type": "integer", "description": "Pixels along the longer side of a text image (default 512)."}, "image_path": {"type": "string", "description": "PNG file to use instead of text."}, "side": {"type": "string", "enum": ["front", "back", "left", "right", "top", "bottom"], "description": "Side of the part's local bounding box: front = +Z, right = +X, top = +Y."}, "region": {"type": "array", "items": {"type": "number"}, "description": "[left, top, right, bottom] as fractions of the side or selection rectangle, e.g. [0.1, 0.2, 0.9, 0.5]."}, "rotate_deg": {"type": "integer", "enum": [0, 90, 180, 270], "description": "Clockwise quarter turns, e.g. 90 for a title running down a book spine."}, "fit": {"type": "string", "enum": ["stretch", "contain"], "description": "contain keeps an image's proportions, centred (default stretch)."}, "origin": {"type": "array", "items": {"type": "number"}, "description": "Explicit rectangle: top-left corner in local space (with u and v)."}, "u": {"type": "array", "items": {"type": "number"}, "description": "Top edge vector (direction and length)."}, "v": {"type": "array", "items": {"type": "number"}, "description": "Left edge vector, pointing down the image."}, "depth": {"type": "number", "description": "How far behind and in front of the image plane it reaches. Raise it for a curved surface."}, "opacity": {"type": "number"}, "layer": {"type": "string", "description": "Layer name (default: the text). Reuse it to replace that layer."}, "clear": {"type": "boolean", "description": "Remove all layers, or only `layer`."}}}},
        {"name": "capture_views", "description": "Render several camera angles into one contact-sheet PNG in a single call (default: iso, front, right, top), framed on the whole scene, the selection, one part or a comment's region. Faster and more reliable for verifying proportions than repeated capture_viewport calls. Views: front, back, left, right, top, bottom, iso, iso_front_left, iso_back_right, iso_back_left. The result lists which view is in which cell. Read-only.", "inputSchema": {"type": "object", "properties": {"path": {"type": "string"}, "views": {"type": "array", "items": {"type": "string"}}, "object_id": {"type": "integer"}, "name": {"type": "string"}, "frame": {"type": "string", "enum": ["scene", "selection", "object", "comment"], "description": "Aim the camera so this fills the image: the whole scene, the current selection, one part (object_id/name) or group, or a comment's region (comment_id). Naming a part or a group is enough for frame=object."}, "group": {"type": "string", "description": "Frame every part named 'Group/…'."}, "comment_id": {"type": "integer"}, "padding": {"type": "number", "description": "Zoom margin, default 1.15 (1.0 = tight)."}, "cell_width": {"type": "integer"}, "cell_height": {"type": "integer"}, "orthographic": {"type": "boolean"}, "show_grid": {"type": "boolean"}}}},
        {"name": "batch", "description": "Run many tool calls, at most 200, in one round trip: {commands: [{tool, args}, ...]}. Use it for long build sequences (dozens of add/transform/material calls). A failure stops the batch and undoes all of it, unless stop_on_error=false, which skips the failed commands and keeps the rest. Returns every command's result. Cannot contain batch, wait_for_feedback or launch_gui_window.", "inputSchema": {"type": "object", "properties": {"commands": {"type": "array", "items": {"type": "object", "properties": {"tool": {"type": "string"}, "args": {"type": "object"}}, "required": ["tool"]}}, "stop_on_error": {"type": "boolean"}}, "required": ["commands"]}},
        {
            "name": "wait_for_feedback",
            "description": "Block until the user sends comments, replies in a thread, reopens a comment, or accepts, reverts or asks for changes on a revision, then return the open comments with `feedback_batch`. `last_review` tells what they decided about your newest revision; a revision reverted without a `change_request` was not wanted, so ask before trying again. `awaits_agent` marks comments where the last word is the user's. Use it to work in a loop: wait, edit inside a revision, finish_revision, then wait again passing the last feedback_batch as since_batch. Without since_batch it returns immediately if open comments are already waiting. Keep the loop going until the user tells you to stop: woke=false only means that nothing came yet, so call again without telling the user. window_closed=true means that they closed the app and you can stop.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "since_batch": { "type": "integer", "description": "The feedback_batch you last handled; wait for a newer one." },
                    "timeout_seconds": { "type": "number", "description": "Maximum wait, at most 3600. Leave it out: the default is what your program allows." }
                }
            }
        },
        {
            "name": "request_changes",
            "description": "Revert a revision that is ready for review and reopen its comments with the user's notes as a reply (what the GUI's 'Request changes' button does).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "revision_id": { "type": "integer" },
                    "notes": { "type": "string", "description": "What should be different next time." }
                },
                "required": ["revision_id"]
            }
        },
        {
            "name": "send_comments",
            "description": "Send all draft comments to the agent as one feedback batch (what the GUI's 'Send to agent' button does).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "select_comment_region",
            "description": "Select the target object and restore the exact highlighted face selection associated with a user comment so you can run edit_mesh (extrude, inset, translate_selected, scale_selected, delete_selected) or sculpt_stroke directly on that section.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "comment_id": { "type": "integer", "description": "ID of the comment whose selected section should be activated." },
                    "focus_camera": { "type": "boolean", "description": "Whether to center the viewport camera on the comment's 3D pin (default true)." }
                },
                "required": ["comment_id"]
            }
        },
        {
            "name": "resolve_comment",
            "description": "Mark a user's spatial comment as resolved (or reopened) and attach an AI agent reply explaining the 3D changes made.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "comment_id": { "type": "integer", "description": "ID of the comment to resolve." },
                    "resolved": { "type": "boolean", "description": "True to mark resolved (default true), false to reopen." },
                    "reply": { "type": "string", "description": "Summary of the 3D modifications performed by the AI agent." }
                },
                "required": ["comment_id"]
            }
        },
        {
            "name": "library_list",
            "description": "List the asset library: reusable models shared by every scene. It has collections, such as one for each game, and a collection has folders and assets. A folder is written as a path: 'Castle game/Props/Lighting'. Each asset reports the collections it is in, part and face counts, size, thumbnail path and its 'asset' reference (Section/Subsection/Name), which says where its files are kept on disk. The user does not see sections.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "section": { "type": "string", "description": "Only list this section." },
                    "collection": { "type": "string", "description": "Only list assets in this collection, or in a folder of it: 'Castle game/Props'." },
                    "search": { "type": "string", "description": "Only list assets whose name, description or tags contain this text." }
                }
            }
        },
        {
            "name": "library_show",
            "description": "Open the full asset library view in the GUI so the user can browse the previews.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "library_save_asset",
            "description": "Save scene parts to the asset library as one reusable asset. Pass all: true to save the whole model (every visible part) as a single asset, or choose parts with object_ids, names or group; with none of those, the current selection is saved. The asset's base centre becomes its origin. The scene is not changed.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Asset name, e.g. 'Oak chair'." },
                    "section": { "type": "string", "description": "Where the files go on disk, e.g. 'Furniture' (default: the collection's name, or 'General'). Best left out: the user sees collections, not sections." },
                    "subsection": { "type": "string", "description": "Subsection inside the section, e.g. 'Chairs' (default 'General'). Created if missing." },
                    "all": { "type": "boolean", "description": "Save the whole model: every visible part, as one asset." },
                    "object_ids": { "type": "array", "items": { "type": "integer" }, "description": "Parts to save, by id." },
                    "names": { "type": "array", "items": { "type": "string" }, "description": "Parts to save, by name." },
                    "group": { "type": "string", "description": "Save every part named 'Group/…', e.g. 'Chair'." },
                    "description": { "type": "string", "description": "Optional note shown in the library." },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Optional search tags." },
                    "collection": { "type": "string", "description": "Put the asset in this collection, or in a folder of it: 'Castle game/Props'. Created if missing." },
                    "overwrite": { "type": "boolean", "description": "Replace an asset with the same name (default false). It stays in its collections, and keeps its description and tags unless you give new ones." },
                    "thumbnail": { "type": "boolean", "description": "Render a thumbnail (default true)." }
                },
                "required": ["name"]
            }
        },
        {
            "name": "library_insert_asset",
            "description": "Add a copy of a library asset to the scene. Its parts are named 'AssetName/Part' (a number is added when that group already exists) and one undo step removes them.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "asset": { "type": "string", "description": "'Section/Subsection/Name' from library_list, or just the name when it is unique." },
                    "position": { "type": "array", "items": { "type": "number" }, "description": "World [x, y, z] where the centre of the asset's base goes (default origin)." },
                    "rotation_y_deg": { "type": "number", "description": "Turn around the vertical axis in degrees (default 0)." },
                    "scale": { "type": "number", "description": "Uniform scale factor (default 1)." }
                },
                "required": ["asset"]
            }
        },
        {
            "name": "library_export",
            "description": "Export library assets as .glb files for Godot or Blender into 'directory', one file per asset. A collection is written with its own folders, anything else under section/subsection folders. For Godot, point it inside the project (e.g. <project>/assets/library): files use snake_case names, parts are merged by material, and the response lists each res:// path; Godot re-imports a file when it is exported again. Without 'asset', every asset (or the given collection / section / subsection) is exported.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "directory": { "type": "string", "description": "Folder to export into (created if missing)." },
                    "asset": { "type": "string", "description": "Export only this asset: 'Section/Subsection/Name', or a unique name." },
                    "assets": { "type": "array", "items": { "type": "string" }, "description": "Exact asset references to export in one request. Use instead of asset, section or subsection." },
                    "section": { "type": "string", "description": "Export only this section." },
                    "subsection": { "type": "string", "description": "Export only this subsection." },
                    "collection": { "type": "string", "description": "Export only the assets in this collection, or in a folder of it, into the collection's own folders: castle_game/props/torch.glb." },
                    "target": { "type": "string", "enum": ["godot", "blender"], "description": "godot (default): snake_case files, merged parts, optional collision. blender: original names, every part its own object." },
                    "collision": { "type": "string", "enum": ["none", "box", "convex", "part_boxes", "mesh"], "description": "Godot only: collision nodes the importer turns into a StaticBody3D. Default none." },
                    "merge": { "type": "boolean", "description": "Join parts that share a material (default true for godot, false for blender)." },
                    "scale": { "type": "number", "description": "Uniform scale (default 1)." },
                    "max_triangles": { "type": "integer", "description": "Triangle budget per asset; dense parts are simplified to fit. The stored asset is not changed." },
                    "bake_texture": { "type": "boolean", "description": "Bake each asset's paint, procedural patterns, text and image layers into one texture embedded in its .glb. This keeps detail at low triangle budgets. Hidden faces are dropped." },
                    "texture_size": { "type": "integer", "description": "Largest side of the baked texture in pixels: 1024, 2048 (default) or 4096. A smaller one is written when it holds all the detail." }
                },
                "required": ["directory"]
            }
        },
        {
            "name": "library_create_section",
            "description": "Create a section, or a subsection inside it: a place on disk for the files of assets. To group assets for the user, use library_edit_collection.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "section": { "type": "string", "description": "Section name." },
                    "subsection": { "type": "string", "description": "Subsection to create inside the section." }
                },
                "required": ["section"]
            }
        },
        {
            "name": "library_move_asset",
            "description": "Rename a library asset, and/or move its files to another section/subsection. It stays in its collections; library_edit_collection changes those. Omitted fields keep their current value.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "asset": { "type": "string", "description": "'Section/Subsection/Name', or just the name when it is unique." },
                    "section": { "type": "string", "description": "Destination section (created if missing)." },
                    "subsection": { "type": "string", "description": "Destination subsection (created if missing)." },
                    "name": { "type": "string", "description": "New asset name." }
                },
                "required": ["asset"]
            }
        },
        {
            "name": "library_delete_asset",
            "description": "Remove an asset from the library. Its files move to the library's .trash folder, so the user can recover them. Only do this when the user asks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "asset": { "type": "string", "description": "'Section/Subsection/Name', or just the name when it is unique." }
                },
                "required": ["asset"]
            }
        },
        {
            "name": "library_delete_section",
            "description": "Delete an empty library subsection, or a section that holds no assets.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "section": { "type": "string", "description": "Section name." },
                    "subsection": { "type": "string", "description": "Delete only this subsection." }
                },
                "required": ["section"]
            }
        },
        {
            "name": "library_edit_collection",
            "description": "Create a collection in the asset library, put assets in it, take assets out, or rename it. A collection holds the assets that belong together, such as everything for one game. Give it folders to keep a larger one in order, such as 'Castle game/Props/Lighting'. An asset can be in several collections, but in one folder of each: adding it to another folder moves it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "collection": { "type": "string", "description": "Collection, or a folder in it: 'Castle game/Props'. Created if missing, unless you pass remove or new_name." },
                    "add": { "type": "array", "items": { "type": "string" }, "description": "Assets to put in it: 'Section/Subsection/Name', or just the name when it is unique." },
                    "remove": { "type": "array", "items": { "type": "string" }, "description": "Assets to take out of it. They stay in the library, and out of a folder they stay in the collection." },
                    "new_name": { "type": "string", "description": "New name for the collection, or for the last folder of the path." }
                },
                "required": ["collection"]
            }
        },
        {
            "name": "library_delete_collection",
            "description": "Delete a collection, whose assets stay in the library, or a folder of it, whose assets move up one level. Only do this when the user asks.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "collection": { "type": "string", "description": "Collection, or a folder in it: 'Castle game/Props'." }
                },
                "required": ["collection"]
            }
        }
    ])
}

/// Runs the stdio JSON-RPC 2.0 MCP Server loop.
pub fn run_mcp_stdio_server() {
    // `execute_headless` reads the live scene before every command.
    let mut fallback_scene = Scene::default();
    let mut fallback_camera = OrbitCamera::default();
    let mut fallback_history = UndoHistory::default();
    let mut fallback_ui = UiState::default();
    let mut fallback_shading = ViewportShading::StudioLit;
    let mut fallback_wire = false;
    let mut fallback_grid = true;

    // Reading in a thread of its own keeps the server awake while an agent waits for feedback.
    let (sender, messages) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(io::stdin().lock());
        while let Some(message) = read_jsonrpc_message(&mut reader) {
            if sender.send(message).is_err() {
                break;
            }
        }
    });
    serve(&messages, &mut io::stdout(), launch_gui_if_needed, |req| {
        ask_editor(req, |req| {
            execute_headless(
                req,
                &mut fallback_scene,
                &mut fallback_camera,
                &mut fallback_history,
                &mut fallback_ui,
                &mut fallback_shading,
                &mut fallback_wire,
                &mut fallback_grid,
            )
        })
    });
}

/// Send a call to the open window, or to `headless` when there is none.
pub fn ask_editor(req: &IpcRequest, headless: impl FnOnce(&IpcRequest) -> IpcResponse) -> IpcResponse {
    let live = send_to_live_gui(req);
    let window = live.is_some();
    let mut response = live.unwrap_or_else(|| headless(req));
    // Someone who waits for the user has to know when the window is gone.
    if req.tool == "get_feedback_state" && let Some(data) = response.data.as_object_mut() {
        data.insert("window".into(), json!(window));
    }
    response
}

/// Answer an agent until its program closes the connection.
fn serve(
    messages: &Receiver<(Value, bool)>,
    out: &mut impl Write,
    launch: impl Fn() -> IpcResponse,
    mut call: impl FnMut(&IpcRequest) -> IpcResponse,
) {
    let mut listener = Listener::default();
    let mut framed = false;
    loop {
        let next = if listener.is_waiting() {
            messages.recv_timeout(crate::listen::POLL)
        } else {
            messages.recv().map_err(|_| RecvTimeoutError::Disconnected)
        };
        let msg = match next {
            Ok((msg, content_length)) => {
                framed = content_length;
                Some(msg)
            }
            Err(RecvTimeoutError::Timeout) => None,
            // The session has ended; nobody would read the answer.
            Err(RecvTimeoutError::Disconnected) => return,
        };
        match msg {
            Some(msg) => {
                if let Some(response) = answer(&msg, &mut listener, &launch, &mut call) {
                    write_jsonrpc_message(out, &response, framed);
                }
            }
            None => {
                if let Some((id, response)) = listener.poll(&mut call) {
                    write_jsonrpc_message(out, &tool_result(&id, "wait_for_feedback", &response, None), framed);
                } else if let Some(progress) = listener.sign_of_life() {
                    write_jsonrpc_message(out, &progress, framed);
                }
            }
        }
    }
}

/// The answer to one message, or `None` when there is nothing to say (yet).
fn answer(
    msg: &Value,
    listener: &mut Listener,
    launch: impl Fn() -> IpcResponse,
    call: &mut impl FnMut(&IpcRequest) -> IpcResponse,
) -> Option<Value> {
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = &msg["params"];
    // Notifications have no "id" and expect no response
    let Some(req_id) = msg.get("id") else {
        if method == "notifications/cancelled" {
            listener.cancel(&params["requestId"]);
        }
        return None;
    };
    let result = match method {
        "initialize" => {
            listener.connected(params);
            json!({
                "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2024-11-05"),
                "capabilities": {
                    "tools": { "listChanged": false },
                    "prompts": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "rust-modeler-mcp",
                    "version": "0.1.0"
                },
                "instructions": crate::mcp_content::INSTRUCTIONS
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": crate::mcp_content::tools_with_hints() }),
        "prompts/list" => json!({ "prompts": crate::listen::prompts() }),
        "prompts/get" => match crate::listen::prompt(params["name"].as_str().unwrap_or("")) {
            Some(prompt) => prompt,
            None => return Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32602, "message": "There is no such prompt" }
            })),
        },
        "tools/call" => {
            let req = IpcRequest {
                tool: params["name"].as_str().unwrap_or("").to_string(),
                args: params.get("arguments").cloned().unwrap_or_else(|| json!({})),
            };
            if req.tool == "wait_for_feedback" {
                // Answered by `serve`, once there is something to say.
                let (id, replaced) = listener.start(req_id.clone(), params)?;
                return Some(tool_result(&id, &req.tool, &replaced, None));
            }
            let response = run_tool_with(&req, &launch, call);
            let next = listener.after(&req, &response);
            return Some(tool_result(req_id, &req.tool, &response, next));
        }
        _ => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") }
            }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": req_id, "result": result }))
}

/// What a tool answered, with its pictures and what the agent should do next.
fn tool_result(id: &Value, tool: &str, response: &IpcResponse, next: Option<String>) -> Value {
    let mut payload = json!({ "ok": response.ok, "message": response.message, "data": response.data });
    if let Some(next) = next {
        payload["next"] = json!(next);
    }
    let mut content = vec![json!({ "type": "text", "text": crate::mcp_content::compact(payload) })];
    content.extend(crate::mcp_content::pictures(tool, response));
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": { "content": content, "isError": !response.ok }
    })
}

/// Run one tool call from an agent. `--mcp` and `--cmd` both go through here, so they offer the
/// same tools.
///
/// Launching the window and waiting for feedback happen in this process, since the editor's
/// dispatcher has neither. Every other tool goes to `call`: the live editor or the headless scene.
pub fn run_tool(req: &IpcRequest, call: impl FnMut(&IpcRequest) -> IpcResponse) -> IpcResponse {
    run_tool_with(req, launch_gui_if_needed, call)
}

/// `run_tool` with the launcher passed in, because in a test the real one would start the test
/// binary again.
fn run_tool_with(
    req: &IpcRequest,
    launch: impl FnOnce() -> IpcResponse,
    mut call: impl FnMut(&IpcRequest) -> IpcResponse,
) -> IpcResponse {
    match req.tool.as_str() {
        "launch_gui_window" => launch(),
        "wait_for_feedback" => crate::listen::wait_for_feedback(&req.args, call),
        _ => call(req),
    }
}

fn launch_gui_if_needed() -> IpcResponse {
    // Check if GUI is already listening on IPC socket
    let ping_req = IpcRequest {
        tool: "get_scene_info".to_string(),
        args: json!({}),
    };
    if let Some(resp) = send_to_live_gui(&ping_req) {
        return IpcResponse::success(
            "3D Modeler GUI window is already running and connected via live IPC.",
            resp.data,
        );
    }

    let exe: std::path::PathBuf = std::env::current_exe()
        .map(|p| {
            let s = p.to_string_lossy();
            if let Some(stripped) = s.strip_suffix(" (deleted)") {
                std::path::PathBuf::from(stripped)
            } else {
                p
            }
        })
        .unwrap_or_else(|_| {
            format!("target/debug/rust_modeler{}", std::env::consts::EXE_SUFFIX).into()
        });
    let mut cmd = Command::new(&exe);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP: avoid a spare console window and
        // keep the GUI alive independently of the MCP host's console group.
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A group of its own: Ctrl+C in the agent's terminal must not close the window as well.
        cmd.process_group(0);
    }
    start_window(cmd, || send_to_live_gui(&ping_req))
}

/// Starts the window and waits a little for it to answer.
fn start_window(mut cmd: Command, ping: impl Fn() -> Option<IpcResponse>) -> IpcResponse {
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(e) => return IpcResponse::error(format!("Failed to spawn GUI process: {e}")),
    };
    let pid = child.id();
    let mut response = None;
    for _ in 0..25 {
        std::thread::sleep(Duration::from_millis(100));
        if let Some(live) = ping() {
            let message = format!("Launched 3D Modeler GUI window (PID {pid}) and connected live IPC.");
            response = Some(IpcResponse::success(message, live.data));
            break;
        }
        if let Ok(Some(status)) = child.try_wait() {
            return IpcResponse::error(format!(
                "The window closed again right away ({status}). It needs a display and a graphics driver. The modelling tools also work without it"
            ));
        }
    }
    // Collect it when it closes, or it stays in the process list for as long as this server runs.
    std::thread::spawn(move || child.wait());
    response.unwrap_or_else(|| {
        IpcResponse::success(format!("Spawned 3D Modeler GUI process (PID {pid})."), json!({ "pid": pid }))
    })
}

/// Serialize headless read/modify/write transactions across CLI and MCP processes.
#[allow(clippy::too_many_arguments)]
pub fn execute_headless(
    req: &IpcRequest,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    history: &mut UndoHistory,
    ui: &mut UiState,
    shading: &mut ViewportShading,
    wire: &mut bool,
    grid: &mut bool,
) -> IpcResponse {
    let folder = crate::project::data_dir();
    execute_headless_in(&folder, req, scene, camera, history, ui, shading, wire, grid)
}

#[allow(clippy::too_many_arguments)]
fn execute_headless_in(
    folder: &Path,
    req: &IpcRequest,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    history: &mut UndoHistory,
    ui: &mut UiState,
    shading: &mut ViewportShading,
    wire: &mut bool,
    grid: &mut bool,
) -> IpcResponse {
    if let Err(e) = fs::create_dir_all(folder) {
        return IpcResponse::error(format!("Could not create {}: {e}", folder.display()));
    }
    let lock = match fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(folder.join("scene.lock"))
    {
        Ok(file) => file,
        Err(e) => return IpcResponse::error(format!("Could not lock scene: {e}")),
    };
    if let Err(e) = lock.lock() {
        return IpcResponse::error(format!("Could not lock scene: {e}"));
    }
    let prev_generation = scene.project_generation;
    let prev_preview = scene.preview_revision;
    let prev_highlight = scene.highlight_changes;
    let prev_clip = scene.clip_plane;
    let live = folder.join("scene.json");
    let (disk, notice) = load_live_scene(&live, || legacy_scene().or_else(sample_scene));
    if let Some(mut disk) = disk {
        *camera = disk.last_camera.clone().unwrap_or_else(|| camera.clone());
        // Preserve transient comparison/clip state when reloading the same project in headless MCP.
        if disk.project_generation == prev_generation {
            if let Some((rid, before)) = prev_preview {
                if disk.revisions.iter().any(|r| r.id == rid && !r.geometry_pruned) {
                    disk.preview_revision = Some((rid, before));
                }
            }
            disk.highlight_changes = prev_highlight;
            disk.clip_plane = prev_clip;
        }
        *scene = disk;
    }
    let mut response = execute_ipc_command(req, scene, camera, history, ui, shading, wire, grid);
    if response.ok && !crate::ipc::is_read_only(&req.tool) {
        if let Err(e) = persist_scene_to(&live, scene, camera) {
            response =
                IpcResponse::error(format!("Command completed, but persistence failed: {e}"));
        }
    }
    if let Some(notice) = notice {
        response.message = format!("{notice} {}", response.message);
    }
    response
}

/// Where versions before the data folder kept the live scene on Unix. `/tmp` is emptied on restart.
#[cfg(unix)]
const LEGACY_SCENE_PATH: &str = "/tmp/rust_modeler_scene.json";

/// The live scene: the last saved state, its backup, one left in `/tmp` by an older Unix version,
/// or the bundled example. The text is for the user when their last scene could not be read.
pub fn load_fallback_scene() -> (Option<Scene>, Option<String>) {
    load_live_scene(&crate::project::live_scene_path(), || legacy_scene().or_else(sample_scene))
}

/// The live scene for the window, blank when there is none. The window opens in the library, which has
/// the sample scene as an asset. One the user never asked for would be saved as a project of theirs
/// when they open something else.
pub fn load_last_scene() -> (Option<Scene>, Option<String>) {
    load_live_scene(&crate::project::live_scene_path(), || legacy_scene().or_else(|| Some(Scene::empty())))
}

fn legacy_scene() -> Option<Scene> {
    #[cfg(unix)]
    if !cfg!(test) {
        return read_scene_or_backup(Path::new(LEGACY_SCENE_PATH));
    }
    None
}

fn sample_scene() -> Option<Scene> {
    read_scene(Path::new("assets/scenes/clockwork_astral_cathedral_scene.json"))
}

/// Reads the scene at `live` or its backup, else saves and returns `starter`.
///
/// A file that cannot be read may be the only copy of unsaved work, written by a newer version
/// for example, and the next save would replace it. So it is renamed first and never deleted.
fn load_live_scene(
    live: &Path,
    starter: impl FnOnce() -> Option<Scene>,
) -> (Option<Scene>, Option<String>) {
    if let Some(scene) = read_scene(live) {
        return (Some(scene), None);
    }
    let backup = crate::project::backup_path(live);
    let from_backup = read_scene(&backup);
    let unreadable = [Some(live), from_backup.is_none().then_some(backup.as_path())];
    let mut kept = Vec::new();
    for path in unreadable.into_iter().flatten().filter(|p| p.symlink_metadata().is_ok()) {
        match set_aside(path) {
            Ok(new) => kept.push(new.display().to_string()),
            // The folder cannot be written, so a save cannot replace the file either.
            Err(e) => {
                let notice = format!("Could not read or move {}: {e}.", path.display());
                log::error!("{notice}");
                return (from_backup.or_else(starter), Some(notice));
            }
        }
    }
    let notice = (!kept.is_empty()).then(|| {
        let opened = if from_backup.is_some() { "its backup was opened" } else { "a new one was started" };
        format!(
            "The last scene could not be read (it is damaged or from another version), so {opened}. Kept as {}.",
            kept.join(" and ")
        )
    });
    if let Some(notice) = &notice {
        log::error!("{notice}");
    }
    if from_backup.is_some() {
        return (from_backup, notice);
    }
    let scene = starter();
    if let Some(Err(error)) = scene.as_ref().map(|scene| save_live_scene(live, scene)) {
        log::error!("{error}");
    }
    (scene, notice)
}

/// Renames `scene.json` to `scene.unreadable-<time>.json`, without replacing anything.
fn set_aside(path: &Path) -> io::Result<std::path::PathBuf> {
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut number = 1;
    loop {
        let suffix = if number == 1 { String::new() } else { format!("-{number}") };
        let new = path.with_file_name(format!("scene.unreadable-{time}{suffix}.json"));
        if new.symlink_metadata().is_err() {
            return fs::rename(path, &new).map(|()| new);
        }
        number += 1;
    }
}

fn read_scene(path: &Path) -> Option<Scene> {
    let text = fs::read_to_string(path).ok()?;
    let mut scene = serde_json::from_str::<Scene>(&text).ok()?;
    scene.validate().is_ok().then_some(scene)
}

#[cfg(any(unix, test))]
fn read_scene_or_backup(path: &Path) -> Option<Scene> {
    read_scene(path).or_else(|| read_scene(&crate::project::backup_path(path)))
}

fn save_live_scene(path: &Path, scene: &Scene) -> Result<(), String> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)
            .map_err(|e| format!("Could not create {}: {e}", folder.display()))?;
    }
    let bytes = serde_json::to_vec(scene).map_err(|e| e.to_string())?;
    crate::project::atomic_write(path, &bytes, true)
}

/// Persist the live scene while holding the same `scene.lock` file used by `execute_headless`,
/// so GUI background autosaves and shutdown flushes cannot race with headless CLI/MCP fallbacks.
pub fn persist_scene_locked(scene: &mut Scene, camera: &OrbitCamera) -> Result<(), String> {
    let folder = crate::project::data_dir();
    fs::create_dir_all(&folder)
        .map_err(|e| format!("Could not create {}: {e}", folder.display()))?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(folder.join("scene.lock"))
        .map_err(|e| format!("Could not lock scene: {e}"))?;
    lock.lock().map_err(|e| format!("Could not lock scene: {e}"))?;
    persist_scene(scene, camera)
}

/// Preserve a recoverable project alongside its explicit saved version.
pub fn persist_scene(scene: &mut Scene, camera: &OrbitCamera) -> Result<(), String> {
    persist_scene_to(&crate::project::live_scene_path(), scene, camera)
}

fn persist_scene_to(live: &Path, scene: &mut Scene, camera: &OrbitCamera) -> Result<(), String> {
    scene.last_camera = Some(camera.clone());
    save_live_scene(live, scene)?;
    if let Some(path) = &scene.project_path {
        let autosave = crate::project::autosave_path(std::path::Path::new(path));
        crate::project::save(&autosave, scene, camera)?;
    }
    Ok(())
}

/// Maximum accepted size of a single JSON-RPC message on stdio.
const MAX_JSONRPC_BYTES: usize = 64 * 1024 * 1024;

/// Reads the next newline-delimited or `Content-Length:` framed JSON-RPC message, and whether it
/// was framed. `None` at the end of the input.
///
/// Anything else is skipped without losing the message after it: stray text, other header lines
/// (such as a `Content-Type:` before the length), broken JSON and messages over the size limit.
fn read_jsonrpc_message<R: BufRead>(reader: &mut R) -> Option<(Value, bool)> {
    read_message_up_to(reader, MAX_JSONRPC_BYTES)
}

fn read_message_up_to<R: BufRead>(reader: &mut R, max: usize) -> Option<(Value, bool)> {
    let content_length = |line: &[u8]| -> Option<Option<u64>> {
        let (name, value) = std::str::from_utf8(line).ok()?.split_once(':')?;
        name.trim().eq_ignore_ascii_case("content-length").then(|| value.trim().parse().ok())
    };
    loop {
        let line = read_line_up_to(reader, max)?;
        let line = line.trim_ascii();
        if line.starts_with(b"{") {
            if let Ok(message) = serde_json::from_slice(line) {
                return Some((message, false));
            }
            continue;
        }
        // Only a length starts a frame. Taking any `name: value` line for a header would swallow
        // the messages after a stray line of text.
        let Some(mut length) = content_length(line) else { continue };
        loop {
            let header = read_line_up_to(reader, max)?;
            if header.trim_ascii().is_empty() {
                break;
            }
            length = content_length(header.trim_ascii()).unwrap_or(length);
        }
        let Some(length) = length else { continue };
        if length > max as u64 {
            eprintln!("Skipped a message of {length} bytes; the limit is {max}");
            io::copy(&mut reader.take(length), &mut io::sink()).ok()?;
            continue;
        }
        let mut body = vec![0u8; length as usize];
        reader.read_exact(&mut body).ok()?;
        if let Ok(message) = serde_json::from_slice(&body) {
            return Some((message, true));
        }
    }
}

/// The next line with its line break, or an empty one when it is longer than `max` bytes: the rest
/// of such a line is read but not kept. `None` at the end of the input.
fn read_line_up_to<R: BufRead>(reader: &mut R, max: usize) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    let mut fits = true;
    loop {
        let chunk = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return None,
        };
        if chunk.is_empty() {
            return (!line.is_empty()).then_some(line);
        }
        let end = chunk.iter().position(|&b| b == b'\n');
        let used = end.map_or(chunk.len(), |i| i + 1);
        fits &= line.len() + used <= max;
        if fits {
            line.extend_from_slice(&chunk[..used]);
        } else {
            line = Vec::new();
        }
        reader.consume(used);
        if end.is_some() {
            return Some(line);
        }
    }
}

fn write_jsonrpc_message<W: Write>(writer: &mut W, msg: &Value, use_content_length: bool) {
    if let Ok(bytes) = serde_json::to_vec(msg) {
        if use_content_length {
            let _ = write!(writer, "Content-Length: {}\r\n\r\n", bytes.len());
            let _ = writer.write_all(&bytes);
        } else {
            let _ = writer.write_all(&bytes);
            let _ = writer.write_all(b"\n");
        }
        let _ = writer.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_scene_is_kept_in_the_data_folder_with_a_backup() {
        let folder = std::env::temp_dir().join(format!("rust_modeler_live_{}", std::process::id()));
        let path = folder.join("data/scene.json");
        assert!(read_scene_or_backup(&path).is_none());
        let mut scene = Scene::empty();
        for name in ["First", "Second"] {
            scene.project_name = name.into();
            save_live_scene(&path, &scene).unwrap();
        }
        assert_eq!(read_scene_or_backup(&path).unwrap().project_name, "Second");
        fs::write(&path, "cut off").unwrap();
        assert_eq!(read_scene_or_backup(&path).unwrap().project_name, "First");
        fs::remove_dir_all(&folder).unwrap();
    }

    /// A scene from a newer version was once replaced by the bundled example.
    #[test]
    fn scenes_that_cannot_be_read_are_kept() {
        let folder = std::env::temp_dir().join(format!("rust_modeler_kept_{}", std::process::id()));
        let (path, backup) = (folder.join("scene.json"), folder.join("scene.json.bak"));
        let named = |name: &str| {
            let mut scene = Scene::empty();
            scene.project_name = name.into();
            scene
        };
        let kept = || {
            let mut texts: Vec<String> = fs::read_dir(&folder)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|p| p.to_string_lossy().contains("unreadable"))
                .map(|p| fs::read_to_string(p).unwrap())
                .collect();
            texts.sort();
            texts
        };

        // Nothing there yet: the starter, without a word.
        let (scene, notice) = load_live_scene(&path, || Some(named("Starter")));
        assert_eq!((scene.unwrap().project_name.as_str(), notice), ("Starter", None));

        // Only the scene is unreadable: the backup opens and is still there after a save.
        save_live_scene(&path, &named("Older")).unwrap();
        save_live_scene(&path, &named("Newer")).unwrap();
        fs::write(&path, "newer format").unwrap();
        let (scene, notice) = load_live_scene(&path, || panic!("there is a backup"));
        assert_eq!(scene.unwrap().project_name, "Older");
        assert!(notice.unwrap().contains("backup was opened"));
        assert_eq!(kept(), ["newer format"]);
        let (scene, notice) = load_live_scene(&path, || panic!("there is a backup"));
        assert_eq!((scene.unwrap().project_name.as_str(), notice), ("Older", None));
        save_live_scene(&path, &named("Edited")).unwrap();
        assert_eq!(read_scene(&backup).unwrap().project_name, "Older");

        // Neither can be read: both are kept, also through later saves.
        fs::write(&path, "work").unwrap();
        fs::write(&backup, "work before").unwrap();
        let (scene, notice) = load_live_scene(&path, || Some(named("Starter")));
        assert_eq!(scene.unwrap().project_name, "Starter");
        assert!(notice.unwrap().contains("a new one was started"));
        save_live_scene(&path, &named("Edited")).unwrap();
        save_live_scene(&path, &named("Edited again")).unwrap();
        assert_eq!(kept(), ["newer format", "work", "work before"]);
        fs::remove_dir_all(&folder).unwrap();
    }

    /// `--cmd` once sent `launch_gui_window` to the editor, which does not know it.
    #[test]
    fn the_editor_is_never_asked_to_launch_the_window_or_wait() {
        let run = |tool: &str| {
            let (mut launched, mut asked) = (false, Vec::new());
            let req = IpcRequest {
                tool: tool.into(),
                args: json!({}),
            };
            let resp = run_tool_with(
                &req,
                || {
                    launched = true;
                    IpcResponse::success("launched", json!({}))
                },
                |req| {
                    asked.push(req.tool.clone());
                    IpcResponse::success("", json!({"feedback_batch": 1, "open_comments": 1}))
                },
            );
            assert!(resp.ok, "{tool}: {}", resp.message);
            (launched, asked)
        };
        assert_eq!(run("launch_gui_window"), (true, vec![]));
        let polls = vec!["get_feedback_state".to_string(), "get_comments".to_string()];
        assert_eq!(run("wait_for_feedback"), (false, polls));
        assert_eq!(
            run("get_scene_info"),
            (false, vec!["get_scene_info".to_string()])
        );
    }

    /// A wait once blocked the server: nothing else was answered, and it went on after the
    /// session had ended.
    #[test]
    fn an_agent_that_waits_can_still_ask_cancel_and_leave() {
        let (sender, messages) = std::sync::mpsc::channel();
        let send = |msg: Value| sender.send((msg, false)).unwrap();
        let wait = |id: u64| json!({"id": id, "method": "tools/call", "params": {"name": "wait_for_feedback", "arguments": {"since_batch": 1}}});
        send(json!({"id": 1, "method": "initialize", "params": {"clientInfo": {"name": "claude-code"}}}));
        send(wait(2));
        send(json!({"id": 3, "method": "ping"}));
        send(json!({"id": 4, "method": "tools/call", "params": {"name": "get_scene_info"}}));
        send(json!({"method": "notifications/cancelled", "params": {"requestId": 2}}));
        send(json!({"id": 5, "method": "prompts/get", "params": {"name": "listen"}}));
        send(wait(6));
        let mut sender = Some(sender);
        let mut asked = 0;
        let mut out = Vec::new();
        serve(&messages, &mut out, || panic!("not asked for"), |req| {
            if req.tool == "get_feedback_state" {
                asked += 1;
                // Comments arrive, then the session ends.
                if asked == 2 {
                    sender = None;
                    return IpcResponse::success("", json!({"window": true, "feedback_batch": 2, "open_comments": 1}));
                }
            }
            IpcResponse::success("", json!({"window": true, "feedback_batch": 1, "open_comments": 1}))
        });
        let answers: Vec<Value> = String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let ids: Vec<_> = answers.iter().map(|a| a["id"].as_u64().unwrap()).collect();
        assert_eq!(ids, [1, 3, 4, 5, 6]);
        assert!(answers[4]["result"]["content"][0]["text"].as_str().unwrap().contains("New feedback (batch 2)"));
        assert!(answers[0]["result"]["instructions"].as_str().unwrap().contains("Keep listening"));
    }

    /// The suite must not read or write the unsaved work, projects or library of whoever runs it.
    #[test]
    fn tests_use_their_own_data_folder() {
        let data = crate::project::data_dir();
        assert!(data.starts_with(std::env::temp_dir()), "{}", data.display());
        assert!(crate::project::live_scene_path().starts_with(&data));
    }

    /// Checked-in MCP configs must stay portable across machines and invoke `scripts/mcp.sh`.
    #[test]
    fn mcp_configs_point_to_the_launcher_script() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let launcher = root.join("scripts/mcp.sh").canonicalize().unwrap();
        let plugin_root = root.join(".agents/plugins/rust-modeler-mcp");

        for (rel, expand_plugin_root) in [
            (".mcp.json", false),
            (".agents/plugins/rust-modeler-mcp/mcp_config.json", true),
        ] {
            let text = std::fs::read_to_string(root.join(rel)).unwrap();
            assert!(!text.contains("/home/") && !text.contains("/Users/"), "{rel} contains a machine-specific path");
            let config: Value = serde_json::from_str(&text).unwrap();
            let server = &config["mcpServers"]["rust-modeler"];
            assert_eq!(server["command"], "sh", "{rel} should launch through sh");
            let arg = server["args"][0].as_str().unwrap();
            let resolved = if expand_plugin_root {
                assert!(arg.starts_with("${PLUGIN_ROOT}/"), "{rel} should resolve relative to ${{PLUGIN_ROOT}}");
                std::path::PathBuf::from(arg.replace("${PLUGIN_ROOT}", &plugin_root.to_string_lossy()))
            } else {
                root.join(arg)
            };
            assert_eq!(resolved.canonicalize().unwrap(), launcher, "{rel} does not point to scripts/mcp.sh");
        }
    }

    #[test]
    fn jsonrpc_reader_handles_header_order_case_and_recovery() {
        let msg1 = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let msg2 = r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;
        let bad = "{not json";
        let stream = format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n\
             content-length: {}\r\n\r\n{}\
             Content-Length: {}\r\n\r\n{}\
             {}\n",
            msg1.len(),
            msg1,
            bad.len(),
            bad,
            msg2
        );
        let mut cursor = std::io::Cursor::new(stream.into_bytes());
        let (first, framed1) = read_jsonrpc_message(&mut cursor).unwrap();
        assert!(framed1 && first["id"] == 1);
        // The malformed framed message is skipped and the next valid message still arrives.
        let (second, framed2) = read_jsonrpc_message(&mut cursor).unwrap();
        assert!(!framed2 && second["id"] == 2);
        assert!(read_jsonrpc_message(&mut cursor).is_none());
    }

    /// One line the server cannot use must never cost it the messages after it.
    #[test]
    fn jsonrpc_reader_loses_nothing_after_input_it_cannot_use() {
        let plain = |id: u32| format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"ping\"}}");
        let framed = |id: u32| format!("Content-Length: {}\r\n\r\n{}", plain(id).len(), plain(id));
        let ids = |input: Vec<u8>| {
            let mut cursor = std::io::Cursor::new(input);
            std::iter::from_fn(|| read_message_up_to(&mut cursor, 200))
                .map(|(message, _)| message["id"].as_u64().unwrap())
                .collect::<Vec<_>>()
        };
        let long = format!("{{\"id\":9,\"text\":\"{}\"}}", "x".repeat(500));
        for unusable in [
            b"Warning: something happened\n".to_vec(),
            format!("[{}]\n", plain(9)).into_bytes(),
            b"{\"id\": \xff\xfe}\n".to_vec(),
            format!("{long}\n").into_bytes(),
            format!("Content-Length: {}\r\n\r\n{long}", long.len()).into_bytes(),
            b"Content-Length: 4\r\n\r\n{bad".to_vec(),
        ] {
            let text = String::from_utf8_lossy(&unusable).into_owned();
            let lines = format!("{}\n{}\n", plain(1), plain(2)).into_bytes();
            assert_eq!(ids([&unusable[..], &lines].concat()), [1, 2], "lines after {text}");
            let frames = (framed(1) + &framed(2)).into_bytes();
            assert_eq!(ids([&unusable[..], &frames].concat()), [1, 2], "frames after {text}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_window_that_closes_right_away_is_not_reported_as_open() {
        let failed = start_window(Command::new("false"), || None);
        assert!(!failed.ok && failed.message.contains("right away"), "{}", failed.message);
        let mut stays = Command::new("sleep");
        stays.arg("1");
        let answered = start_window(stays, || Some(IpcResponse::success("", json!({ "scene": 1 }))));
        assert!(answered.ok && answered.data["scene"] == 1, "{}", answered.message);
    }

    #[test]
    fn execute_headless_preserves_project_generation_and_preview_revision() {
        let dir = std::env::temp_dir().join(format!("rust_modeler_headless_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut scene = Scene::empty();
        let mut camera = OrbitCamera::default();
        let mut history = UndoHistory::default();
        let mut ui = UiState::default();
        let mut shading = ViewportShading::StudioLit;
        let mut wire = false;
        let mut grid = true;

        let mut run = |scene: &mut Scene, tool: &str, args: serde_json::Value| {
            let req = IpcRequest { tool: tool.into(), args };
            execute_headless_in(
                &dir,
                &req,
                scene,
                &mut camera,
                &mut history,
                &mut ui,
                &mut shading,
                &mut wire,
                &mut grid,
            )
        };

        let n = run(&mut scene, "new_project", json!({ "name": "Castle" }));
        assert!(n.ok, "{}", n.message);
        let p = run(&mut scene, "add_primitive", json!({ "shape": "cube", "name": "Keep" }));
        assert!(p.ok, "{}", p.message);
        let c = run(&mut scene, "add_comment", json!({ "comment": "Check roof", "is_general": true }));
        assert!(c.ok, "{}", c.message);
        let cid = c.data["comment_id"].as_u64().unwrap();

        // Revision preview must survive across subsequent headless tool calls.
        let r = run(&mut scene, "begin_revision", json!({ "label": "Raise", "comment_id": cid }));
        assert!(r.ok, "{}", r.message);
        let rid = r.data["revision_id"].as_u64().unwrap();
        let t = run(&mut scene, "transform_object", json!({ "name": "Keep", "position": [0, 1, 0] }));
        assert!(t.ok, "{}", t.message);
        let f = run(&mut scene, "finish_revision", json!({ "revision_id": rid, "summary": "Raised" }));
        assert!(f.ok, "{}", f.message);
        let pv = run(&mut scene, "preview_revision", json!({ "revision_id": rid, "before": true }));
        assert!(pv.ok, "{}", pv.message);
        assert_eq!(scene.preview_revision, Some((rid, true)));
        let info = run(&mut scene, "get_scene_info", json!({}));
        assert!(info.ok, "{}", info.message);
        assert_eq!(scene.preview_revision, Some((rid, true)));
        let acc = run(&mut scene, "accept_revision", json!({ "revision_id": rid }));
        assert!(acc.ok, "{}", acc.message);

        // Project history restores the view too, including on the next reload from disk.
        let view = json!({"target": [12.0, 3.0, -1.0], "distance": 26.0, "orthographic": true});
        assert!(run(&mut scene, "set_camera_and_viewport", view.clone()).ok);
        let n2 = run(&mut scene, "new_project", json!({ "name": "Scratch" }));
        assert!(n2.ok, "{}", n2.message);
        assert_eq!(scene.project_name, "Scratch");
        assert!(scene.comments.is_empty());
        let u = run(&mut scene, "undo", json!({}));
        assert!(u.ok, "{}", u.message);
        assert_eq!(scene.project_name, "Castle");
        assert!(scene.comments.iter().any(|cm| cm.id == cid));
        let info = run(&mut scene, "get_scene_info", json!({}));
        for field in ["target", "distance", "orthographic"] {
            assert_eq!(info.data["camera"][field], view[field]);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}

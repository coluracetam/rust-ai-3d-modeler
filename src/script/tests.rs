use super::*;
use crate::comment_loop_tests::Editor;
use crate::modeling::signed_volume;
use crate::modeling_ops::check_mesh;
use crate::project;

/// What a script logs, or its error.
fn log_with(code: &str, params: Value) -> String {
    run_script(code, &params).map_or_else(|e| e, |output| output.log.join("|"))
}

fn log(code: &str) -> String {
    log_with(code, json!({}))
}

fn made(code: &str) -> Mesh {
    let mesh = mesh(code, &json!({})).unwrap_or_else(|e| panic!("{code}: {e}"));
    let report = check_mesh(&mesh);
    assert!(report.watertight && !report.inside_out && report.inconsistent_edges == 0, "{code}: {report:?}");
    mesh
}

#[track_caller]
fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 2e-3 * b.abs().max(0.1), "{a} instead of {b}");
}

#[test]
fn the_language_does_what_it_looks_like() {
    for (code, wanted) in [
        ("log(\"Board \" + 3, 0.5, -0.0, 1 / 3)", "Board 3 0.5 0 0.3333"),
        ("log(2 + 3 * 4 - 6 / 2, (2 + 3) * 4, -2 * -3, 7 % 3, -1 % 5)", "11 20 6 1 4"),
        ("log([1, 2] + [3, 4], [1, 2] * 2, 2 * [1, 2], [2, 4] / 2, -[1, 2])", "[4, 6] [2, 4] [2, 4] [1, 2] [-1, -2]"),
        ("log([[1, 2]] + [[3, 4]], [] + [1])", "[[1, 2], [3, 4]] [1]"),
        ("log([1, [2]] == [1, [2]], {a: 1} == {a: 1}, {a: 1} != {a: 2}, 1 == \"1\", null == null)", "true true true false true"),
        ("log(1 < 2 && 2 <= 2 || log(\"no\"), !0, 1 > 2 || 0)", "true true false"),
        ("let a = 1; let b = a; b += 2; b *= 3; b -= 1; b /= 2; log(a, b)", "1 4"),
        ("let g = [[1], [2]]; let old = g; g[0].push(9); g[1][0] += 5; g[-1].push(7); log(g, old)", "[[1, 9], [7, 7]] [[1], [2]]"),
        ("let m = {a: {b: 1}}; m.a.b = 2; m.a.c = 3; m[\"d\"] = 4; log(m, m.none, m.has(\"d\"), m.len())", "{a: {b: 2, c: 3}, d: 4} null true 2"),
        ("let v = vec3(1, 2, 3); v.y = 5; log(v.x + v.z, v, v.len, len(\"Größe\"))", "4 [1, 5, 3] 3 5"),
        ("for i in 0..3 { if i == 1 { continue } log(i) } for i in 1..=2 { log(i) }", "0|2|1|2"),
        ("for x in [5, 6, 7] { if x > 6 { break; } log(x); }", "5|6"),
        ("for i in 0..2.5 { log(i) } for i in 3..0 { log(i) }", "0|1|2"),
        ("let i = 0; while i < 3 { i += 1 } log(i)", "3"),
        ("if 0 { log(1) } else if 2 > 1 { log(2) } else { log(3) }", "2"),
        // Functions are known everywhere, have their own variables and can change those of the script.
        ("let n = 1; log(twice(4)); fn twice(x) { n += 1; let n2 = x * 2; return n2 } log(n)", "8|2"),
        ("fn fib(n) { if n < 2 { return n } return fib(n - 1) + fib(n - 2) } log(fib(12))", "144"),
        ("fn last(x) { x + 1 } log(last(1))", "2"),
        ("log(min(3, 1, 2), max([1, 5, 2]), clamp(9, 0, 2), lerp(0, 10, 0.25), lerp([0, 0], [2, 4], 0.5))", "1 5 2 2.5 [1, 2]"),
        ("log(floor(1.7), ceil(1.2), round(1.5), abs(-2), sqrt(9), pow(2, 3), deg(PI), rad(180) == PI, sin(TAU / 4))", "1 2 2 2 3 8 180 true 1"),
        ("log(dot([1, 2], [3, 4]), cross([1, 0, 0], [0, 1, 0]), norm([0, 3, 4]), dist([0, 0], [3, 4]))", "11 [0, 0, 1] [0, 0.6, 0.8] 5"),
        ("let a = 1\nlet b = a\n  + 2 // on\n/* and\n on */ log(b)\n[1, 2].len()", "3"),
        ("log('it\\'s', \"a\\nb\", 1e3, .5, 2.)", "Line 1: expected a name after the dot, but there is `)`"),
        ("log(cube(1), cube(2).bounds().size.x, cube(2).translate([1, 0, 0]).bounds().center)", "mesh of 6 faces 2 [1, 0, 0]"),
    ] {
        assert_eq!(log(code), wanted, "{code}");
    }
    let given = json!({"width": 2, "list": [1, 2], "none": null});
    assert_eq!(log_with("log(param(\"width\", 9), params.width, params.list, param(\"none\", 3), param(\"more\", 4))", given), "2 2 [1, 2] 3 4");
}

#[test]
fn chance_is_the_same_each_time() {
    let code = "log(rand(), rand(), rand(7), rand(7), rand(8))";
    let all = log(code);
    assert_eq!(all, log(code));
    let numbers: Vec<&str> = all.split(' ').collect();
    assert!(numbers[0] != numbers[1] && numbers[2] == numbers[3] && numbers[3] != numbers[4], "{all}");
}

#[test]
fn mistakes_are_named_with_their_line() {
    for (code, wanted) in [
        ("let a = 1;\nlet b = 2;\nlog(a + c);", "Line 3: There is no variable `c`"),
        ("let width = 1\nlog(widht)", "Line 2: There is no variable `widht`; did you mean `width`?"),
        ("fn f() { return x }\nfor x in 0..1 {\n  f()\n}", "Line 1: There is no variable `x`"),
        ("let a = 2 3", "Line 1: expected `;` or a new line, but there is the number 3"),
        ("let a = [1, 2\nlog(a)", "Line 2: expected `,` or `]`, but there is `log`"),
        ("if 1 {\n log(1)", "Line 2: expected `}`, but there is the end of the script"),
        ("let let = 1", "expected a name for the variable"),
        ("log(\"a", "Line 1: this text has no end on its line"),
        ("\n/* a", "Line 2: this comment has no end"),
        ("let a = 1 § 2", "Line 1: '§' means nothing here"),
        ("1 = 2", "only a variable"),
        ("cube(1).x = 2", "only a variable"),
        ("fn a() {}\nfn a() {}", "Line 2: there are two functions called `a`"),
        ("break", "Line 1: break and continue only work inside a loop"),
        ("fn f() { break }\nfor i in 0..2 { f() }", "only work inside a loop"),
        ("log(1 / 0)", "`/` gives no number here; it may divide by 0"),
        ("log(1 % 0)", "may divide by 0"),
        ("log(sqrt(-1))", "sqrt gives no number for -1"),
        ("log([1, 2] + [1, 2, 3])", "adds vectors of the same length, not 2 and 3"),
        ("log([1] * \"a\")", "`*` does not work on a list of 1 and the text \"a\""),
        ("log(null + 1)", "`+` does not work on null and the number 1"),
        ("log([1][1.5])", "whole number, not 1.5"),
        ("log([1][1])", "A list of 1 has no place 1"),
        ("log(-\"a\")", "`-` needs a number"),
        ("sin()", "sin(x) needs `x`"),
        ("box(1, 2, 3, 4)", "box(x = 1, y?, z?) got 4 values"),
        ("box(0)", "`x` must be more than 0, not the number 0"),
        ("sphere(1, 2.5)", "`rings` must be a whole number from 4 to 256"),
        ("circle_points(1, 1000000000)", "`segments` must be a whole number from 3 to 512"),
        ("spher(1)", "There is no function `spher`; did you mean `sphere`?"),
        ("fn leg(a) { return a }\nleg(1, 2)", "leg(a) takes 1 values, got 2"),
        ("cube(1).bevl(0.1)", "A mesh has no method `bevl`; did you mean `bevel`?"),
        ("cube(1).bevel(3)", "fits here"),
        ("cube(1).bevel(0.1, {segmets: 2})", "bevel_edges has no `segmets`"),
        ("cube(1).twist(90)", "`axis` must be"),
        ("cube(1).subtract(cube(1).translate(5, 0, 0))", "subtract: the other mesh does not reach into this one"),
        ("let p = circle_points()\nextrude(p, 1, {bevel: 0.1})", "Line 2: extrude has no option `bevel`; did you mean `bevel_size`?"),
        ("extrude(circle_points(), 1, {color: [1, 0, 0]})", "`color` is not part of the shape"),
        ("extrude(circle_points(), 1, 2)", "`options` must be a map"),
        ("extrude([[0, 0], [1, 1], [2, 2]], 1)", "area"),
        ("mesh_from([[0, 0, 0], [1, 0, 0], [0, 1, 0]], [[0, 1, 5]])", "uses vertex 5"),
        ("let m = cube(1)\nm.translate(1, 0, 0)\nreturn m", "Line 2: This makes a mesh that nothing uses"),
        ("let m = cube(1)\nfor i in 0..2 {\n  m.translate(1, 0, 0)\n}", "Line 3: This makes a mesh that nothing uses"),
        ("emit(\"A\", cube(1), {colour: [1, 0, 0]})", "emit has no option `colour`; did you mean `color`?"),
        ("emit(\"A\", cube(1), {position: [1, 2]})", "`position`"),
        ("emit(\"A\", cube(1), {name: \"B\"})", "emit has no option `name`"),
        ("emit(cube(1), \"A\")", "`name` must be a text, not a mesh"),
        ("emit(\" \", cube(1))", "`name` is empty"),
        ("return 5", "a script returns a mesh, not the number 5"),
        ("for x in 5 { }", "`for` goes over a list"),
        ("[1].push(2)", "push changes a list in a variable"),
        ("let a = 1; a.push(2)", "push works on lists"),
    ] {
        let said = log(code);
        assert!(said.contains(wanted), "{code}\n  said {said}\n  not {wanted}");
    }
    assert!(log_with("log(param(\"teeth\"))", json!({"teth": 3})).contains("does not use the parameter `teth`; did you mean `teeth`?"));
    assert_eq!(log_with("for key in [\"a\", \"b\"] { log(params[key]) }", json!({"a": 3, "b": 4})), "3|4");
}

/// None of these may take long, use much memory or end the app.
#[test]
fn a_script_cannot_run_away() {
    let deep = |open: &str, close: &str| format!("let a = {}1{}", open.repeat(50_000), close.repeat(50_000));
    for (code, wanted) in [
        ("while true { }".to_string(), "does too much"),
        ("let i = 0; while true { i += 1; }".into(), "does too much"),
        ("fn f(n) { return f(n + 1) } f(0)".into(), "calls are inside each other"),
        ("let s = \"abcdefgh\"; while true { s = s + s }".into(), "does too much"),
        ("let l = [null]; while true { l = l + l }".into(), "does too much"),
        ("let l = [1]; while true { l = [l, l] }".into(), "does too much"),
        ("let l = [1]; while true { l = [l] }".into(), "inside each other"),
        ("let l = [[]]; while true { let k = l; l[0].push(k) }".into(), "inside each other"),
        ("let m = {a: 1}; while true { m.a = m }".into(), "inside each other"),
        ("let m = cube(1); while true { m = m.merge(m) }".into(), "triangles"),
        ("let l = []; while true { l.push(sphere(1, 200, 400)) }".into(), "does too much"),
        ("let m = cube(1); while true { m = m.subdivide_smooth(3) }".into(), "triangles"),
        ("while true { emit(\"A\", cube(1)) }".into(), "can emit 512 parts"),
        ("for i in 0..50 { emit(\"A\", sphere(1, 100, 100)) }".into(), "triangles in all"),
        ("extrude(circle_points(1, 512), 1, {segments: 1000000000, twist_deg: 10})".into(), ""),
        ("sweep([[0, 0, 0], [0, 1, 0]], 0.1, {sides: 1000000000})".into(), ""),
        (deep("(", ")"), "inside each other"),
        (deep("[", "]"), "inside each other"),
        (deep("-", ""), "inside each other"),
        (deep("!", ""), "inside each other"),
        (format!("{}{}", "if 1 { ".repeat(5000), "}".repeat(5000)), "inside each other"),
        (format!("if 0 {{}} {}", "else if 0 {} ".repeat(5000)), "inside each other"),
        (format!("let a = 1{}", "+1".repeat(50_000)), "too long for one expression"),
        (format!("let a = cube(1){}", ".translate(1, 0, 0)".repeat(5000)), "too long for one expression"),
        (format!("fn f(n) {{ return 1{} + f(n) }} f(1)", " + 1".repeat(900)), "calls are inside each other"),
        (format!("fn f(n) {{ return f(n){} }} f(1)", " + 1".repeat(900)), "calls are inside each other"),
        ("x".repeat(300_000), "longer than"),
    ] {
        let start = Instant::now();
        let said = log(&code);
        let short: String = code.chars().take(70).collect();
        assert!(said.contains(wanted), "{short}\n  said {said}");
        assert!(start.elapsed() < Duration::from_secs(20), "{short} took {:?}", start.elapsed());
    }
    // Ordinary work is far from the limits.
    let wave = "let points = []; let faces = []; let n = 60;
        for i in 0..n { for j in 0..n { points.push([i, noise3d(i / 9, j / 9, 0), j]) } }
        for i in 0..n - 1 { for j in 0..n - 1 { let a = i * n + j; faces.push([a, a + 1, a + n + 1, a + n]) } }
        return mesh_from(points, faces)";
    assert_eq!(mesh(wave, &json!({})).unwrap().faces.len(), 59 * 59);
    assert_eq!(log("let l = []; for i in 0..100000 { l.push(i) } log(l.len)"), "100000");
}

#[test]
fn meshes_are_closed_and_as_large_as_they_say() {
    for (code, volume) in [
        ("cube(2)", 8.0),
        ("box(1, 2, 3)", 6.0),
        ("box(2)", 8.0),
        ("cylinder(1, 2, 4)", 4.0),
        ("cylinder(1, 2, 3)", 2.598),
        ("cone(1, 0, 3, 4)", 2.0),
        ("cone(0, 1, 3, 4)", 2.0),
        ("extrude([[0, 0], [1, 0], [1, 2], [0, 2]], 3)", 6.0),
        ("extrude(rounded_rect_points(4, 4, 0.5), 1, {holes: [[[-1, -1], [1, -1], [1, 1], [-1, 1]]]})", 11.79),
        ("lathe([[0, 0], [1, 0], [1, 1], [0, 1]], 4)", 2.0),
        ("sweep([[0, 0, 0], [0, 0, 5]], [[0, 0], [1, 0], [1, 1], [0, 1]])", 5.0),
        ("loft([[[0, 0, 0], [0, 0, 1], [1, 0, 1], [1, 0, 0]], [[0, 2, 0], [0, 2, 1], [1, 2, 1], [1, 2, 0]]])", 2.0),
        ("mesh_from([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]], [[0, 1, 2], [0, 3, 1], [0, 2, 3], [1, 3, 2]])", 0.1667),
        ("cube(1).scale(2)", 8.0),
        ("cube(1).scale(-1, 2, 3)", 6.0),
        ("cube(1).rotate(10, 20, 30).translate([1, 2, 3])", 1.0),
        ("cube(1).merge(cube(1).translate(3, 0, 0))", 2.0),
        ("cube(1) + cube(1).translate(3, 0, 0)", 2.0),
        ("cube(2).union(cube(2).translate(1, 0, 0))", 12.0),
        ("cube(2).subtract(box(1, 1, 5))", 6.0),
        ("cube(2).intersect(cube(2).translate(1, 1, 1))", 1.0),
        ("cube(2).bisect([0, 0, 0], [0, 1, 0])", 4.0),
        ("cube(2).bisect([0, 0.5, 0], [0, 1, 0], true)", 2.0),
        ("cube(1).translate(0.5, 0, 0).mirror(\"x\")", 2.0),
        ("cube(1).array(3, [2, 0, 0])", 3.0),
        ("cube(1).array({count: 2, offset: [0, 0, 2]})", 2.0),
        ("cube(1).solidify(0.1, {offset: 1})", 0.728),
        ("cube(2).subdivide_smooth(0 + 1).weld()", 0.0),
        ("cube(2).bevel(0.1, 2, 30)", 0.0),
        ("cube(2).twist(\"y\", 10).taper(\"y\", 0.5).bend(\"x\", 5, \"y\").displace(0.01).smooth(0.1, 1)", 0.0),
        ("sphere(1, 12, 24).decimate(0.5)", 0.0),
        ("torus(1, 0.2).lattice({points: [{ijk: [1, 1, 1], delta: [0.2, 0, 0]}]})", 0.0),
        ("extrude(gear_points(9), 0.2).merge(extrude(star_points(5), 0.1).translate(3, 0, 0)).merge(extrude(arch_points(), 1).translate(9, 0, 0))", 0.0),
        ("sweep(sample_spline([[0, 0, 0], [1, 1, 0], [2, 0, 1]], 6), 0.1, {sides: 6})", 0.0),
        ("extrude(sample_spline([[0, 0], [1, 0], [1, 1]], 4, true), 1)", 0.0),
    ] {
        let mesh = made(&format!("return {code}"));
        if volume > 0.0 {
            assert!((signed_volume(&mesh) - volume).abs() < 0.01 * volume, "{code}: {}", signed_volume(&mesh));
        }
    }
    let painted = mesh("return cube(1).paint(1, 0, 0) + cube(1).translate(2, 0, 0)", &json!({})).unwrap();
    assert!(painted.colors[0] == [1.0, 0.0, 0.0] && painted.colors[9] == [1.0; 3]);
}

/// Agents only know what the tool list says.
#[test]
fn everything_in_the_reference_exists() {
    let list = reference();
    for (name, call) in functions::samples() {
        let said = log(&format!("log({call})"));
        assert!(!said.contains("There is no") && !said.contains("has no method"), "{name}: {call}: {said}");
        assert!(list.contains(&format!("{name}(")), "{name}");
    }
}

fn editor() -> Editor {
    let mut e = Editor::new();
    e.scene = Scene::empty();
    e
}

fn done(e: &mut Editor, args: Value) -> Value {
    let answer = e.call("run_geometry_script", args);
    assert!(answer.ok, "{}", answer.message);
    answer.data
}

#[track_caller]
fn bounds(data: &Value, low: [f32; 3], high: [f32; 3]) {
    for (key, wanted) in [("world_bounds_min", low), ("world_bounds_max", high)] {
        let got = parse_vec3(&data[key], glam::Vec3::NAN);
        assert!(got.abs_diff_eq(wanted.into(), 2e-3), "{key}: {got} instead of {wanted:?}");
    }
}

const SHELF: &str = r#"
    let count = param("shelves", 4)
    let w = param("width", 1.2)
    let h = 1.8
    for side in [-1, 1] {
        emit("Side", box(0.04, h, 0.3), {position: [side * w / 2, h / 2, 0], color: [0.5, 0.35, 0.2], roughness: 0.8})
    }
    for i in 0..count {
        emit("Board " + (i + 1), box(w, 0.03, 0.3).translate(0, 0.08 + i * (h - 0.16) / (count - 1), 0))
    }
"#;

#[test]
fn a_group_is_made_again_with_its_comments_and_colours() {
    let mut e = editor();
    let first = done(&mut e, json!({"code": SHELF, "group": "Shelf", "position": [5, 0, 0]}));
    let names: Vec<&str> = first["parts"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Shelf/Side", "Shelf/Side 2", "Shelf/Board 1", "Shelf/Board 2", "Shelf/Board 3", "Shelf/Board 4"]);
    bounds(&first, [4.38, 0.0, -0.15], [5.62, 1.8, 0.15]);
    assert!(first["recipe"].is_null());
    assert_eq!((e.scene.objects[0].color, e.scene.objects[0].roughness), ([0.5, 0.35, 0.2], 0.8));
    let board = first["parts"][3]["object_id"].as_u64().unwrap();
    assert!(e.call("set_material", json!({"object_id": board, "color": [1, 0, 0]})).ok);
    assert!(e.call("add_primitive", json!({"shape": "cube", "name": "Shelfish"})).ok);

    let again = done(&mut e, json!({"code": SHELF, "params": {"shelves": 2, "width": 2}, "group": "shelf", "clear_group": true}));
    assert_eq!((again["made_again"].as_u64(), e.scene.objects.len()), (Some(4), 5));
    let kept = e.scene.objects.iter().find(|o| o.id == board).unwrap();
    assert_eq!((kept.name.as_str(), kept.color), ("Shelf/Board 2", [1.0, 0.0, 0.0]));
    bounds(&again, [-1.02, 0.0, -0.15], [1.02, 1.8, 0.15]);
    assert!(e.call("undo", json!({})).ok);
    assert_eq!(e.scene.objects.len(), 7);

    // Without clear_group there are two.
    done(&mut e, json!({"code": SHELF, "group": "Shelf"}));
    let names: HashSet<String> = e.scene.objects.iter().map(|o| o.name.to_lowercase()).collect();
    assert_eq!((names.len(), e.scene.objects.len()), (13, 13));

    // The whole can be turned and made larger.
    let mut e = editor();
    let turned = done(&mut e, json!({"code": SHELF, "rotation_deg": [0, 90, 0], "scale": [2, 2, 2]}));
    bounds(&turned, [-0.3, 0.0, -1.24], [0.3, 3.6, 1.24]);
}

#[test]
fn a_part_keeps_its_script() {
    let mut e = editor();
    let code = "let h = param(\"height\", 1)\nlog(\"h\", h)\nemit(\"Post\", box(1, h, 1), {position: [0, h / 2, 0], metallic: 0.9})";
    let first = done(&mut e, json!({"code": code, "position": [3, 0, 0]}));
    let id = first["object_id"].as_u64().unwrap();
    assert_eq!(first["log"], json!(["h 1"]));
    bounds(&first, [2.5, 0.0, -0.5], [3.5, 1.0, 0.5]);
    assert_eq!(e.scene.objects[0].metallic, 0.9);
    let call = |e: &mut Editor, tool: &str, args: Value| {
        let mut args = args;
        args["object_id"] = json!(id);
        e.call(tool, args)
    };
    assert!(call(&mut e, "add_modifier", json!({"modifier": {"type": "bevel_edges", "width": 0.1}})).ok);
    // It stands on the ground, also when it is taller.
    let taller = call(&mut e, "update_part_recipe", json!({"params": {"height": 3}}));
    assert!(taller.ok, "{}", taller.message);
    bounds(&taller.data, [2.5, 0.0, -0.5], [3.5, 3.0, 0.5]);
    assert!(taller.data["recipe"]["code"].is_null() && e.scene.objects[0].mesh.faces.len() > 6);

    // The code is there to read for one part, not in every list.
    assert_eq!(e.call("get_scene_info", json!({"object_ids": [id]})).data["objects"][0]["recipe"]["code"], code);
    assert!(e.call("add_primitive", json!({"shape": "cube", "position": [9, 0, 0]})).ok);
    let all = e.call("get_scene_info", json!({})).data;
    assert_eq!(all["objects"][0]["recipe"], json!({"kind": "script", "params": {"height": 3}}));

    let path = std::env::temp_dir().join(format!("script_{}.spatial.json", std::process::id()));
    project::save(&path, &e.scene, &e.camera).unwrap();
    e.scene = project::load(&path).unwrap().scene;
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(project::backup_path(&path));
    let wider = call(&mut e, "update_part_recipe", json!({"code": code.replace("box(1", "box(2")}));
    assert!(wider.ok, "{}", wider.message);
    bounds(&wider.data, [2.0, 0.0, -0.5], [4.0, 3.0, 0.5]);

    let before = crate::review::object_hash(&e.scene.objects[0]);
    for (args, wanted) in [
        (json!({"params": {"hieght": 2}}), "does not use the parameter `hieght`; did you mean `height`?"),
        (json!({"params": {"height": 0}}), "Line 3: box"),
        (json!({"code": "emit(\"A\", cube(1)) emit(\"B\", cube(1))"}), "expected `;` or a new line"),
        (json!({"code": "emit(\"A\", cube(param(\"height\")))\nemit(\"B\", cube(1))"}), "has to make one mesh, and this makes 2"),
        (json!({"code": "log(param(\"height\"))"}), "made nothing"),
    ] {
        let answer = call(&mut e, "update_part_recipe", args.clone());
        assert!(!answer.ok && answer.message.contains(wanted), "{args}: {}", answer.message);
    }
    assert_eq!(crate::review::object_hash(&e.scene.objects[0]), before);

    let cube = e.scene.objects[1].id;
    let refused = e.call("update_part_recipe", json!({"object_id": cube, "code": "return cube(1)"}));
    assert!(!refused.ok && refused.message.contains("Pass kind: script"), "{}", refused.message);
    let script = e.call("update_part_recipe", json!({"object_id": cube, "kind": "script", "code": "return cube(4)"}));
    assert!(script.ok, "{}", script.message);
    close(signed_volume(&e.scene.objects[1].mesh), 64.0);
}

#[test]
fn a_script_call_that_cannot_work_is_refused() {
    let mut e = editor();
    for (args, wanted) in [
        (json!({"code": "let a = 1"}), "made nothing"),
        (json!({"code": "return cube(1)", "clear_group": true}), "`clear_group` does nothing without group"),
        (json!({"code": SHELF, "parametric": true}), "Only one part can keep its script, and this makes 6"),
        (json!({"code": SHELF, "name": "Shelf"}), "`name` is for the mesh that a script returns"),
        (json!({"code": SHELF, "params": {"shelfs": 2}}), "did you mean `shelves`?"),
        (json!({"code": "emit(\"A\", cube(1), {rotation_deg: [0, 30, 0]})", "parametric": false, "scale": [1, 1, 2]}), "would skew 'A'"),
        (json!({}), "needs `code`"),
    ] {
        let answer = e.call("run_geometry_script", args.clone());
        assert!(!answer.ok && answer.message.contains(wanted), "{args}: {}", answer.message);
    }
    assert!(e.scene.objects.is_empty());

    // What is returned is a part too, next to what is emitted.
    let both = done(&mut e, json!({"code": "emit(\"A\", cube(1))\nreturn cube(2).paint(0, 1, 0)", "name": "B"}));
    assert_eq!(both["parts"][1]["name"], "B");
    assert!(e.scene.objects[1].color == [1.0; 3] && e.scene.objects.iter().all(|o| o.recipe.is_none()));
}

#[test]
fn a_spiral_staircase_is_closed_everywhere() {
    let code = r#"
        let steps = param("steps", 8)
        let rise = 0.22
        emit("Pole", cylinder(0.12, steps * rise + 0.4, 12).translate(0, steps * rise / 2, 0), {metallic: 0.7})
        let rail = []
        for i in 0..steps {
            let y = (i + 0.5) * rise
            let tread = box(1, 0.06, 0.35)
                .bevel(0.01, 1, 35)
                .translate(0.5, y, 0)
                .rotate(0, i * 28, 0)
            emit("Step " + i, tread, {color: [0.65, 0.45, 0.25]})
            rail.push([cos(rad(i * 28)), y + 0.9, -sin(rad(i * 28))])
        }
        emit("Handrail", sweep(sample_spline(rail, 4), 0.04, {sides: 8}))
    "#;
    let output = run_script(code, &json!({"steps": 6})).unwrap();
    assert_eq!(output.parts.len(), 8);
    for part in &output.parts {
        let report = check_mesh(&part.mesh);
        assert!(report.watertight && !report.inside_out, "{}: {report:?}", part.name);
    }
}

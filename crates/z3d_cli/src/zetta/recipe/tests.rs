//! The SDK's own pipeline tests (`packages/sdk/test/pipeline/*.test.ts`), ported: recipe in, graph
//! out and back, the Generate form's parity vectors, every request, every rule and every warning.

use serde_json::{Value, json};

use super::catalogue::{self, ALL_NODE_KINDS, input_port, output_type};
use super::doc::{Compiled, DecompileOptions, build_step_settings};
use super::form::{self, POLYGON_MAX, POLYGON_MIN, QUALITY_POLYGONS, apply_form_patch, build_create_request, default_polygon_count, derive_spec, has_custom_polygon_count, parameter_problems, polygon_bounds, quality_for_polygons};
use super::js::deep_equal_values;
use super::request::{Context, incoming_type, node_problems, request_for, views_request, with_requests};
use super::rules::{self, ValidateOptions, can_connect, check_graph, fan_out_nodes, graph_warnings, parse_graph, per_run_in, problem_from_server, run_input_problems, seed_type, set_on_each_run, step_positions, topological_order, validate_graph, validate_seeds};
use super::runs::{for_new_run, new_run_graph, normalize_graph, run_graph_changes, run_graph_for, server_run_copy};
use super::settings::{default_settings, settings_with_defaults, to_friendly_value, to_raw_value};
use super::{CompileOptions, Data, Edge, Graph, Map, Node, Problem, compile_pipeline, decompile_pipeline, run_node_change, schema};

/* ---------------------------------------------------------------------------------- helpers */

fn m(v: Value) -> Map {
    v.as_object().cloned().unwrap_or_default()
}

fn doc(yaml: &str) -> Data {
    Data::from_yaml(yaml).unwrap()
}

fn compiled_with(d: &Data, options: CompileOptions) -> (Graph, Option<String>, Vec<String>) {
    match compile_pipeline(d, options) {
        Compiled::Ok { graph, title, warnings } => (graph, title, warnings),
        Compiled::Refused { problems, .. } => panic!("expected a graph, got {problems:?}"),
    }
}

fn compiled(yaml: &str) -> (Graph, Option<String>, Vec<String>) {
    compiled_with(&doc(yaml), CompileOptions::default())
}

fn loose(d: &Data) -> Graph {
    compiled_with(d, CompileOptions { validate: false, ..CompileOptions::default() }).0
}

fn refused(yaml: &str) -> Vec<Problem> {
    match compile_pipeline(&doc(yaml), CompileOptions::default()) {
        Compiled::Ok { .. } => panic!("expected problems"),
        Compiled::Refused { problems, .. } => problems,
    }
}

fn node<'a>(g: &'a Graph, id: &str) -> &'a Node {
    g.node(id).unwrap_or_else(|| panic!("no step {id}"))
}

fn settings<'a>(g: &'a Graph, id: &str) -> &'a Map {
    node(g, id).settings.as_ref().unwrap()
}

fn request<'a>(g: &'a Graph, id: &str) -> &'a Map {
    node(g, id).request.as_ref().unwrap()
}

fn wires(g: &Graph) -> Vec<String> {
    g.edges.iter().map(Edge::wire).collect()
}

fn same(a: &Value, b: &Value) -> bool {
    deep_equal_values(a, b)
}

/// `expect(actual).toMatchObject(expected)`: every key of `expected` is in `actual`, the same.
fn matches(actual: &Value, expected: &Value) -> bool {
    match (actual, expected) {
        (Value::Object(a), Value::Object(e)) => e.iter().all(|(k, v)| a.get(k).is_some_and(|x| matches(x, v))),
        _ => same(actual, expected),
    }
}

fn modifiers(r: &Map) -> Vec<String> {
    r["spec"]["generation"]["modifiers"].as_array().unwrap().iter().map(|m| m.as_str().unwrap().to_string()).collect()
}

/// A graph without its edge ids or edge order, which a recipe doesn't carry.
fn comparable(g: &Graph) -> (Vec<Value>, Vec<String>) {
    let mut w = wires(g);
    w.sort();
    (g.to_value()["nodes"].as_array().unwrap().clone(), w)
}

fn assert_same_graph(a: &Graph, b: &Graph) {
    let (an, aw) = comparable(a);
    let (bn, bw) = comparable(b);
    assert_eq!(aw, bw);
    assert_eq!(an.len(), bn.len());
    for (x, y) in an.iter().zip(&bn) {
        assert!(same(x, y), "{x}\n!=\n{y}");
    }
}

fn rn(id: &str, kind: &str, request: Value) -> Node {
    Node { request: Some(m(request)), ..Node::new(id, kind) }
}

fn sn(id: &str, kind: &str, settings: Option<Value>) -> Node {
    Node { settings: Some(settings.map(m).unwrap_or_else(|| default_settings(kind))), ..Node::new(id, kind) }
}

fn e(source: &str, target: &str) -> Edge {
    eh(source, target, "out", "in")
}

fn eh(source: &str, target: &str, sh: &str, th: &str) -> Edge {
    Edge::new(&format!("{source}-{target}-{sh}"), source, sh, target, th)
}

fn graph(nodes: Vec<Node>, edges: Vec<Edge>) -> Graph {
    Graph { nodes, edges, ..Graph::default() }
}

fn codes(problems: &[Problem]) -> Vec<&str> {
    problems.iter().map(|p| p.code.as_str()).collect()
}

fn messages(problems: &[Problem]) -> Vec<&str> {
    problems.iter().map(|p| p.message.as_str()).collect()
}

fn validate(g: &Graph) -> Vec<Problem> {
    validate_graph(g, ValidateOptions::default())
}

fn with_seed_asset(g: &Graph) -> Vec<Problem> {
    validate_graph(g, ValidateOptions { require_seed_asset: true, ..ValidateOptions::default() })
}

fn p(code: &str, node: Option<&str>, field: Option<&str>, message: &str) -> Problem {
    Problem { code: code.into(), node_id: node.map(str::to_string), field: field.map(str::to_string), message: message.into() }
}

fn examples() -> Vec<Data> {
    schema::examples().into_iter().map(|(_, _, d)| d).collect()
}

const RIGGED: &str = "
version: 1
title: Picture to rigged character
steps:
  photo: { kind: seed_picture }
  clean: { kind: remove_background, from: photo }
  model: { kind: generate_3d, from: clean, engine: n25, quality: high, output: textured }
  rig: { kind: rigging, from: model, rigType: biped, rigSpec: standard, format: fbx }
";

/* ------------------------------------------------------------------------ doc.test.ts: compile */

#[test]
fn compile_turns_the_friendly_document_into_the_graph_the_editor_would_make() {
    let (g, title, warnings) = compiled(RIGGED);
    assert_eq!(title.as_deref(), Some("Picture to rigged character"));
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(g.version, 1);
    let laid: Vec<(&str, &str, (f64, f64))> = g.nodes.iter().map(|n| (n.id.as_str(), n.kind.as_str(), n.position)).collect();
    assert_eq!(laid, [("photo", "seed_picture", (0.0, 0.0)), ("clean", "remove_background", (300.0, 0.0)), ("model", "generate_3d", (600.0, 0.0)), ("rig", "rigging", (900.0, 0.0))]);
    assert_eq!(g.edges, vec![Edge::new("e1", "photo", "out", "clean", "in"), Edge::new("e2", "clean", "out", "model", "in"), Edge::new("e3", "model", "out", "rig", "in")]);
    assert_eq!(settings(&g, "photo"), &m(json!({ "source": null })));
    assert!(request(&g, "photo").is_empty());
    assert!(same(&json!(settings(&g, "model")), &json!(default_settings("generate_3d"))));
    assert!(same(&json!(settings(&g, "rig")), &json!({ "rigType": "biped", "spec": "standard", "outFormat": "fbx" })));
    assert!(same(&json!(request(&g, "rig")), &json!({ "spec": { "postProcess": ["auto_rigging"] }, "rigOutFormat": "fbx" })));
}

#[test]
fn compiles_every_example_and_validates_it() {
    for d in examples() {
        assert!(matches!(compile_pipeline(&d, CompileOptions::default()), Compiled::Ok { .. }));
    }
}

#[test]
fn wires_isolate_parts_outputs_drawn_views_and_per_part_branches() {
    let g = compiled_with(&examples()[1], CompileOptions::default()).0;
    assert_eq!(wires(&g), ["photo.out->split.in", "split.character->views.in", "views.out->hero.in", "hero.out->heroRig.in", "split.each->props.in", "props.out->propsUv.in"]);
    assert!(modifiers(request(&g, "hero")).contains(&"multi_view".to_string()));
    assert!(matches(&json!(settings(&g, "split")), &json!({ "pose": "a", "maxParts": 4 })));
    assert!(matches(&json!(settings(&g, "props")), &json!({ "model": "np15", "polygonCount": "8000" })));
    assert!(matches(&json!(request(&g, "props")), &json!({ "faceCount": 8000 })));
    assert_eq!(node(&g, "views").position, (600.0, 0.0));
    assert_eq!(node(&g, "props").position, (600.0, 200.0));
}

#[test]
fn takes_one_part_on_its_own_branch() {
    let (g, _, _) = compiled("steps: { photo: { kind: seed_picture }, iso: { kind: isolate_parts, from: photo, extraParts: [sword] }, sword: { kind: generate_3d, from: 'iso.part:sword' } }");
    assert!(wires(&g).contains(&"iso.part:sword->sword.in".to_string()));
}

#[test]
fn takes_from_as_a_string_a_list_or_an_object_by_input() {
    let steps = |from: &str| format!("steps: {{ photo: {{ kind: seed_picture }}, model: {{ kind: generate_3d, from: photo }}, tex: {{ kind: texture, from: {from}, prompt: oak }} }}");
    assert!(wires(&compiled(&steps("model")).0).contains(&"model.out->tex.in".to_string()));
    let (listed, _, warnings) = compiled(&steps("[model, photo]"));
    assert!(wires(&listed).contains(&"model.out->tex.in".to_string()) && wires(&listed).contains(&"photo.out->tex.reference".to_string()));
    assert!(warnings.join(" ").contains("no longer has this input"));
    assert!(wires(&compiled(&steps("{ in: model, reference: photo }")).0).contains(&"photo.out->tex.reference".to_string()));
}

#[test]
fn accepts_other_spellings_of_a_value_in_any_case() {
    let (g, _, _) = compiled(
        "steps: { photo: { kind: seed_picture }, iso: { kind: isolate_parts, from: photo, pose: A }, gen: { kind: generate_3d, from: iso.character, quality: high-res, polygonType: quads, textureAlignment: original_image }, tex: { kind: texture, from: gen, tier: retexture_hd, prompt: gold } }",
    );
    assert_eq!(settings(&g, "iso")["pose"], "a");
    assert!(matches(&json!(settings(&g, "gen")), &json!({ "quality": "high-res", "polygonType": "quadrilateral", "textureAlignment": "original_image" })));
    assert_eq!(request(&g, "tex")["spec"], json!({ "postProcess": ["retexture_hd"] }));
}

#[test]
fn settles_the_generate_form_as_the_studio_does_engine_rung_topology_then_the_count() {
    let settings_for = |fields: &str, kind: &str| {
        let (g, _, _) = compiled(&format!("steps: {{ photo: {{ kind: seed_picture }}, gen: {{ kind: {kind}, from: photo, {fields} }} }}"));
        settings(&g, "gen").clone()
    };
    assert_eq!(settings_for("engine: n1, quality: ultra", "generate_3d")["polygonCount"], "1000000");
    assert_eq!(settings_for("quality: ultra", "generate_3d")["polygonCount"], "2000000");
    assert_eq!(settings_for("engine: np15, polygonType: quad", "generate_smart_3d")["polygonCount"], "25000");
    assert_eq!(settings_for("quality: ultra, polygonCount: 500000", "generate_3d")["polygonCount"], "500000");
    assert!(matches(&json!(settings_for("segmentParts: true", "generate_3d")), &json!({ "output": "geometry", "polygonType": "triangle" })));
}

#[test]
fn says_when_the_studios_rules_change_what_was_asked() {
    let (g, _, warnings) = compiled("steps: { photo: { kind: seed_picture }, gen: { kind: generate_smart_3d, from: photo, quality: low } }");
    assert_eq!(settings(&g, "gen")["quality"], "high-res");
    assert_eq!(warnings, ["Step \"gen\": quality is high, not low: Zetta Np1's rules changed it, as the Studio does."]);
    let (g, _, warnings) = compiled("steps: { photo: { kind: seed_picture }, gen: { kind: generate_3d, from: photo, engine: n1, quality: high, polygonCount: 9000 } }");
    assert_eq!(settings(&g, "gen")["quality"], "low-poly");
    assert!(warnings[0].contains("quality is low, not high"));
}

#[test]
fn treats_any_bone_naming_but_those_offered_as_standard_and_never_repeats_it() {
    let (g, _, warnings) = compiled("steps: { m: { kind: seed_model }, rig: { kind: rigging, from: m, rigSpec: legacy-x } }");
    assert_eq!(settings(&g, "rig")["spec"], "standard");
    assert_eq!(warnings, ["Step \"rig\": Unknown bone-naming value replaced with standard."]);
    let (g, _, warnings) = compiled("steps: { m: { kind: seed_model }, rig: { kind: rigging, from: m, settings: { spec: legacy-x } } }");
    assert_eq!(settings(&g, "rig")["spec"], "standard");
    assert!(!g.to_value().to_string().contains("legacy-x") && !warnings.join(" ").contains("legacy-x"));
}

#[test]
fn applies_raw_settings_after_the_friendly_ones_keeping_keys_it_does_not_know() {
    let (g, _, _) = compiled("steps: { photo: { kind: seed_picture }, iso: { kind: isolate_parts, from: photo, settings: { knownParts: [{ key: sword, label: sword }] } } }");
    assert_eq!(settings(&g, "iso")["knownParts"], json!([{ "key": "sword", "label": "sword" }]));
}

#[test]
fn uses_a_raw_request_as_it_is() {
    let (g, _, warnings) = compiled("steps: { m: { kind: seed_model }, topo: { kind: retopology, from: m, request: { model: r1, faceCount: 900 } } }");
    assert!(node(&g, "topo").settings.is_none());
    assert_eq!(request(&g, "topo"), &m(json!({ "model": "r1", "faceCount": 900 })));
    assert!(warnings.is_empty());
}

#[test]
fn places_steps_the_layout_names_and_lays_out_the_rest() {
    let mut d = doc(RIGGED);
    d.set("layout", doc("{ rig: { x: 5, y: 7 }, ghost: { x: 1, y: 1 } }"));
    let (g, _, warnings) = compiled_with(&d, CompileOptions::default());
    assert_eq!(node(&g, "rig").position, (5.0, 7.0));
    assert_eq!(node(&g, "clean").position, (300.0, 0.0));
    assert_eq!(warnings, ["layout names no step \"ghost\"; it was ignored."]);
}

#[test]
fn names_what_each_run_must_give() {
    let (_, _, warnings) = compiled_with(&examples()[2], CompileOptions::default());
    assert_eq!(warnings, ["Step \"paint\": each run must give it — AI texturing: describe the texture or add a reference picture."]);
}

#[test]
fn warns_about_legacy_kinds_and_ignores_unknown_top_level_keys() {
    let (_, _, warnings) = compiled("{ description: x, steps: { m: { kind: seed_model }, out: { kind: export, from: m, format: obj } } }");
    assert_eq!(warnings, ["\"description\" is not part of a pipeline document and was ignored.", "Step \"out\": Export is no longer offered by the editor; the step still runs."]);
}

#[test]
fn refuses_a_graph_with_problems_unless_asked_not_to() {
    let draft = "steps: { photo: { kind: seed_picture }, edit: { kind: ai_edit, from: photo }, topo: { kind: retopology } }";
    let found: Vec<(String, Option<String>)> = refused(draft).into_iter().map(|p| (p.code, p.node_id)).collect();
    assert_eq!(found, [("INPUT_NOT_CONNECTED".to_string(), Some("topo".to_string())), ("PROMPT_MISSING".into(), Some("edit".into()))]);
    assert!(matches!(compile_pipeline(&doc(draft), CompileOptions { validate: false, ..CompileOptions::default() }), Compiled::Ok { .. }));
}

#[test]
fn refuses_a_type_mismatch_through_validation() {
    assert_eq!(refused("steps: { photo: { kind: seed_picture }, topo: { kind: retopology, from: photo } }"), [p("PORT_MISMATCH", Some("topo"), None, "This input takes a mesh, not a picture.")]);
    assert_eq!(
        refused("steps: { photo: { kind: seed_picture }, gen: { kind: generate_smart_3d_multiview, from: photo } }")[0].message,
        "Multi-view - Smart 3D takes pictures of each side — connect a Multi-view seed or Draw views, or use Generate Smart 3D for one picture."
    );
}

#[test]
fn reads_an_older_recipe_a_one_picture_generation_fed_views_as_its_multi_view_step() {
    let (g, _, warnings) = compiled("steps: { photo: { kind: seed_picture }, views: { kind: draw_views, from: photo }, gen: { kind: generate_3d, from: views, quality: ultra } }");
    assert_eq!(node(&g, "gen").kind, "generate_3d_multiview");
    assert_eq!(settings(&g, "gen")["quality"], "ultra");
    assert!(modifiers(request(&g, "gen")).contains(&"multi_view".to_string()));
    assert_eq!(warnings, ["Step \"gen\": generate_3d takes one picture; fed pictures of each side it is generate_3d_multiview — write that kind."]);
}

#[test]
fn compiles_a_multi_view_seed_into_multi_view_steps_and_asks_each_run_for_what_it_gives() {
    let (g, _, warnings) = compiled_with(&examples()[3], CompileOptions::default());
    assert_eq!(wires(&g), ["photos.out->model.in", "model.out->paint.in", "photos.out->paint.views", "paint.out->uv.in"]);
    assert_eq!((node(&g, "photos").kind.as_str(), settings(&g, "photos").is_empty(), request(&g, "photos").is_empty()), ("seed_views", true, true));
    assert!(matches(&json!(settings(&g, "model")), &json!({ "model": "np15", "polygonCount": "12000" })));
    assert!(matches(&json!(request(&g, "model")), &json!({ "model": "np15", "faceCount": 12000 })));
    assert!(matches(&json!(request(&g, "paint")), &json!({ "spec": { "postProcess": ["retexture_hd"] }, "referenceViews": [], "removeReferenceBackground": true })));
    assert!(warnings.is_empty());
    let mut unwired = examples()[3].clone();
    let mut steps = unwired.get("steps").unwrap().clone();
    steps.set("paint", doc("{ kind: texture_multiview, from: model }"));
    unwired.set("steps", steps);
    let (_, _, warnings) = compiled_with(&unwired, CompileOptions::default());
    assert_eq!(warnings, ["Step \"paint\": each run must give it — Multi-view - AI texturing: add the pictures of each side — a front one at least."]);
}

#[test]
fn takes_pictures_of_each_side_as_front_back_left_right_the_front_required() {
    let steps = |views: &str| format!("steps: {{ m: {{ kind: seed_model }}, paint: {{ kind: texture_multiview, from: m, views: {views} }} }}");
    let (g, _, warnings) = compiled(&steps("{ back: { gen2dPostId: 4 }, front: { uploadKey: inputImg/7/f.png, name: f.png } }"));
    assert!(same(&settings(&g, "paint")["referenceViews"], &json!({ "front": { "uploadKey": "inputImg/7/f.png", "name": "f.png" }, "back": { "gen2dPostId": 4 } })));
    assert!(same(&request(&g, "paint")["referenceViews"], &json!([{ "viewType": "front", "uploadKey": "inputImg/7/f.png", "name": "f.png" }, { "viewType": "back", "gen2dPostId": 4 }])));
    assert!(warnings.is_empty());
    assert_eq!(refused(&steps("{ back: { gen2dPostId: 4 } }"))[0], p("SETTING_INVALID", Some("paint"), Some("views"), "views needs a front picture."));
    assert_eq!(refused(&steps("{ front: { gen2dPostId: 4 }, top: { gen2dPostId: 5 } }"))[0].message, "views names sides front, back, left, right only.");
    assert_eq!(refused(&steps("{ front: f.png }"))[0].code, "SETTING_INVALID");
}

#[test]
fn gives_a_multi_view_seed_no_settings() {
    assert_eq!(refused("steps: { photos: { kind: seed_views, views: {} } }")[0].message, "seed_views has no settings: each run is given its pictures of each side as a seed.");
}

#[test]
fn every_document_problem() {
    let base = "photo: { kind: seed_picture }";
    let long_title = "x".repeat(201);
    let cases: Vec<(&str, String)> = vec![
        ("DOC_INVALID", "nope".into()),
        ("DOC_INVALID", "[steps]".into()),
        ("VERSION_UNSUPPORTED", format!("{{ version: 2, steps: {{ {base} }} }}")),
        ("TITLE_INVALID", format!("{{ title: {long_title}, steps: {{ {base} }} }}")),
        ("STEPS_INVALID", "{ steps: {} }".into()),
        ("STEPS_INVALID", "{ steps: [{ kind: seed_picture }] }".into()),
        ("STEP_ID_INVALID", format!("{{ steps: {{ {base}, 'bad id': {{ kind: remove_background, from: photo }} }} }}")),
        ("STEP_INVALID", format!("{{ steps: {{ {base}, cut: remove_background }} }}")),
        ("UNKNOWN_KIND", format!("{{ steps: {{ {base}, cut: {{ kind: teleport, from: photo }} }} }}")),
        ("LABEL_INVALID", format!("{{ steps: {{ {base}, cut: {{ kind: remove_background, from: photo, label: 7 }} }} }}")),
        ("SETTINGS_INVALID", format!("{{ steps: {{ {base}, cut: {{ kind: remove_background, from: photo, settings: [] }} }} }}")),
        ("REQUEST_INVALID", format!("{{ steps: {{ {base}, cut: {{ kind: remove_background, from: photo, request: x }} }} }}")),
        ("UNKNOWN_SETTING", format!("{{ steps: {{ {base}, cut: {{ kind: remove_background, from: photo, strength: 2 }} }} }}")),
        ("UNKNOWN_SETTING", "{ steps: { photo: { kind: seed_picture, uploadKey: inputImg/7/a.png } } }".into()),
        ("SETTING_INVALID", format!("{{ steps: {{ {base}, gen: {{ kind: generate_3d, from: photo, engine: np15 }} }} }}")),
        ("SETTING_INVALID", format!("{{ steps: {{ {base}, iso: {{ kind: isolate_parts, from: photo, maxParts: 40 }} }} }}")),
        ("SETTING_INVALID", format!("{{ steps: {{ {base}, iso: {{ kind: isolate_parts, from: photo, identify: 'yes' }} }} }}")),
        ("SETTING_INVALID", format!("{{ steps: {{ {base}, views: {{ kind: draw_views, from: photo, views: [top] }} }} }}")),
        ("SETTING_INVALID", format!("{{ steps: {{ {base}, gen: {{ kind: generate_3d, from: photo, polygonCount: 1.5 }} }} }}")),
        ("FROM_INVALID", "{ steps: { photo: { kind: seed_picture, from: photo } } }".into()),
        ("FROM_INVALID", format!("{{ steps: {{ {base}, cut: {{ kind: remove_background, from: [photo, photo] }} }} }}")),
        ("FROM_INVALID", format!("{{ steps: {{ {base}, cut: {{ kind: remove_background, from: 7 }} }} }}")),
        ("UNKNOWN_STEP", format!("{{ steps: {{ {base}, cut: {{ kind: remove_background, from: picture }} }} }}")),
        ("UNKNOWN_OUTPUT", format!("{{ steps: {{ {base}, cut: {{ kind: remove_background, from: photo.each }} }} }}")),
        ("OUTPUT_AMBIGUOUS", format!("{{ steps: {{ {base}, iso: {{ kind: isolate_parts, from: photo }}, gen: {{ kind: generate_3d, from: iso }} }} }}")),
        ("UNKNOWN_INPUT", format!("{{ steps: {{ {base}, cut: {{ kind: remove_background, from: {{ side: photo }} }} }} }}")),
        ("LAYOUT_INVALID", format!("{{ steps: {{ {base} }}, layout: {{ photo: {{ x: left }} }} }}")),
    ];
    for (code, yaml) in cases {
        let found = refused(&yaml);
        assert!(codes(&found).contains(&code), "{code} in {yaml}: {found:?}");
    }
}

#[test]
fn never_repeats_a_refused_value_and_lists_what_is_allowed() {
    let base = "photo: { kind: seed_picture }";
    assert_eq!(refused(&format!("steps: {{ {base}, gen: {{ kind: generate_3d, from: photo, engine: secret-engine }} }}")), [p("SETTING_INVALID", Some("gen"), Some("engine"), "engine must be one of: n25.")]);
    assert_eq!(refused(&format!("steps: {{ {base}, cut: {{ kind: remove_background, from: photo, strength: 2 }} }}"))[0].message, "remove_background has no settings.");
    assert_eq!(refused(&format!("steps: {{ {base}, rig: {{ kind: rigging, from: photo, bones: 3 }} }}"))[0].message, "rigging has no setting \"bones\". Its settings: rigType, rigSpec, format.");
    assert_eq!(
        refused(&format!("steps: {{ {base}, iso: {{ kind: isolate_parts, from: photo }}, gen: {{ kind: generate_3d, from: iso }} }}"))[0].message,
        "iso (isolate_parts) has several outputs: write iso.character, iso.each, iso.part:<key>."
    );
}

/* ---------------------------------------------------------------------- doc.test.ts: decompile */

/// A graph as the web editor saves one: nodes added from the palette, edited through the forms,
/// autosaved with requests.
fn editor_graph() -> Graph {
    let form_of = |kind: &str, patches: &[Value]| patches.iter().fold(default_settings(kind), |f, patch| apply_form_patch(&f, &m(patch.clone())));
    let add = |id: &str, kind: &str, settings: Map, position: (f64, f64), label: Option<&str>| Node { position, settings: Some(settings), label: label.map(str::to_string), ..Node::new(id, kind) };
    let with = |kind: &str, extra: Value| super::js::spread(&default_settings(kind), &m(extra));
    let nodes = vec![
        add("seed-picture-kkkkkk1", "seed_picture", default_settings("seed_picture"), (40.0, 80.0), None),
        add("isolate-parts-kkkkkk2", "isolate_parts", with("isolate_parts", json!({ "sensitivity": "medium", "knownParts": [{ "key": "sword", "label": "Sword" }] })), (320.0, 90.0), None),
        add("draw-views-kkkkkk3", "draw_views", m(json!({ "views": ["back", "left"] })), (610.0, 12.0), None),
        add("generate-3d-multiview-kkkkkk4", "generate_3d_multiview", form_of("generate_3d", &[json!({ "quality": "ultra" }), json!({ "polygonCount": "500000", "polygonCountTyped": true })]), (900.0, 0.0), Some("Hero")),
        add("rigging-kkkkkk5", "rigging", with("rigging", json!({ "rigType": "quadruped", "spec": "mixamo" })), (1200.0, 0.0), None),
        add("generate-smart-3d-kkkkkk6", "generate_smart_3d", form_of("generate_smart_3d", &[json!({ "model": "np15" }), json!({ "polygonType": "quadrilateral" })]), (620.0, 300.0), None),
        add("retopology-kkkkkk7", "retopology", with("retopology", json!({ "faces": 6000, "bake": false })), (910.0, 310.0), None),
        add("texture-kkkkkk8", "texture", with("texture", json!({ "tier": "retexture_8k", "alignment": "geometry", "reference": null })), (1210.0, 300.0), None),
        add("smart-uv-kkkkkk9", "smart_uv", with("smart_uv", json!({ "orientation": "-x" })), (1500.0, 300.0), None),
        add("ai-edit-kkkkkka", "ai_edit", with("ai_edit", json!({ "askAtRun": true, "model": "image-x" })), (620.0, 600.0), None),
    ];
    let id = |i: usize| nodes[i].id.clone();
    let edge = |s: usize, t: usize, sh: &str| Edge::new(&format!("e-{s}-{t}"), &id(s), sh, &id(t), "in");
    // In the order they were drawn, not the order of the steps.
    let edges = vec![edge(1, 9, "each"), edge(7, 8, "out"), edge(0, 1, "out"), edge(1, 5, "part:sword"), edge(2, 3, "out"), edge(1, 2, "character"), edge(5, 6, "out"), edge(3, 4, "out"), edge(6, 7, "out")];
    with_requests(&graph(nodes, edges), true)
}

fn step<'a>(d: &'a Data, kind: &str) -> &'a Data {
    d.get("steps").unwrap().entries().iter().map(|(_, s)| s).find(|s| s.get("kind").and_then(Data::as_str) == Some(kind)).unwrap()
}

#[test]
fn round_trips_a_graph_made_by_the_web_editor() {
    let g = editor_graph();
    let (d, warnings) = decompile_pipeline(&g, None, DecompileOptions::default());
    assert!(warnings.is_empty(), "{warnings:?}");
    let back = compiled_with(&d, CompileOptions::default()).0;
    assert_same_graph(&back, &g);
}

#[test]
fn writes_settings_in_friendly_names_only_where_they_differ_from_the_defaults() {
    let (d, _) = decompile_pipeline(&editor_graph(), Some("Knight"), DecompileOptions::default());
    assert_eq!(d.get("title").and_then(Data::as_str), Some("Knight"));
    assert_eq!(step(&d, "seed_picture").to_value(), json!({ "kind": "seed_picture" }));
    let rig = step(&d, "rigging").to_value();
    assert!(matches(&rig, &json!({ "rigType": "quadruped", "rigSpec": "mixamo" })) && rig.get("format").is_none());
    assert!(matches(&step(&d, "generate_smart_3d").to_value(), &json!({ "engine": "np15", "polygonType": "quad" })));
    assert!(matches(&step(&d, "texture").to_value(), &json!({ "tier": "8k", "alignment": "mesh" })));
    let edit = step(&d, "ai_edit").to_value();
    assert_eq!(edit["askAtRun"], true);
    assert_eq!(edit["imageEngine"], "image-x");
    assert!(edit["from"].as_str().unwrap().ends_with(".each"));
    assert_eq!(edit.as_object().unwrap().len(), 4);
    assert!(matches(&step(&d, "generate_3d_multiview").to_value(), &json!({ "label": "Hero", "quality": "ultra", "polygonCount": 500000 })));
    // What friendly names can't say is kept raw.
    assert_eq!(step(&d, "isolate_parts").get("settings").unwrap().to_value(), json!({ "knownParts": [{ "key": "sword", "label": "Sword" }] }));
    assert_eq!(step(&d, "generate_3d_multiview").get("settings").unwrap().to_value(), json!({ "polygonCountTyped": true }));
    assert!(d.get("layout").is_some());
}

#[test]
fn gives_the_same_document_back_for_a_document_written_in_friendly_names() {
    let d = doc("
version: 1
title: Canonical
steps:
  photo: { kind: seed_picture }
  clean: { kind: remove_background, from: photo }
  model: { kind: generate_3d, from: clean, quality: ultra, pbr: false }
  topo: { kind: retopology, from: model, faces: 12000 }
  rig: { kind: rigging, from: topo, format: fbx }
");
    let g = compiled_with(&d, CompileOptions::default()).0;
    assert_eq!(decompile_pipeline(&g, Some("Canonical"), DecompileOptions::default()).0, d);
}

#[test]
fn writes_the_examples_back_concisely_with_nothing_raw_and_nothing_implied() {
    for example in examples() {
        let g = compiled_with(&example, CompileOptions::default()).0;
        let (d, warnings) = decompile_pipeline(&g, None, DecompileOptions::default());
        assert!(warnings.is_empty());
        for (id, s) in d.get("steps").unwrap().entries() {
            assert!(s.get("settings").is_none(), "{id}");
            let original = example.get("steps").unwrap().get(id).unwrap();
            for (field, value) in s.entries() {
                assert!(same(&original.get(field).unwrap().to_value(), &value.to_value()), "{id}.{field}");
            }
        }
    }
    let g = compiled_with(&examples()[1], CompileOptions::default()).0;
    let props = decompile_pipeline(&g, None, DecompileOptions::default()).0.get("steps").unwrap().get("props").unwrap().to_value();
    assert_eq!(props, json!({ "kind": "generate_smart_3d", "from": "split.each", "engine": "np15", "polygonCount": 8000 }));
}

#[test]
fn reads_a_graph_the_in_app_agent_drafted_as_the_editor_opens_it() {
    let drafted = graph(
        vec![
            Node { settings: Some(m(json!({ "source": null }))), request: Some(Map::new()), ..Node::new("seed", "seed_picture") },
            Node { position: (300.0, 0.0), settings: Some(m(json!({ "model": "np15" }))), ..Node::new("s0", "generate_smart_3d") },
            Node { position: (600.0, 0.0), settings: Some(m(json!({ "rigType": "quadruped" }))), ..Node::new("s1", "rigging") },
        ],
        vec![Edge::new("e0", "seed", "out", "s0", "in"), Edge::new("e1", "s0", "out", "s1", "in")],
    );
    let (d, _) = decompile_pipeline(&drafted, None, DecompileOptions::default());
    assert_eq!(d.get("steps").unwrap().get("s0").unwrap().to_value(), json!({ "kind": "generate_smart_3d", "from": "seed", "engine": "np15" }));
    let back = compiled_with(&d, CompileOptions::default()).0;
    assert!(same(&json!(settings(&back, "s0")), &json!(settings_with_defaults("generate_smart_3d", Some(&m(json!({ "model": "np15" })))))));
    // Np1's 20,000 is still inside Np1.5's range, so the editor keeps it.
    assert_eq!(settings(&back, "s0")["polygonCount"], "20000");
    assert_eq!(json!(request(&back, "s1")), json!({ "spec": { "postProcess": ["auto_rigging"] }, "rigType": "quadruped" }));
}

#[test]
fn is_stable_decompiling_what_it_compiled_gives_the_same_document() {
    for example in examples() {
        let first = decompile_pipeline(&compiled_with(&example, CompileOptions::default()).0, None, DecompileOptions::default()).0;
        let second = decompile_pipeline(&compiled_with(&first, CompileOptions::default()).0, None, DecompileOptions::default()).0;
        assert_eq!(second, first);
    }
}

#[test]
fn keeps_a_raw_request_for_a_step_with_no_settings_and_round_trips_it() {
    let g = graph(
        vec![
            rn("seed", "seed_picture", json!({ "uploadKey": "inputImg/7/a.png" })),
            Node { position: (300.0, 0.0), ..rn("gen", "generate_smart_3d", json!({ "model": "np15", "spec": { "generation": { "base": "textured" } } })) },
            Node { position: (600.0, 0.0), ..Node::new("iso", "isolate_parts") },
        ],
        vec![Edge::new("a", "seed", "out", "gen", "in")],
    );
    let (d, warnings) = decompile_pipeline(&g, None, DecompileOptions::default());
    assert_eq!(d.get("steps").unwrap().get("gen").unwrap().to_value(), json!({ "kind": "generate_smart_3d", "from": "seed", "request": { "model": "np15", "spec": { "generation": { "base": "textured" } } } }));
    assert_eq!(warnings.len(), 3);
    let back = loose(&d);
    let expected: Vec<Node> = g.nodes.iter().map(|n| Node { request: Some(n.request.clone().unwrap_or_default()), ..n.clone() }).collect();
    assert_eq!(back.nodes, expected);
}

#[test]
fn replaces_an_unknown_bone_naming_with_standard_and_never_writes_it_out() {
    let g = graph(
        vec![
            Node { settings: Some(Map::new()), ..Node::new("m", "seed_model") },
            Node { position: (300.0, 0.0), settings: Some(m(json!({ "rigType": "biped", "spec": "legacy-x", "outFormat": "fbx" }))), request: Some(m(json!({ "rigSpec": "legacy-x" }))), ..Node::new("rig", "rigging") },
            Node { position: (600.0, 0.0), ..rn("old", "rigging", json!({ "spec": { "postProcess": ["auto_rigging"] }, "rigSpec": "legacy-x" })) },
        ],
        vec![Edge::new("a", "m", "out", "rig", "in"), Edge::new("b", "rig", "out", "old", "in")],
    );
    let (d, warnings) = decompile_pipeline(&g, None, DecompileOptions::default());
    assert!(!d.to_json().contains("legacy-x") && !warnings.join(" ").contains("legacy-x"));
    assert!(warnings.contains(&"Step \"rig\": Unknown bone-naming value replaced with standard.".to_string()));
    assert!(warnings.contains(&"Step \"old\": Unknown bone-naming value replaced with standard.".to_string()));
    assert_eq!(d.get("steps").unwrap().get("rig").unwrap().to_value(), json!({ "kind": "rigging", "from": "m", "format": "fbx" }));
    let back = compiled_with(&d, CompileOptions::default()).0;
    assert_eq!(settings(&back, "rig")["spec"], "standard");
    assert_eq!(json!(request(&back, "old")), json!({ "spec": { "postProcess": ["auto_rigging"] } }));
}

#[test]
fn keeps_a_value_it_does_not_know_raw_warns_and_compiles_it_back_unchanged() {
    let g = with_requests(
        &graph(
            vec![Node { settings: Some(Map::new()), ..Node::new("m", "seed_model") }, Node { position: (300.0, 0.0), settings: Some(m(json!({ "rigType": "centaur", "spec": "standard", "outFormat": "glb" }))), ..Node::new("rig", "rigging") }],
            vec![Edge::new("a", "m", "out", "rig", "in")],
        ),
        true,
    );
    let (d, warnings) = decompile_pipeline(&g, None, DecompileOptions::default());
    assert_eq!(warnings, ["Step \"rig\": rigType holds a value this version does not know; it is kept as it is."]);
    assert_eq!(d.get("steps").unwrap().get("rig").unwrap().to_value(), json!({ "kind": "rigging", "from": "m", "settings": { "rigType": "centaur" } }));
    let (back, _, warnings) = compiled_with(&d, CompileOptions::default());
    assert_same_graph(&back, &g);
    assert_eq!(warnings, ["Step \"rig\": rigType holds a value this version does not know; it is kept as it is."]);
}

#[test]
fn writes_a_textures_legacy_reference_wire_by_input() {
    let (g, _, _) = compiled("steps: { photo: { kind: seed_picture }, gen: { kind: generate_3d, from: photo }, tex: { kind: texture, from: { in: gen, reference: photo } } }");
    let (d, _) = decompile_pipeline(&g, None, DecompileOptions::default());
    assert_eq!(d.get("steps").unwrap().get("tex").unwrap().get("from").unwrap().to_value(), json!({ "in": "gen", "reference": "photo" }));
}

#[test]
fn leaves_out_wires_that_point_nowhere_and_says_so() {
    let g = graph(
        vec![Node { settings: Some(m(json!({ "source": null }))), ..Node::new("photo", "seed_picture") }, Node { position: (300.0, 0.0), settings: Some(Map::new()), ..Node::new("cut", "remove_background") }],
        vec![Edge::new("a", "ghost", "out", "cut", "in"), Edge::new("b", "photo", "out", "cut", "side")],
    );
    let (d, warnings) = decompile_pipeline(&g, None, DecompileOptions::default());
    assert_eq!(d.get("steps").unwrap().get("cut").unwrap().to_value(), json!({ "kind": "remove_background" }));
    assert_eq!(warnings.len(), 2);
    let back = loose(&d);
    assert_eq!(back.nodes.iter().map(|n| n.position).collect::<Vec<_>>(), g.nodes.iter().map(|n| n.position).collect::<Vec<_>>());
}

#[test]
fn can_leave_positions_out() {
    assert!(decompile_pipeline(&editor_graph(), None, DecompileOptions { no_positions: true }).0.get("layout").is_none());
}

/* --------------------------------------------------------------------------- run changes */

fn change(g: &Graph, id: &str, fields: Value) -> Result<(Value, Vec<String>), Vec<Problem>> {
    let list: Vec<(String, Value)> = fields.as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    run_node_change(g, id, &list, true)
}

#[test]
fn gives_a_draft_runs_texture_its_description_with_the_request_rebuilt() {
    let run = compiled_with(&examples()[2], CompileOptions::default()).0;
    let (body, _) = change(&run, "paint", json!({ "prompt": "rusty iron" })).unwrap();
    assert!(matches(&body["settings"], &json!({ "tier": "retexture_hd", "prompt": "rusty iron" })));
    assert!(matches(&body["request"], &json!({ "spec": { "postProcess": ["retexture_hd"] }, "prompt": "rusty iron" })));
    let (body, _) = change(&run, "paint", json!({ "prompt": "rusty iron", "reference": { "gen2dPostId": 12 } })).unwrap();
    assert_eq!(body["request"]["referenceImageId"], 12);
    assert!(body["request"].get("prompt").is_none());
}

#[test]
fn refuses_what_a_step_does_not_take_and_the_seed() {
    let run = compiled_with(&examples()[2], CompileOptions::default()).0;
    let e = change(&run, "paint", json!({ "colour": "red" })).unwrap_err();
    assert_eq!((e[0].code.as_str(), e[0].node_id.as_deref()), ("UNKNOWN_SETTING", Some("paint")));
    assert_eq!(change(&run, "source", json!({ "prompt": "x" })).unwrap_err()[0].code, "STEP_INVALID");
    assert_eq!(change(&run, "ghost", json!({})).unwrap_err()[0].code, "UNKNOWN_STEP");
}

#[test]
fn settles_a_generations_coupled_options_from_its_current_settings() {
    let g = compiled(RIGGED).0;
    let (body, _) = change(&g, "model", json!({ "engine": "n1", "quality": "ultra" })).unwrap();
    assert!(matches(&body["settings"], &json!({ "model": "n1", "quality": "ultra", "polygonCount": "1000000" })));
}

/* -------------------------------------------------------------------- multi-view round trips */

fn multi_view_editor_graph() -> Graph {
    let n = |id: &str, kind: &str, settings: Map, position: (f64, f64)| Node { position, settings: Some(settings), ..Node::new(id, kind) };
    let with = |kind: &str, extra: Value| super::js::spread(&default_settings(kind), &m(extra));
    with_requests(
        &graph(
            vec![
                n("mv-seed", "seed_views", default_settings("seed_views"), (0.0, 0.0)),
                n("smart", "generate_smart_3d_multiview", settings_with_defaults("generate_smart_3d_multiview", Some(&m(json!({ "model": "np15", "polygonType": "quadrilateral" })))), (310.0, 0.0)),
                n("hero", "generate_3d_multiview", settings_with_defaults("generate_3d_multiview", Some(&m(json!({ "quality": "ultra", "output": "geometry" })))), (310.0, 220.0)),
                n("paint", "texture_multiview", with("texture_multiview", json!({ "tier": "retexture_8k", "removeBg": false })), (620.0, 0.0)),
                n(
                    "paint2",
                    "texture_multiview",
                    with("texture_multiview", json!({ "referenceViews": { "front": { "uploadKey": "inputImg/7/f.png", "name": "f.png", "thumbnail": "data:image/png;base64,AAAA" }, "left": { "gen2dPostId": 12, "name": "Chair side", "thumbnail": null } } })),
                    (620.0, 220.0),
                ),
                n("tex", "texture", with("texture", json!({ "prompt": "", "reference": null })), (930.0, 0.0)),
            ],
            vec![
                Edge::new("a", "mv-seed", "out", "smart", "in"),
                Edge::new("b", "mv-seed", "out", "hero", "in"),
                Edge::new("c", "smart", "out", "paint", "in"),
                Edge::new("d", "mv-seed", "out", "paint", "views"),
                Edge::new("e", "hero", "out", "paint2", "in"),
                Edge::new("f", "paint", "out", "tex", "in"),
            ],
        ),
        true,
    )
}

#[test]
fn round_trips_a_multi_view_graph_made_by_the_web_editor() {
    let g = multi_view_editor_graph();
    let (d, warnings) = decompile_pipeline(&g, None, DecompileOptions::default());
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_same_graph(&loose(&d), &g);
    let steps = d.get("steps").unwrap();
    assert_eq!(steps.get("mv-seed").unwrap().to_value(), json!({ "kind": "seed_views" }));
    assert_eq!(steps.get("smart").unwrap().to_value(), json!({ "kind": "generate_smart_3d_multiview", "from": "mv-seed", "engine": "np15", "polygonType": "quad" }));
    assert_eq!(steps.get("paint").unwrap().to_value(), json!({ "kind": "texture_multiview", "from": { "in": "smart", "views": "mv-seed" }, "tier": "8k", "removeReferenceBackground": false }));
    // The editor's previews can't be said in friendly names, so the set is carried raw, and only raw.
    assert_eq!(steps.get("paint2").unwrap().to_value(), json!({ "kind": "texture_multiview", "from": "hero", "settings": { "referenceViews": g.nodes[4].settings.as_ref().unwrap()["referenceViews"] } }));
}

#[test]
fn leaves_out_the_empty_pictures_a_new_runs_copy_gives_ai_texturing() {
    let mut tex = default_settings("texture");
    tex.insert("prompt".into(), json!("oak"));
    tex.insert("referenceViews".into(), json!({}));
    let g = graph(vec![Node { settings: Some(Map::new()), ..Node::new("m", "seed_model") }, Node { position: (300.0, 0.0), settings: Some(tex), ..Node::new("tex", "texture") }], vec![Edge::new("e", "m", "out", "tex", "in")]);
    assert_eq!(decompile_pipeline(&g, None, DecompileOptions::default()).0.get("steps").unwrap().get("tex").unwrap().to_value(), json!({ "kind": "texture", "from": "m", "prompt": "oak" }));
}

#[test]
fn sets_a_draft_runs_pictures_of_each_side_from_friendly_fields() {
    let g = multi_view_editor_graph();
    let (body, _) = change(&g, "paint2", json!({ "views": { "front": { "gen2dPostId": 3 }, "back": { "uploadKey": "inputImg/7/b.png", "name": "b.png" } } })).unwrap();
    assert_eq!(body["settings"]["referenceViews"], json!({ "front": { "gen2dPostId": 3 }, "back": { "uploadKey": "inputImg/7/b.png", "name": "b.png" } }));
    assert_eq!(body["request"]["referenceViews"], json!([{ "viewType": "front", "gen2dPostId": 3 }, { "viewType": "back", "uploadKey": "inputImg/7/b.png", "name": "b.png" }]));
    assert!(change(&g, "paint2", json!({ "views": { "back": { "gen2dPostId": 3 } } })).is_err());
}

/* -------------------------------------------------------------------------------- the schema */

#[test]
fn the_schema_describes_every_kind_and_every_setting_and_is_plain_json() {
    let schema = schema::json_schema();
    for kind in ALL_NODE_KINDS {
        let properties = &schema["$defs"][kind]["properties"];
        for s in &catalogue::spec(kind).unwrap().settings {
            assert!(properties.get(s.name).is_some(), "{kind}.{}", s.name);
        }
    }
    assert_eq!(serde_json::from_str::<Value>(&schema.to_string()).unwrap(), schema);
    assert_eq!(schema["$defs"]["generate_3d"]["properties"]["engine"]["enum"], json!(["n25"]));
}

/* --------------------------------------------------------------- generate-form.test.ts */

fn plain_form(overrides: Value) -> Map {
    let mut f = m(json!({
        "quality": "high-res", "output": "textured", "pbrMaterials": false, "textureQuality": "standard", "exportUv": true, "segmentParts": false,
        "realWorldScale": false, "textureAlignment": "original_image", "delight": false, "availability": null, "autofixImage": false, "compressGeometry": false,
        "polygonCount": "200000", "polygonType": "triangle", "title": "", "imageFromPrompt": false, "removeBackground": true, "controlMode": false,
        "model": "n1", "imageUrl": "https://cdn.example.com/chair.png", "prompt": "",
    }));
    f.extend(m(overrides));
    f
}

fn built(overrides: Value) -> Map {
    build_create_request(&plain_form(overrides), true).unwrap()
}

fn form_problems(overrides: Value) -> Vec<String> {
    build_create_request(&plain_form(overrides), true).err().unwrap_or_default()
}

#[test]
fn derive_spec_bases_and_modifiers() {
    for (quality, output, base) in [("high-res", "textured", "textured"), ("high-res", "geometry", "geometry_only"), ("ultra", "textured", "textured"), ("ultra", "geometry", "geometry_only"), ("low-poly", "textured", "lowpoly"), ("low-poly", "geometry", "lowpoly")] {
        assert_eq!(derive_spec(&plain_form(json!({ "quality": quality, "output": output })), false, true)["generation"]["base"], base);
    }
    let at = |q: &str, n: i64| derive_spec(&plain_form(json!({ "quality": q, "polygonCount": n.to_string() })), false, true);
    assert_eq!(at("ultra", 1_000_000), at("high-res", 200_000));
    assert_eq!(derive_spec(&plain_form(json!({ "pbrMaterials": true, "output": "textured" })), false, true)["generation"]["modifiers"], json!(["pbr"]));
    assert_eq!(derive_spec(&plain_form(json!({ "pbrMaterials": true, "output": "geometry" })), false, true)["generation"]["modifiers"], json!([]));
    assert_eq!(derive_spec(&plain_form(json!({ "polygonCount": "50000" })), false, true)["generation"]["modifiers"], json!(["custom_face_count"]));
    for empty in ["200000", "", "  "] {
        assert_eq!(derive_spec(&plain_form(json!({ "polygonCount": empty })), false, true)["generation"]["modifiers"], json!([]));
    }
}

#[test]
fn build_create_request_documented_shape_and_options() {
    assert_eq!(json!(built(json!({}))), json!({ "spec": { "generation": { "base": "textured", "modifiers": [] } }, "imageUrl": "https://cdn.example.com/chair.png", "faceCount": 200000, "model": "n1", "origin": "studio" }));
    let mut keys: Vec<String> = built(json!({ "pbrMaterials": true, "controlMode": true })).keys().cloned().collect();
    keys.sort();
    assert_eq!(keys, ["advanceControl", "faceCount", "imageUrl", "model", "origin", "spec"]);
    assert!(!json!(built(json!({ "removeBackground": true }))).to_string().to_lowercase().contains("removeb"));
    assert!(built(json!({})).get("availability").is_none());
    assert_eq!(built(json!({ "availability": "private" }))["availability"], "private");
    assert_eq!(built(json!({ "controlMode": true }))["advanceControl"], true);
    assert!(form_problems(json!({ "prompt": "a chair" })).contains(&"Use either a prompt or an image, not both.".to_string()));
    assert!(form_problems(json!({ "imageUrl": "" })).contains(&"Attach an image to generate from.".to_string()));
    assert!(form_problems(json!({ "imageUrl": "cdn.example.com/a.png" })).contains(&"The image address must start with http:// or https://".to_string()));
    assert_eq!(form_problems(json!({ "imageUrl": "", "prompt": "", "polygonCount": "10" })).len(), 2);
}

#[test]
fn the_ultra_rung_texture_band_and_tuning_options() {
    assert!(modifiers(&built(json!({ "model": "n25", "quality": "ultra" }))).contains(&"detailed_geometry".into()));
    assert!(!modifiers(&built(json!({ "model": "n1", "quality": "ultra" }))).contains(&"detailed_geometry".into()));
    for (from, quality, expected) in [("high-res", "low-poly", 20_000), ("low-poly", "high-res", 1_000_000), ("high-res", "ultra", 2_000_000)] {
        let next = apply_form_patch(&apply_form_patch(&plain_form(json!({ "model": "n25" })), &m(json!({ "quality": from }))), &m(json!({ "quality": quality })));
        assert_eq!(next["polygonCount"], expected.to_string());
        assert!(!has_custom_polygon_count(&next, true));
    }
    let quads = apply_form_patch(&apply_form_patch(&plain_form(json!({ "model": "n25" })), &m(json!({ "quality": "low-poly" }))), &m(json!({ "polygonType": "quadrilateral" })));
    assert_eq!((quads["polygonCount"].as_str(), has_custom_polygon_count(&quads, true)), (Some("10000"), false));
    let typed = apply_form_patch(&apply_form_patch(&plain_form(json!({ "model": "n25" })), &m(json!({ "quality": "ultra" }))), &m(json!({ "polygonCount": "500000" })));
    assert_eq!((typed["quality"].as_str(), has_custom_polygon_count(&typed, true)), (Some("ultra"), true));
    assert_eq!(built(json!({ "model": "n25", "quality": "high-res", "polygonType": "quadrilateral", "polygonCount": "150000" }))["polygonType"], "quadrilateral");
    assert!(built(json!({ "model": "n1", "quality": "high-res", "polygonType": "quadrilateral" })).get("polygonType").is_none());
    assert_eq!(built(json!({ "quality": "low-poly", "polygonType": "quadrilateral" }))["polygonType"], "quadrilateral");
    assert!(form_problems(json!({ "model": "n25", "quality": "low-poly", "polygonCount": "200000" })).join(" ").contains("between 1,000 and 20,000"));
    assert_eq!(built(json!({ "model": "n25", "quality": "ultra", "polygonCount": "2000000" }))["faceCount"], 2_000_000);
    assert!(modifiers(&built(json!({ "model": "n25", "textureQuality": "detailed" }))).contains(&"detailed_texture".into()));
    assert!(!modifiers(&built(json!({ "model": "n25", "textureQuality": "detailed", "output": "geometry" }))).contains(&"detailed_texture".into()));
    assert!(!modifiers(&built(json!({ "model": "n1", "textureQuality": "detailed" }))).contains(&"detailed_texture".into()));
    let tuned = built(json!({ "model": "n25", "realWorldScale": true, "autofixImage": true, "compressGeometry": true, "textureAlignment": "geometry" }));
    assert!(matches(&json!(tuned), &json!({ "autoSize": true, "autofixImage": true, "compressGeometry": true, "textureAlignment": "geometry" })));
    let off = built(json!({ "model": "n25" }));
    assert!(["autoSize", "autofixImage", "compressGeometry", "textureAlignment"].iter().all(|k| off.get(*k).is_none()));
    assert!(built(json!({ "model": "n1", "realWorldScale": true })).get("autoSize").is_none());
    assert!(built(json!({ "model": "n25", "exportUv": true })).get("exportUv").is_none());
    assert_eq!(built(json!({ "model": "n25", "exportUv": false }))["exportUv"], false);
    assert!(built(json!({ "model": "n1", "exportUv": false })).get("exportUv").is_none());
}

#[test]
fn the_polygon_count() {
    let input = built(json!({ "quality": "high-res", "polygonCount": "250000" }));
    assert_eq!((input["faceCount"].as_i64(), modifiers(&input)), (Some(250_000), vec!["custom_face_count".to_string()]));
    for (quality, count) in [("low-poly", QUALITY_POLYGONS[0]), ("high-res", QUALITY_POLYGONS[1]), ("ultra", QUALITY_POLYGONS[2])] {
        let input = built(json!({ "quality": quality, "polygonCount": count.to_string() }));
        assert_eq!((input["faceCount"].as_i64(), modifiers(&input).is_empty()), (Some(count), true));
    }
    let empty = built(json!({ "polygonCount": "" }));
    assert!(empty.get("faceCount").is_none() && modifiers(&empty).is_empty());
    for v in [(POLYGON_MIN - 1).to_string(), (POLYGON_MAX + 1).to_string()] {
        assert!(form_problems(json!({ "polygonCount": v })).contains(&"The polygon count must be between 3,100 and 1,480,000.".to_string()));
    }
    for v in ["50000.5", "abc", "12,000"] {
        assert!(form_problems(json!({ "polygonCount": v })).contains(&"The polygon count must be a whole number.".to_string()), "{v}");
    }
    assert_eq!(built(json!({ "polygonCount": "1e5" }))["faceCount"], 100_000);
}

#[test]
fn the_rung_and_the_count_move_together() {
    for (quality, count) in [("low-poly", "9000"), ("high-res", "200000"), ("ultra", "1000000")] {
        let next = apply_form_patch(&plain_form(json!({ "quality": "high-res" })), &m(json!({ "quality": quality })));
        assert_eq!((next["polygonCount"].as_str(), next["quality"].as_str()), (Some(count), Some(quality)));
    }
    for (count, quality) in [("3100", "low-poly"), ("15000", "low-poly"), ("15001", "high-res"), ("999999", "high-res"), ("1000000", "ultra"), ("1480000", "ultra")] {
        assert_eq!(quality_for_polygons(Some(&json!(count))), Some(quality));
        assert_eq!(apply_form_patch(&plain_form(json!({ "quality": "high-res" })), &m(json!({ "polygonCount": count })))["quality"], quality);
    }
    for count in ["", "2", "3099", "1480001", "abc", "9000.5"] {
        let next = apply_form_patch(&plain_form(json!({ "quality": "ultra" })), &m(json!({ "polygonCount": count })));
        assert_eq!((next["quality"].as_str(), next["polygonCount"].as_str()), (Some("ultra"), Some(count)));
    }
    assert!(has_custom_polygon_count(&plain_form(json!({ "quality": "ultra", "polygonCount": "200000" })), true));
}

#[test]
fn n25s_dependent_controls_build_every_one_of_the_96_combinations() {
    let reach = |patches: &[Value]| {
        let mut start = form::default_form();
        start.insert("model".into(), json!("n25"));
        start.insert("imageUrl".into(), json!("https://cdn.example.com/a.png"));
        patches.iter().fold(start, |f, patch| apply_form_patch(&f, &m(patch.clone())))
    };
    let low = build_create_request(&reach(&[json!({ "output": "geometry" }), json!({ "quality": "low-poly" })]), true).unwrap();
    assert_eq!((low["spec"]["generation"]["base"].as_str(), low["generationType"].as_str()), (Some("lowpoly"), Some("Geometry")));
    assert!(!modifiers(&low).contains(&"pbr".into()));
    assert_eq!(reach(&[json!({ "model": "n1" }), json!({ "output": "geometry" }), json!({ "quality": "low-poly" })])["output"], "textured");
    let seg = reach(&[json!({ "polygonType": "quadrilateral" }), json!({ "segmentParts": true })]);
    assert_eq!((seg["output"].as_str(), seg["polygonType"].as_str()), (Some("geometry"), Some("triangle")));
    let mut count = 0;
    for quality in ["low-poly", "high-res", "ultra"] {
        for output in ["geometry", "textured"] {
            for pbr in [false, true] {
                for parts in [false, true] {
                    for texture in ["standard", "detailed"] {
                        for topology in ["triangle", "quadrilateral"] {
                            count += 1;
                            let current = reach(&[json!({ "quality": quality }), json!({ "output": output }), json!({ "pbrMaterials": pbr }), json!({ "textureQuality": texture }), json!({ "polygonType": topology }), json!({ "segmentParts": parts })]);
                            let input = build_create_request(&current, true).unwrap();
                            let base = input["spec"]["generation"]["base"].as_str().unwrap();
                            if modifiers(&input).contains(&"generate_parts".into()) {
                                assert_eq!(base, "geometry_only");
                                assert_ne!(input.get("polygonType"), Some(&json!("quadrilateral")));
                            }
                            let untextured = base == "geometry_only" || (base == "lowpoly" && input.get("generationType") == Some(&json!("Geometry")));
                            assert_eq!(untextured, current["output"] == "geometry");
                        }
                    }
                }
            }
        }
    }
    assert_eq!(count, 96);
}

#[test]
fn a_plan_that_cannot_choose_a_count_and_the_np15_ceilings() {
    let mut custom = form::default_form();
    custom.insert("imageUrl".into(), json!("https://cdn.example/a.png"));
    custom.insert("polygonCount".into(), json!("250000"));
    assert!(has_custom_polygon_count(&custom, true) && !has_custom_polygon_count(&custom, false));
    assert!(!derive_spec(&custom, false, false)["generation"]["modifiers"].as_array().unwrap().contains(&json!("custom_face_count")));
    let mut nan = custom.clone();
    nan.insert("polygonCount".into(), json!("not a number"));
    assert!(parameter_problems(&nan, false).is_empty());
    assert!(build_create_request(&custom, false).unwrap().get("faceCount").is_none());

    let np15 = |topology: &str| {
        let mut f = form::default_form();
        f.insert("model".into(), json!("np15"));
        f.insert("polygonType".into(), json!(topology));
        f
    };
    assert_eq!(polygon_bounds(&np15("triangle")), (48, 50_000));
    assert_eq!(polygon_bounds(&np15("quadrilateral")), (48, 25_000));
    assert_eq!(default_polygon_count(&np15("quadrilateral")), 25_000);
    let on_np15 = apply_form_patch(&form::default_form(), &m(json!({ "model": "np15" })));
    assert_eq!(on_np15["polygonCount"], "50000");
    assert_eq!(apply_form_patch(&on_np15, &m(json!({ "polygonType": "quadrilateral" })))["polygonCount"], "25000");
    let mut np1 = form::default_form();
    np1.insert("model".into(), json!("np1"));
    let typed = apply_form_patch(&apply_form_patch(&np1, &m(json!({ "model": "np15" }))), &m(json!({ "polygonCount": "40000", "polygonCountTyped": true })));
    let quads = apply_form_patch(&typed, &m(json!({ "polygonType": "quadrilateral" })));
    assert_eq!(quads["polygonCount"], "40000");
    assert_eq!(parameter_problems(&quads, true), ["The polygon count must be between 48 and 25,000."]);
    np1.insert("polygonType".into(), json!("quadrilateral"));
    assert_eq!(polygon_bounds(&np1), (48, 20_000));
    let mut unknown = form::default_form();
    unknown.insert("model".into(), json!("z9"));
    unknown.insert("imageUrl".into(), json!("https://cdn.example/a.png"));
    let _ = apply_form_patch(&unknown, &m(json!({ "quality": "ultra" })));
    let _ = build_create_request(&unknown, true);
}

/* --------------------------------------------------------------------- request.test.ts */

fn req(kind: &str, settings: Option<Value>, incoming: Option<&str>) -> Map {
    let s = settings.map(m).unwrap_or_else(|| default_settings(kind));
    request_for(kind, Some(&s), Context { incoming, allows_custom_face_count: true })
}

fn with(kind: &str, extra: Value) -> Value {
    json!(super::js::spread(&default_settings(kind), &m(extra)))
}

#[test]
fn requests_for_generations_and_multi_view_steps() {
    let r = req("generate_smart_3d", Some(with("generate_smart_3d", json!({ "removeBackground": true }))), None);
    assert!(matches(&json!(r), &json!({ "model": "np1", "removeBackground": true })));
    assert!(["imageUrl", "prompt", "origin", "imageFromPrompt"].iter().all(|k| r.get(*k).is_none()));
    assert!(modifiers(&req("generate_3d", None, Some("views"))).contains(&"multi_view".into()));
    assert!(req("seed_views", Some(json!({})), None).is_empty());
    for kind in ["generate_3d_multiview", "generate_smart_3d_multiview"] {
        assert!(modifiers(&req(kind, None, None)).contains(&"multi_view".into()));
    }
    assert_eq!(req("generate_3d_multiview", None, None)["model"], "n25");
    assert_eq!(req("generate_smart_3d_multiview", None, None)["model"], "np1");
    assert_eq!(req("generate_3d_multiview", None, None), req("generate_3d", None, Some("views")));
    assert_eq!(
        json!(req("generate_3d", None, None)),
        json!({ "spec": { "generation": { "base": "textured", "modifiers": ["pbr", "custom_face_count"] } }, "faceCount": 200000, "polygonType": "triangle", "textureAlignment": "geometry", "advanceControl": true, "model": "n25", "removeBackground": true })
    );
    assert_eq!(
        json!(req("generate_smart_3d", None, None)),
        json!({ "spec": { "generation": { "base": "textured", "modifiers": ["pbr"] } }, "faceCount": 20000, "textureAlignment": "geometry", "advanceControl": true, "model": "np1", "removeBackground": true })
    );
    assert_eq!(modifiers(&req("generate_3d", None, Some("views"))), ["multi_view", "pbr", "custom_face_count"]);
    assert_eq!(json!(req("generate_3d", Some(with("generate_3d", json!({ "polygonCount": "12,000" }))), None)), json!({ "model": "n25" }));
    let plain = request_for("generate_3d", Some(&default_settings("generate_3d")), Context { incoming: None, allows_custom_face_count: false });
    assert!(plain.get("faceCount").is_none());
    assert_eq!(modifiers(&plain), ["pbr"]);
    assert_eq!(req("generate_3d", Some(with("generate_3d", json!({ "title": "  Knight " }))), None)["title"], "Knight");
}

#[test]
fn requests_for_the_other_tools() {
    let r = req("texture_multiview", Some(with("texture_multiview", json!({ "prompt": "stale", "referenceViews": { "front": { "uploadKey": "inputImg/7/f.png" }, "right": { "gen2dPostId": 4 } } }))), None);
    assert!(matches(&json!(r), &json!({ "spec": { "postProcess": ["retexture"] }, "referenceViews": [{ "viewType": "front", "uploadKey": "inputImg/7/f.png" }, { "viewType": "right", "gen2dPostId": 4 }], "removeReferenceBackground": true })));
    assert!(r.get("prompt").is_none());
    assert_eq!(req("texture_multiview", None, None)["referenceViews"], json!([]));
    assert_eq!(
        views_request(Some(&json!({ "right": { "uploadKey": "r" }, "front": { "gen2dPostId": 9, "name": "Chair" }, "top": { "uploadKey": "t" }, "back": {} }))),
        json!([{ "viewType": "front", "gen2dPostId": 9, "name": "Chair" }, { "viewType": "right", "uploadKey": "r" }])
    );
    assert_eq!(json!(req("smart_uv", Some(json!({ "bake": true, "orientation": "as-is", "compress": true })), None)), json!({ "spec": { "postProcess": ["smart_uv"] }, "compressGeometry": true }));
    assert_eq!(json!(req("isolate_parts", Some(with("isolate_parts", json!({ "sensitivity": "high", "pose": "a" }))), None)), json!({ "identify": true, "sensitivity": "high", "maxParts": 6, "pose": "a", "extraParts": [] }));
    assert_eq!(json!(req("export", Some(json!({ "format": "stl" })), None)), json!({ "format": "stl" }));
    assert_eq!(json!(req("export", Some(json!({})), None)), json!({ "format": "glb" }));
    let reference = with("texture", json!({ "prompt": "bronze", "reference": { "uploadKey": "inputImg/7/ref.png", "name": "ref.png" } }));
    let r = req("texture", Some(reference.clone()), None);
    assert!(matches(&json!(r), &json!({ "referenceUploadKey": "inputImg/7/ref.png", "removeReferenceBackground": true })) && r.get("prompt").is_none());
    let mut without = reference.clone();
    without["reference"] = Value::Null;
    assert_eq!(req("texture", Some(without), None)["prompt"], "bronze");
    assert!(req("seed_picture", Some(json!({ "source": "upload", "uploadKey": "inputImg/7/a.png" })), None).is_empty());
    assert!(req("remove_background", None, None).is_empty());
    assert_eq!(json!(req("ai_edit", None, None)), json!({ "prompt": "", "for3D": true }));
    assert_eq!(json!(req("ai_edit", Some(json!({ "prompt": "Make it gold", "model": "image-x", "for3D": false })), None)), json!({ "prompt": "Make it gold", "for3D": false, "model": "image-x" }));
    assert_eq!(json!(req("draw_views", None, None)), json!({ "views": ["back", "left", "right"] }));
    assert_eq!(json!(req("isolate_parts", Some(json!({ "identify": false, "extraParts": ["sword"], "model": "image-x" })), None)), json!({ "identify": false, "sensitivity": "low", "maxParts": 6, "pose": "t", "extraParts": ["sword"], "model": "image-x" }));
    assert_eq!(json!(req("retopology", None, None)), json!({ "spec": { "postProcess": ["smart_topology"] }, "model": "r1", "faceCount": 8000, "polygonType": "triangle" }));
    assert_eq!(req("retopology", Some(with("retopology", json!({ "bake": false }))), None)["bake"], false);
    assert_eq!(req("retopology", Some(with("retopology", json!({ "unwrapUvs": true }))), None)["unwrapUvs"], true);
    assert_eq!(json!(req("retopology", Some(with("retopology", json!({ "engine": "n1", "faceLevel": "high" }))), None)), json!({ "spec": { "postProcess": ["smart_topology"] }, "model": "n1", "faceCount": 8000, "polygonType": "triangle" }));
    assert_eq!(json!(req("segmentation", None, None)), json!({ "spec": { "postProcess": ["ai_segmentation"] }, "segmentGranularity": "balanced" }));
    assert_eq!(json!(req("segmentation", Some(with("segmentation", json!({ "splitByConnectivity": false }))), None)), json!({ "spec": { "postProcess": ["ai_segmentation"] }, "segmentGranularity": "balanced", "splitByConnectivity": false }));
    assert_eq!(json!(req("segmentation", Some(with("segmentation", json!({ "mode": "smart", "hint": " a chair ", "splitByConnectivity": false }))), None)), json!({ "spec": { "postProcess": ["smart_segmentation"] }, "prompt": "a chair", "segmentGranularity": "balanced" }));
    assert_eq!(json!(req("smart_segmentation", None, None)), json!({ "spec": { "postProcess": ["smart_segmentation"] }, "segmentGranularity": "balanced" }));
    assert_eq!(json!(req("texture", None, None)), json!({ "spec": { "postProcess": ["retexture"] }, "textureAlignment": "original_image", "enablePBR": true, "delight": true, "removeReferenceBackground": true }));
    assert_eq!(
        json!(req("texture", Some(with("texture", json!({ "fast": true, "bake": false, "removeBg": false, "reference": { "gen2dPostId": 9 } }))), None)),
        json!({ "spec": { "postProcess": ["retexture"] }, "textureAlignment": "original_image", "bake": false, "enablePBR": true, "textureFast": true, "delight": true, "referenceImageId": 9, "removeReferenceBackground": false })
    );
    assert!(req("texture", Some(with("texture", json!({ "tier": "retexture_hd", "fast": true }))), None).get("textureFast").is_none());
    assert_eq!(json!(req("smart_uv", None, None)), json!({ "spec": { "postProcess": ["smart_uv"] } }));
    assert_eq!(json!(req("smart_uv", Some(json!({ "bake": false, "orientation": "+y", "compress": false })), None)), json!({ "spec": { "postProcess": ["smart_uv"] }, "exportOrientation": "+y", "bake": false }));
    assert_eq!(json!(req("rigging", None, None)), json!({ "spec": { "postProcess": ["auto_rigging"] } }));
    assert_eq!(json!(req("rigging", Some(json!({ "rigType": "biped", "spec": "mixamo", "outFormat": "fbx" })), None)), json!({ "spec": { "postProcess": ["auto_rigging"] }, "rigSpec": "mixamo", "rigOutFormat": "fbx" }));
    assert_eq!(json!(req("rigging", Some(json!({ "rigType": "quadruped", "spec": "mixamo", "outFormat": "fbx" })), None)), json!({ "spec": { "postProcess": ["auto_rigging"] }, "rigType": "quadruped", "rigOutFormat": "fbx" }));
    for spec in ["unity", "unreal", "vrm", "actorcore"] {
        assert_eq!(req("rigging", Some(json!({ "rigType": "biped", "spec": spec, "outFormat": "glb" })), None)["rigSpec"], spec);
    }
    assert_eq!(json!(req("rigging", Some(json!({ "rigType": "biped", "spec": "legacy-x", "outFormat": "glb" })), None)), json!({ "spec": { "postProcess": ["auto_rigging"] } }));
    assert_eq!(json!(req("generate_splat", None, None)), json!({ "spec": { "generation": { "base": "gaussian_splat", "modifiers": [] } }, "model": "n25", "removeBackground": true }));
    assert_eq!(req("generate_splat", Some(with("generate_splat", json!({ "subject": "environment" }))), None)["removeBackground"], false);
    assert_eq!(json!(request_for("retopology", Some(&m(json!({ "faces": 5000 }))), Context::default())), json!({ "spec": { "postProcess": ["smart_topology"] }, "model": "r1", "faceCount": 5000, "polygonType": "triangle" }));
    assert_eq!(json!(request_for("rigging", None, Context::default())), json!({ "spec": { "postProcess": ["auto_rigging"] } }));
}

#[test]
fn settings_with_defaults_with_requests_incoming_types_and_node_problems() {
    assert_eq!(settings_with_defaults("generate_smart_3d", Some(&m(json!({ "model": "np15" }))))["polygonCount"], "20000");
    assert_eq!(settings_with_defaults("generate_3d", Some(&m(json!({ "quality": "ultra" }))))["polygonCount"], "2000000");
    let g = graph(
        vec![sn("seed", "seed_picture", Some(json!({ "source": null }))), sn("views", "draw_views", None), sn("gen", "generate_3d", None), rn("raw", "retopology", json!({ "model": "r1", "spec": { "postProcess": ["smart_topology"] } }))],
        vec![e("seed", "views"), e("views", "gen"), e("gen", "raw")],
    );
    assert_eq!((incoming_type(&g, "gen"), incoming_type(&g, "views"), incoming_type(&g, "seed")), (Some("views"), Some("picture"), None));
    let built = with_requests(&g, true);
    assert!(modifiers(built.nodes[2].request.as_ref().unwrap()).contains(&"multi_view".into()));
    assert!(built.nodes[0].request.as_ref().unwrap().is_empty());
    assert_eq!(built.nodes[3].request, Some(m(json!({ "model": "r1", "spec": { "postProcess": ["smart_topology"] } }))));
    let ctx = Context::default();
    assert_eq!(node_problems("retopology", Some(&m(json!({ "faces": 15000, "polygonType": "quadrilateral" }))), ctx), [("faces", "The polygon count must be between 500 and 10,000.".to_string())]);
    assert!(node_problems("retopology", Some(&m(json!({ "engine": "n1", "faces": 999999 }))), ctx).is_empty());
    assert_eq!(node_problems("generate_smart_3d", Some(&m(with("generate_smart_3d", json!({ "polygonCount": "90000" })))), ctx), [("polygonCount", "The polygon count must be between 48 and 20,000.".to_string())]);
    assert!(node_problems("generate_3d", Some(&default_settings("generate_3d")), ctx).is_empty());
}

/* ----------------------------------------------------------------------- rules.test.ts */

fn linear() -> Graph {
    graph(
        vec![
            rn("seed", "seed_picture", json!({ "uploadKey": "inputImg/7/a.png" })),
            rn("gen", "generate_smart_3d", json!({ "model": "np15", "spec": { "generation": { "base": "textured" } } })),
            rn("retopo", "retopology", json!({ "model": "r1", "spec": { "postProcess": ["smart_topology"] } })),
            rn("uv", "smart_uv", json!({ "model": "n25", "spec": { "postProcess": ["smart_uv"] } })),
            rn("fbx", "export", json!({ "format": "fbx" })),
        ],
        vec![e("seed", "gen"), e("gen", "retopo"), e("retopo", "uv"), e("uv", "fbx")],
    )
}

#[test]
fn validate_graph_backend_vectors() {
    let l = linear();
    assert!(validate(&l).is_empty() && with_seed_asset(&l).is_empty());
    let no_seed = Graph { nodes: l.nodes[1..].to_vec(), edges: l.edges[1..].to_vec(), ..l.clone() };
    assert!(validate(&no_seed).contains(&p("NO_SEED", None, None, "Add a seed — the picture or model the pipeline starts from.")));
    let mut two = l.clone();
    two.nodes.push(rn("seed2", "seed_model", json!({ "gen3dPostId": 4 })));
    assert!(validate(&two).contains(&p("EXTRA_SEED", Some("seed2"), None, "A pipeline starts from one seed.")));
    let mut crossed = l.clone();
    crossed.edges[0] = e("seed", "retopo");
    assert!(validate(&crossed).contains(&p("PORT_MISMATCH", Some("retopo"), None, "This input takes a mesh, not a picture.")));
    let mut cut = l.clone();
    cut.edges.retain(|x| x.target != "uv");
    assert!(validate(&cut).contains(&p("INPUT_NOT_CONNECTED", Some("uv"), None, "Connect this step to the one before it.")));
    let mut bare = l.clone();
    for n in &mut bare.nodes {
        if n.id == "gen" || n.id == "seed" {
            n.request = Some(Map::new());
        }
    }
    assert!(messages(&validate(&bare)).contains(&"Choose an engine."));
    assert!(!messages(&validate(&bare)).contains(&"Choose the picture this pipeline starts from."));
    assert!(messages(&with_seed_asset(&bare)).contains(&"Choose the picture this pipeline starts from."));
    let mut looped = l.clone();
    looped.edges.push(e("uv", "retopo"));
    let found = validate(&looped);
    assert!(codes(&found).contains(&"CYCLE") && codes(&found).contains(&"INPUT_TAKEN"));
}

#[test]
fn validate_graph_multi_view_vectors() {
    let make = json!({ "model": "n25", "spec": { "generation": { "base": "textured" } } });
    let g = graph(
        vec![rn("seed", "seed_picture", json!({ "gen2dPostId": 3 })), rn("iso", "isolate_parts", json!({})), rn("views", "draw_views", json!({})), rn("gen", "generate_3d_multiview", make.clone()), rn("sword", "generate_3d", make.clone())],
        vec![e("seed", "iso"), eh("iso", "views", "character", "in"), e("views", "gen"), eh("iso", "sword", "part:sword", "in")],
    );
    assert!(validate(&g).is_empty());
    let mut smart = make.clone();
    smart["model"] = json!("np1");
    let g = graph(
        vec![rn("seed", "seed_views", json!({ "views": [{ "viewType": "front", "uploadKey": "inputImg/7/f.png" }] })), rn("one", "generate_3d", make.clone()), rn("smart", "generate_smart_3d", smart), rn("pic", "seed_picture", json!({})), rn("many", "generate_3d_multiview", make)],
        vec![e("seed", "one"), e("seed", "smart"), e("pic", "many")],
    );
    let found: Vec<Problem> = validate(&g).into_iter().filter(|x| x.code == "PORT_MISMATCH").collect();
    assert_eq!(
        found,
        [
            p("PORT_MISMATCH", Some("one"), None, "Generate 3D takes one picture. For pictures of each side, use Multi-view - Generate 3D."),
            p("PORT_MISMATCH", Some("smart"), None, "Generate Smart 3D takes one picture. For pictures of each side, use Multi-view - Smart 3D."),
            p("PORT_MISMATCH", Some("many"), None, "Multi-view - Generate 3D takes pictures of each side — connect a Multi-view seed or Draw views, or use Generate 3D for one picture."),
        ]
    );
    assert!(!can_connect(&g, "seed", "out", "one", "in"));
    assert!(can_connect(&g, "pic", "out", "one", "in"));
    let seeded = |views: Value| graph(vec![rn("seed", "seed_views", json!({ "views": views }))], vec![]);
    assert_eq!(with_seed_asset(&seeded(json!([{ "viewType": "back", "uploadKey": "inputImg/7/b.png" }]))), [p("SEED_NOT_CHOSEN", Some("seed"), None, "Choose the pictures this run starts from — a front one at least.")]);
    assert!(with_seed_asset(&seeded(json!([{ "viewType": "front", "gen2dPostId": 4 }]))).is_empty());
    assert!(validate(&graph(vec![rn("seed", "seed_views", json!({}))], vec![])).is_empty());
}

#[test]
fn validate_graph_editor_vectors_and_every_rule() {
    assert_eq!(
        validate(&graph(vec![rn("seed", "seed_picture", json!({})), rn("gen", "generate_3d", json!({}))], vec![])),
        [p("INPUT_NOT_CONNECTED", Some("gen"), None, "Connect this step to the one before it."), p("ENGINE_MISSING", Some("gen"), Some("engine"), "Choose an engine.")]
    );
    assert!(validate(&Graph::default())[0].message.starts_with("Add a seed"));
    assert!(validate(&graph(vec![rn("seed", "seed_picture", json!({})), rn("gen", "generate_smart_3d", json!({ "model": "np15" })), rn("uv", "smart_uv", json!({}))], vec![e("seed", "gen"), e("gen", "uv")])).is_empty());
    let seeded = |rest: Vec<Node>, edges: Vec<Edge>| graph([vec![sn("seed", "seed_picture", None)], rest].concat(), edges);
    let many: Vec<Node> = (0..200).map(|i| sn(&format!("n{i}"), "remove_background", None)).collect();
    assert!(codes(&validate(&seeded(many, vec![]))).contains(&"GRAPH_TOO_LARGE"));
    assert!(validate(&seeded(vec![Node::new("odd", "teleport")], vec![])).contains(&p("UNKNOWN_KIND", Some("odd"), None, "This step is not one Zetta runs.")));
    assert!(codes(&validate(&seeded(vec![sn("a", "remove_background", None), sn("a", "remove_background", None)], vec![]))).contains(&"DUPLICATE_ID"));
    assert!(validate(&seeded(vec![], vec![e("seed", "ghost")])).contains(&p("EDGE_DANGLING", None, None, "A connection points at a step that is gone.")));
    assert!(codes(&validate(&seeded(vec![sn("cut", "remove_background", None)], vec![eh("seed", "cut", "each", "in")]))).contains(&"UNKNOWN_HANDLE"));
    assert!(codes(&validate(&seeded(vec![sn("cut", "remove_background", None)], vec![eh("seed", "cut", "out", "side")]))).contains(&"UNKNOWN_HANDLE"));
    assert_eq!(validate(&seeded(vec![sn("edit", "ai_edit", None)], vec![e("seed", "edit")])), [p("PROMPT_MISSING", Some("edit"), Some("prompt"), "Say how to change the picture — or set it on each run.")]);
    assert!(validate(&seeded(vec![sn("edit", "ai_edit", Some(with("ai_edit", json!({ "askAtRun": true }))))], vec![e("seed", "edit")])).is_empty());
    assert_eq!(codes(&validate(&graph(vec![rn("seed", "seed_model", json!({})), rn("fbx", "export", json!({}))], vec![e("seed", "fbx")]))), ["FORMAT_MISSING"]);
    assert_eq!(with_seed_asset(&graph(vec![rn("seed", "seed_model", json!({}))], vec![])), [p("SEED_NOT_CHOSEN", Some("seed"), None, "Choose the model this pipeline starts from.")]);
    assert_eq!(
        validate(&seeded(vec![sn("gen", "generate_smart_3d", Some(with("generate_smart_3d", json!({ "polygonCount": "90000" }))))], vec![e("seed", "gen")])),
        [p("SETTING_INVALID", Some("gen"), Some("polygonCount"), "The polygon count must be between 48 and 20,000.")]
    );
    let mut rebuilt = seeded(vec![sn("gen", "generate_3d", None)], vec![e("seed", "gen")]);
    rebuilt.nodes[1].request = Some(Map::new());
    assert!(validate(&rebuilt).is_empty());
    let legacy = graph(vec![sn("seed", "seed_picture", None), sn("gen", "generate_3d", None), sn("tex", "texture", None)], vec![e("seed", "gen"), e("gen", "tex"), eh("seed", "tex", "out", "reference")]);
    assert!(validate(&legacy).is_empty());
    assert!(codes(&graph_warnings(&legacy)).contains(&"LEGACY_INPUT"));
}

#[test]
fn run_input_problems_what_a_run_needs_before_it_can_start() {
    let with_inputs = |texture: Value, edit: &str| {
        let mut g = linear();
        g.nodes.push(rn("edit", "ai_edit", json!({ "prompt": edit })));
        g.nodes.push(rn("tex", "texture", texture));
        g
    };
    assert_eq!(
        run_input_problems(&with_inputs(json!({}), " ")),
        [p("AI_EDIT_PROMPT_MISSING", Some("edit"), Some("prompt"), "AI edit: say how to change the picture."), p("TEXTURE_INPUT_MISSING", Some("tex"), Some("prompt"), "AI texturing: describe the texture or add a reference picture.")]
    );
    for t in [json!({ "prompt": "rusty iron" }), json!({ "referenceImageId": 4 }), json!({ "referenceUploadKey": "inputImg/7/r.png" })] {
        assert!(run_input_problems(&with_inputs(t, "Make it bronze")).is_empty());
    }
    let mut labelled = with_inputs(json!({}), "");
    labelled.nodes.iter_mut().find(|n| n.id == "edit").unwrap().label = Some("Gild it".into());
    assert_eq!(run_input_problems(&labelled)[0].message, "Gild it: say how to change the picture.");
    assert!(!messages(&validate(&with_inputs(json!({}), ""))).join(" ").contains("describe the texture"));
    assert!(run_input_problems(&graph(vec![sn("tex", "texture", Some(with("texture", json!({ "prompt": "oak" }))))], vec![])).is_empty());
    let mv = |views: Value, wired: bool| graph(vec![sn("mv", "seed_views", None), sn("tex", "texture_multiview", Some(with("texture_multiview", json!({ "referenceViews": views }))))], if wired { vec![eh("mv", "tex", "out", "views")] } else { vec![] });
    assert_eq!(run_input_problems(&mv(json!({ "back": { "uploadKey": "inputImg/7/b.png" } }), false)), [p("VIEWS_INPUT_MISSING", Some("tex"), Some("views"), "Multi-view - AI texturing: add the pictures of each side — a front one at least.")]);
    assert!(run_input_problems(&mv(json!({ "front": { "uploadKey": "inputImg/7/f.png" } }), false)).is_empty());
    assert!(run_input_problems(&mv(json!({}), true)).is_empty());
    let wired = mv(json!({}), true);
    assert!(!per_run_in(&wired, &wired.nodes[1]));
    let unwired = mv(json!({}), false);
    assert!(per_run_in(&unwired, &unwired.nodes[1]));
}

#[test]
fn graph_helpers() {
    let l = linear();
    assert_eq!(step_positions(&l), [("gen".to_string(), 1), ("retopo".into(), 2), ("uv".into(), 3), ("fbx".into(), 4)]);
    assert_eq!(topological_order(&l).unwrap(), ["seed", "gen", "retopo", "uv", "fbx"]);
    let mut looped = l.clone();
    looped.edges.push(e("fbx", "gen"));
    assert!(topological_order(&looped).is_none());
    assert_eq!((output_type("isolate_parts", "part:shield"), output_type("isolate_parts", "each"), output_type("retopology", "part:shield")), (Some("picture"), Some("picture"), None));
    assert!(can_connect(&l, "seed", "out", "gen", "in") && !can_connect(&l, "seed", "out", "uv", "in") && !can_connect(&l, "uv", "out", "retopo", "in"));
    let g = graph(
        vec![rn("seed", "seed_picture", json!({})), rn("iso", "isolate_parts", json!({})), rn("views", "draw_views", json!({})), rn("body", "generate_smart_3d", json!({})), rn("each", "generate_3d", json!({})), rn("uv", "smart_uv", json!({}))],
        vec![e("seed", "iso"), eh("iso", "views", "character", "in"), e("views", "body"), eh("iso", "each", "each", "in"), e("each", "uv")],
    );
    let mut fanned: Vec<String> = fan_out_nodes(&g).into_iter().collect();
    fanned.sort();
    assert_eq!(fanned, ["each", "uv"]);
    assert_eq!((incoming_type(&g, "body"), incoming_type(&g, "each")), (Some("views"), Some("picture")));
}

#[test]
fn graph_warnings_vectors() {
    assert_eq!(graph_warnings(&linear()), [p("LEGACY_KIND", Some("fbx"), None, "Export is no longer offered by the editor; the step still runs.")]);
    let rig = graph(vec![sn("rig", "rigging", Some(json!({ "rigType": "biped", "spec": "legacy-x", "outFormat": "glb" })))], vec![]);
    assert_eq!(graph_warnings(&rig), [p("RIG_SPEC_REPLACED", Some("rig"), Some("rigSpec"), "Unknown bone-naming value replaced with standard.")]);
    assert_eq!(codes(&graph_warnings(&graph(vec![rn("rig", "rigging", json!({ "rigSpec": "legacy-x" }))], vec![]))), ["RIG_SPEC_REPLACED"]);
    let odd = graph(vec![sn("seed", "seed_picture", None), sn("gen", "generate_3d", None), sn("rig", "rigging", Some(json!({ "rigType": "centaur", "spec": "standard", "outFormat": "usdz" })))], vec![e("seed", "gen"), e("gen", "rig")]);
    let w = graph_warnings(&odd);
    assert_eq!(w.iter().map(|x| (x.code.as_str(), x.field.as_deref())).collect::<Vec<_>>(), [("UNKNOWN_VALUE", Some("rigType")), ("UNKNOWN_VALUE", Some("format"))]);
    assert!(!format!("{w:?}").contains("centaur") && validate(&odd).is_empty());
    let uv = graph(
        vec![sn("seed", "seed_picture", None), sn("views", "draw_views", Some(json!({ "views": [] }))), sn("gen", "generate_3d_multiview", Some(with("generate_3d_multiview", json!({ "polygonCount": "100000" })))), sn("uv", "smart_uv", None)],
        vec![e("seed", "views"), e("views", "gen"), e("gen", "uv")],
    );
    let (problems, warnings) = check_graph(&uv, ValidateOptions::default());
    assert!(problems.is_empty());
    assert_eq!(codes(&warnings), ["NO_VIEWS", "SMART_UV_TRIANGLES"]);
    assert_eq!(warnings[1].message, "Generate 3d multiview can make about 100,000 triangles — over Smart UV’s 80,000. Add Retopology before it, or lower the polygon count.");
    let retired = graph(vec![sn("seed", "seed_picture", None), sn("gen", "generate_3d", Some(with("generate_3d", json!({ "model": "n1" })))), sn("topo", "retopology", Some(with("retopology", json!({ "engine": "n1" }))))], vec![e("seed", "gen"), e("gen", "topo")]);
    let (problems, warnings) = check_graph(&retired, ValidateOptions::default());
    assert!(problems.is_empty());
    assert_eq!(warnings.iter().map(|x| (x.code.as_str(), x.node_id.as_deref())).collect::<Vec<_>>(), [("ENGINE_RETIRED", Some("gen")), ("ENGINE_RETIRED", Some("topo"))]);
    assert!(warnings[0].message.contains("fails when it runs") && warnings[1].message.contains("runs on Zetta R1"));
}

#[test]
fn seeds() {
    let picture = graph(vec![sn("seed", "seed_picture", None)], vec![]);
    let model = graph(vec![sn("seed", "seed_model", None)], vec![]);
    let views = graph(vec![sn("seed", "seed_views", None)], vec![]);
    assert_eq!((seed_type(&picture), seed_type(&model), seed_type(&views), seed_type(&Graph::default())), (Some("picture"), Some("model"), Some("views"), None));
    assert!(validate_seeds(&picture, &[json!({ "uploadKey": "inputImg/7/a.png", "name": "a.png" }), json!({ "gen2dPostId": 4 })]).is_empty());
    assert!(validate_seeds(&model, &[json!({ "gen3dPostId": 9 })]).is_empty());
    assert_eq!(validate_seeds(&picture, &[json!({ "gen3dPostId": 9 })]), [p("SEED_INVALID", None, Some("seeds[0]"), "Seed 1: a picture pipeline takes { uploadKey, name? } or { gen2dPostId }.")]);
    assert_eq!(validate_seeds(&model, &[])[0].code, "SEEDS_COUNT");
    assert_eq!(validate_seeds(&model, &vec![json!({ "gen3dPostId": 1 }); 21])[0].code, "SEEDS_COUNT");
    let front = json!({ "viewType": "front", "uploadKey": "inputImg/7/f.png", "name": "f.png" });
    assert!(validate_seeds(&views, &[json!({ "views": [front, { "viewType": "back", "gen2dPostId": 4 }], "name": "chair" }), json!({ "views": [front] })]).is_empty());
    let says = |seeds: Value| messages(&validate_seeds(&views, seeds.as_array().unwrap())).into_iter().map(str::to_string).collect::<Vec<_>>();
    assert_eq!(says(json!([{ "views": [{ "viewType": "back", "uploadKey": "inputImg/7/b.png" }] }])), ["Seed 1: a front picture is required."]);
    assert_eq!(says(json!([{ "views": [front, { "viewType": "top", "uploadKey": "x" }] }])), ["Seed 1: each view is one of front, back, left, right."]);
    assert_eq!(says(json!([{ "views": [front, front] }])), ["Seed 1: the front picture is given twice."]);
    assert_eq!(says(json!([{ "views": [{ "viewType": "front" }] }])), ["Seed 1: the front picture needs an uploadKey or a gen2dPostId."]);
    assert!(says(json!([{ "uploadKey": "inputImg/7/a.png" }]))[0].starts_with("Seed 1: a multi-view pipeline takes { views"));
    assert_eq!(validate_seeds(&picture, &[json!({ "views": [front] })])[0].code, "SEED_INVALID");
}

#[test]
fn problem_from_server_reads_every_message() {
    for (message, code) in [
        ("Add a seed — the picture or model the pipeline starts from.", "NO_SEED"),
        ("This input takes a mesh, not a picture.", "PORT_MISMATCH"),
        ("The pipeline loops back on itself.", "CYCLE"),
        ("Choose the picture this pipeline starts from.", "SEED_NOT_CHOSEN"),
        ("Gild it: say how to change the picture.", "AI_EDIT_PROMPT_MISSING"),
        ("AI texturing: describe the texture or add a reference picture.", "TEXTURE_INPUT_MISSING"),
        ("Multi-view - AI texturing: add the pictures of each side — a front one at least.", "VIEWS_INPUT_MISSING"),
        ("Choose the pictures this run starts from — a front one at least.", "SEED_NOT_CHOSEN"),
        ("Generate 3D takes one picture. For pictures of each side, use Multi-view - Generate 3D.", "PORT_MISMATCH"),
        ("Multi-view - Smart 3D takes pictures of each side — connect a Multi-view seed or Draw views, or use Generate Smart 3D for one picture.", "PORT_MISMATCH"),
        ("Something new.", "SERVER_PROBLEM"),
    ] {
        assert_eq!(problem_from_server(Some("x"), message), p(code, Some("x"), None, message));
    }
    let g = graph(vec![rn("a", "retopology", json!({})), rn("a", "export", json!({})), Node::new("z", "nope")], vec![e("a", "a"), e("a", "ghost"), eh("a", "a", "odd", "in")]);
    for found in with_seed_asset(&g) {
        assert_eq!(problem_from_server(found.node_id.as_deref(), &found.message).code, found.code, "{}", found.message);
    }
}

#[test]
fn parse_graph_as_the_server_reads_untrusted_json() {
    let parsed = parse_graph(&json!({ "nodes": [{ "id": "a", "kind": "export", "position": { "x": "3", "y": null }, "request": { "format": "glb" }, "extra": 1 }, null], "edges": [{ "source": "a", "target": "b" }, "nonsense"] }));
    assert_eq!(parsed.nodes, vec![Node { position: (3.0, 0.0), request: Some(m(json!({ "format": "glb" }))), ..Node::new("a", "export") }]);
    assert_eq!(parsed.edges, vec![Edge::new("e0", "a", "out", "b", "in")]);
    let parsed = parse_graph(&json!({
        "nodes": [{ "id": "seed", "kind": "seed_views" }, { "id": "one", "kind": "generate_3d", "settings": { "model": "n25" } }, { "id": "smart", "kind": "generate_smart_3d" }, { "id": "pic", "kind": "seed_picture" }, { "id": "stays", "kind": "generate_3d" }, { "id": "tex", "kind": "texture", "settings": { "referenceMode": "multi-view" } }],
        "edges": [{ "source": "seed", "target": "one" }, { "source": "seed", "target": "smart" }, { "source": "pic", "target": "stays" }],
    }));
    let kinds: Vec<(&str, &str)> = parsed.nodes.iter().map(|n| (n.id.as_str(), n.kind.as_str())).collect();
    assert_eq!(kinds, [("seed", "seed_views"), ("one", "generate_3d_multiview"), ("smart", "generate_smart_3d_multiview"), ("pic", "seed_picture"), ("stays", "generate_3d"), ("tex", "texture_multiview")]);
    assert_eq!(parsed.nodes[1].settings, Some(m(json!({ "model": "n25" }))));
    let parsed = parse_graph(&json!({ "nodes": [{ "id": "x".repeat(100), "kind": "seed_picture", "label": "y".repeat(100) }] }));
    assert_eq!((parsed.nodes[0].id.len(), parsed.nodes[0].label.as_ref().unwrap().len()), (64, 80));
    assert_eq!(parse_graph(&Value::Null), Graph::default());
}

/* -------------------------------------------------------------- catalogue-runs.test.ts */

#[test]
fn the_catalogue_offers_the_palette_and_mirrors_the_servers_ports() {
    assert_eq!(
        catalogue::offered_kinds(),
        [
            "seed_picture", "seed_model", "seed_views", "remove_background", "ai_edit", "draw_views", "isolate_parts", "generate_3d", "generate_smart_3d", "generate_3d_multiview", "generate_smart_3d_multiview", "retopology", "segmentation", "texture",
            "texture_multiview", "smart_uv", "rigging"
        ]
    );
    assert_eq!(catalogue::legacy_kinds(), ["generate_splat", "smart_segmentation", "export"]);
    let ports: Vec<(String, String)> = ALL_NODE_KINDS
        .iter()
        .map(|k| {
            let s = catalogue::spec(k).unwrap();
            (
                s.inputs.iter().map(|i| format!("{}:{}{}", i.handle, i.accepts.join("|"), if i.required { "" } else { "?" })).collect::<Vec<_>>().join(","),
                s.outputs.iter().map(|o| format!("{}:{}", o.handle, o.kind)).collect::<Vec<_>>().join(","),
            )
        })
        .collect();
    let expected = [
        ("", "out:picture"),
        ("", "out:mesh"),
        ("", "out:views"),
        ("in:picture", "out:picture"),
        ("in:picture", "out:picture"),
        ("in:picture", "out:views"),
        ("in:picture", "character:picture,each:picture"),
        ("in:picture", "out:mesh"),
        ("in:picture", "out:mesh"),
        ("in:views", "out:mesh"),
        ("in:views", "out:mesh"),
        ("in:picture", "out:splat"),
        ("in:mesh", "out:mesh"),
        ("in:mesh", "out:mesh"),
        ("in:mesh", "out:mesh"),
        ("in:mesh,reference:picture?", "out:mesh"),
        ("in:mesh,views:views?", "out:mesh"),
        ("in:mesh", "out:mesh"),
        ("in:mesh", "out:mesh"),
        ("in:mesh", "out:file"),
    ];
    assert_eq!(ports, expected.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>());
    assert!(input_port("texture", "reference").unwrap().legacy);
    assert_eq!(ALL_NODE_KINDS.iter().filter(|k| catalogue::spec(k).unwrap().engine_choice).copied().collect::<Vec<_>>(), ["generate_3d", "generate_smart_3d", "generate_3d_multiview", "generate_smart_3d_multiview", "generate_splat", "retopology"]);
    assert_eq!(catalogue::spec("texture_multiview").unwrap().label, "Multi-view - AI texturing");
    assert_eq!(catalogue::spec("ai_edit").unwrap().run_input.0, "when-asked");
}

#[test]
fn stores_every_settings_default_as_the_editors_defaults_do_and_maps_friendly_values() {
    for kind in ALL_NODE_KINDS {
        let defaults = default_settings(kind);
        for s in &catalogue::spec(kind).unwrap().settings {
            let Some(d) = s.default.as_ref().filter(|_| !s.derived) else { continue };
            let raw = to_raw_value(s, d).unwrap_or_else(|e| panic!("{kind}.{}: {e}", s.name));
            if let Some(stored) = defaults.get(s.key) {
                assert!(same(stored, &raw), "{kind}.{}", s.name);
            }
        }
    }
    let engine = catalogue::setting("generate_3d", "engine").unwrap();
    assert_eq!(to_raw_value(engine, &json!("n1")).unwrap(), json!("n1"));
    let quality = catalogue::setting("generate_3d", "quality").unwrap();
    assert_eq!(to_raw_value(quality, &json!("high")).unwrap(), json!("high-res"));
    assert_eq!(to_raw_value(quality, &json!("LOW-POLY")).unwrap(), json!("low-poly"));
    assert_eq!(to_friendly_value(quality, &json!("ultra")), Some(json!("ultra")));
    assert_eq!(to_friendly_value(quality, &json!("medium")), None);
    let count = catalogue::setting("generate_3d", "polygonCount").unwrap();
    assert_eq!(to_raw_value(count, &json!(9000)).unwrap(), json!("9000"));
    assert_eq!(to_friendly_value(count, &json!("9000")), Some(json!(9000)));
    assert_eq!(to_friendly_value(count, &json!("1e5")), None);
}

#[test]
fn a_new_runs_copy_starts_ai_texturing_empty() {
    let tex = |s: Value| graph(vec![Node { settings: Some(settings_with_defaults("texture", Some(&m(s)))), ..Node::new("tex", "texture") }], vec![]);
    let copy = for_new_run(&tex(json!({ "askAtRun": false, "reference": { "uploadKey": "inputImg/7/01.png", "name": "01.png" } })));
    assert!(matches(&json!(copy.nodes[0].settings), &json!({ "reference": null, "prompt": "" })));
    let copy = for_new_run(&tex(json!({ "prompt": "rusty iron" })));
    assert_eq!(copy.nodes[0].settings.as_ref().unwrap()["prompt"], "");
    assert!(set_on_each_run(&copy.nodes[0].kind, copy.nodes[0].settings.as_ref()));
    let mv = graph(vec![Node { settings: Some(settings_with_defaults("texture_multiview", Some(&m(json!({ "referenceViews": { "front": { "uploadKey": "inputImg/7/f.png" } } }))))), ..Node::new("tex", "texture_multiview") }], vec![]);
    let copy = new_run_graph(&mv, true);
    assert_eq!((copy.nodes[0].settings.as_ref().unwrap()["referenceViews"].clone(), copy.nodes[0].request.as_ref().unwrap()["referenceViews"].clone()), (json!({}), json!([])));
    let edits = graph(vec![Node { settings: Some(m(json!({ "prompt": "gold", "askAtRun": true }))), ..Node::new("a", "ai_edit") }, Node { settings: Some(m(json!({ "prompt": "gold" }))), ..Node::new("b", "ai_edit") }], vec![]);
    let copy = new_run_graph(&edits, true);
    assert_eq!(copy.nodes.iter().map(|n| n.request.as_ref().unwrap()["prompt"].clone()).collect::<Vec<_>>(), [json!(""), json!("gold")]);
}

#[test]
fn normalize_graph_opens_a_saved_graph_as_the_editor_does() {
    let saved = graph(
        vec![
            Node { settings: Some(m(json!({ "source": "upload", "uploadKey": "inputImg/7/a.png" }))), request: Some(m(json!({ "uploadKey": "inputImg/7/a.png" }))), ..Node::new("seed", "seed_picture") },
            Node { settings: Some(m(json!({ "model": "n1" }))), ..Node::new("gen", "generate_3d") },
            Node { settings: Some(m(json!({ "prompt": "oak" }))), ..Node::new("tex", "texture") },
            Node { settings: Some(m(json!({ "spec": "legacy-x" }))), ..Node::new("rig", "rigging") },
        ],
        vec![Edge::new("a", "seed", "out", "gen", "in"), Edge::new("b", "gen", "out", "tex", "in"), Edge::new("c", "seed", "out", "tex", "reference"), Edge::new("d", "tex", "out", "rig", "in")],
    );
    let (g, warnings) = normalize_graph(&saved, true);
    assert_eq!(g.nodes[0].settings, Some(m(json!({ "source": null }))));
    assert!(g.nodes[0].request.as_ref().unwrap().is_empty());
    assert!(same(&json!(g.nodes[1].settings), &json!(settings_with_defaults("generate_3d", Some(&m(json!({ "model": "n1" })))))));
    assert!(matches(&json!(g.nodes[2].settings), &json!({ "prompt": "", "reference": null })));
    assert_eq!(g.nodes[3].settings.as_ref().unwrap()["spec"], "standard");
    assert_eq!(g.edges.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["a", "b", "d"]);
    assert_eq!(warnings.len(), 2);
    assert!(!warnings.join(" ").contains("legacy-x"));
}

#[test]
fn starting_runs_sends_a_graph_only_when_it_changes_something() {
    let saved = |paint: Value, edit: Value| {
        with_requests(
            &graph(
                vec![
                    sn("seed", "seed_picture", None),
                    sn("edit", "ai_edit", Some(with("ai_edit", edit))),
                    sn("gen", "generate_3d", None),
                    Node { settings: Some(settings_with_defaults("texture", Some(&m(paint)))), ..Node::new("paint", "texture") },
                ],
                vec![Edge::new("a", "seed", "out", "edit", "in"), Edge::new("b", "edit", "out", "gen", "in"), Edge::new("c", "gen", "out", "paint", "in")],
            ),
            true,
        )
    };
    let stored = saved(json!({ "prompt": "rusty iron" }), json!({ "prompt": "gold" }));
    for draft in [false, true] {
        assert!(run_graph_changes(&stored, &run_graph_for(&stored, draft, true), draft).is_empty(), "draft {draft}");
    }
    assert_eq!(run_graph_for(&stored, false, true).nodes[3].request.as_ref().unwrap()["prompt"], "rusty iron");
    assert!(run_graph_for(&stored, true, true).nodes[3].request.as_ref().unwrap().get("prompt").is_none());
    assert!(server_run_copy(&stored, true).nodes[3].request.as_ref().unwrap().get("prompt").is_none());
    let mut stale = saved(json!({}), json!({ "prompt": "gold" }));
    stale.nodes[2].request = Some(m(json!({ "model": "n25" })));
    assert_eq!(run_graph_changes(&stale, &run_graph_for(&stale, false, true), false), ["gen"]);
    let asked = saved(json!({ "prompt": "oak" }), json!({ "prompt": "gold", "askAtRun": true }));
    assert_eq!(run_graph_changes(&asked, &run_graph_for(&asked, true, true), true), ["edit"]);
    assert!(run_graph_changes(&asked, &run_graph_for(&asked, false, true), false).is_empty());
    let mv = with_requests(&graph(vec![sn("mv", "seed_views", Some(json!({}))), sn("gen", "generate_smart_3d_multiview", None), sn("paint", "texture_multiview", None)], vec![Edge::new("a", "mv", "out", "gen", "in"), Edge::new("b", "gen", "out", "paint", "in")]), true);
    assert!(run_graph_changes(&mv, &run_graph_for(&mv, true, true), true).is_empty());
    assert!(run_graph_changes(&mv, &run_graph_for(&mv, false, true), false).is_empty());
    let mut kept = saved(json!({ "prompt": "oak" }), json!({ "prompt": "gold" }));
    kept.nodes[0].request = Some(m(json!({ "uploadKey": "inputImg/7/kept.png" })));
    assert!(run_graph_changes(&kept, &run_graph_for(&kept, false, true), false).is_empty());
}

#[test]
fn a_loaded_graph_with_values_of_the_wrong_type_never_fails() {
    let odd = graph(
        vec![
            sn("seed", "seed_picture", Some(json!({ "source": 3 }))),
            sn("gen", "generate_3d", Some(json!({ "model": "z9", "quality": 7, "polygonCount": 5000, "polygonType": null }))),
            sn("gen1", "generate_3d", Some(json!({ "model": "n1", "polygonCount": 5000 }))),
            sn("views", "draw_views", Some(json!({ "views": "back" }))),
            sn("iso", "isolate_parts", Some(json!({ "maxParts": "many", "extraParts": 4, "pose": "x" }))),
            sn("topo", "retopology", Some(json!({ "engine": "r1", "faces": "lots" }))),
            sn("seg", "segmentation", Some(json!({ "mode": "other", "hint": 9 }))),
            sn("tex", "texture", Some(json!({ "tier": null, "reference": "x", "prompt": 4 }))),
            sn("rig", "rigging", Some(json!({ "rigType": 1, "spec": 2, "outFormat": [] }))),
        ],
        vec![],
    );
    let _ = normalize_graph(&odd, true);
    let _ = validate(&odd);
    let _ = run_input_problems(&odd);
    assert!(graph_warnings(&odd).iter().filter(|w| w.code == "UNKNOWN_VALUE").count() > 8);
    let (d, _) = decompile_pipeline(&odd, None, DecompileOptions::default());
    let back = loose(&d);
    assert_eq!(settings(&back, "rig")["spec"], "standard");
}

#[test]
fn build_step_settings_says_what_a_change_moved() {
    let fields = vec![("quality".to_string(), json!("low"))];
    let built = build_step_settings("generate_smart_3d", &fields, None, None);
    assert_eq!(built.settings["quality"], "high-res");
    assert_eq!(built.notes, ["quality is high, not low: Zetta Np1's rules changed it, as the Studio does."]);
    let _ = rules::with_multi_view_steps(&Graph::default());
}

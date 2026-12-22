use aesthetic_plusplus_ir::{NodeId, Scene, canonical_json, ir_hash, seed};
use serde_json::{Value, json};

mod common;
use common::{node, scene};

fn parse(v: Value) -> Scene {
    Scene::from_value(v).expect("valid IR")
}

fn codes(r: Result<Scene, Vec<aesthetic_plusplus_ir::Diagnostic>>) -> Vec<String> {
    r.err().unwrap_or_default().into_iter().map(|d| d.code).collect()
}

#[test]
fn hashes_ignore_the_sign_of_zero() {
    let mut neg = scene(vec![node("hero", None)]);
    neg["camera"]["azimuth"] = json!(-0.0);
    let neg = parse(neg);
    let mut v = scene(vec![node("hero", None)]);
    v["camera"]["azimuth"] = json!(0.0);
    assert!(canonical_json(&neg).contains(r#""azimuth":0.0"#));
    assert_eq!(ir_hash(&neg), ir_hash(&parse(v)));
}

#[test]
fn seeds_depend_only_on_id_and_param() {
    let id = |s: &str| NodeId(s.into());
    assert_eq!(seed(&id("hero"), "jitter"), 1_749_999_174_205_804_342);
    assert_ne!(seed(&id("hero"), "jitter"), seed(&id("hero"), "grain"));
    assert_ne!(seed(&id("hero_a"), "b"), seed(&id("hero"), "a_b"));
}

#[test]
fn reading_reports_version_before_shape() {
    let mut old = scene(vec![]);
    old["ir"] = json!(0);
    old["lights"] = json!([]);
    assert_eq!(codes(Scene::from_value(old)), ["IR005"]);
    let mut bad = scene(vec![]);
    bad["lights"] = json!([]);
    assert_eq!(codes(Scene::from_value(bad)), ["IR006"]);
    assert_eq!(codes(Scene::from_value(json!(null))), ["IR006"]);
}

#[test]
fn holders_follow_supports_and_validation_reports_broken_ones() {
    let ok = parse(scene(vec![node("hero", Some("pedestal")), node("pedestal", Some("stage")), node("stage", None)]));
    assert!(ok.validate().is_empty());
    assert_eq!(ok.holders().unwrap()[&NodeId("hero".into())], [&NodeId("pedestal".into())]);

    let codes = |nodes| parse(scene(nodes)).validate().into_iter().map(|d| d.code).collect::<Vec<_>>();
    assert_eq!(codes(vec![node("a", Some("b")), node("b", Some("a"))]), ["IR004", "IR004"]);
    assert_eq!(codes(vec![node("hero", Some("ghost"))]), ["IR003"]);
    assert_eq!(codes(vec![node("hero", None), node("hero", None)]), ["IR002"]);
    let twice = parse(scene(vec![node("stage", None), node("hero", Some("stage")), node("hero", None)]));
    assert_eq!(twice.holders().unwrap_err()[0].code, "IR002");
    assert_eq!(codes(vec![node("Hero", None)]), ["IR001"]);

    let mut carved = node("niche", None);
    carved["placement"] = json!({"kind": "carve", "face": "front", "offset": [0.0, 0.0]});
    let mut uncarved = node("wall", None);
    uncarved["voids"] = json!([node("hole", None)]);
    assert_eq!(codes(vec![carved, uncarved]), ["IR008", "IR007"]);
}

#[test]
fn diff_names_exactly_what_changed() {
    let with_niche = |radius: f64, face: &str| {
        let mut wall = node("wall", Some("stage"));
        let mut niche = node("niche", None);
        niche["kind"]["radius"] = json!(radius);
        niche["placement"] = json!({"kind": "carve", "face": face, "offset": [0.0, 0.0]});
        wall["voids"] = json!([niche]);
        parse(scene(vec![node("stage", None), wall, node("hero", Some("niche"))]))
    };
    let before = with_niche(0.1, "front");
    assert!(before.diff(&before).unwrap().is_empty());
    // A cutter's shape and where it cuts are its own, not its host's.
    assert_eq!(Vec::from_iter(before.diff(&with_niche(0.2, "front")).unwrap()), ["niche"]);
    assert_eq!(Vec::from_iter(before.diff(&with_niche(0.1, "top")).unwrap()), ["niche"]);

    // Re-placing hero changes hero, not what used to hold it.
    let start =
        parse(scene(vec![node("stage", None), node("pedestal", Some("stage")), node("hero", Some("pedestal"))]));
    let moved = parse(scene(vec![node("stage", None), node("pedestal", Some("stage")), node("hero", Some("stage"))]));
    assert_eq!(Vec::from_iter(start.diff(&moved).unwrap()), ["hero"]);

    // Every other field is a section, the scene's own id included.
    let mut v = scene(vec![node("hero", None)]);
    v["id"] = json!("take_two");
    v["look"]["lens"] = json!(0.05);
    v["overlays"] = json!([{"id": "title", "text": "Hi", "font": "Pretendard", "weight": 600, "size": 0.05,
        "tracking": 0.0, "line_height": 1.3, "color": [1.0, 1.0, 1.0], "slot": "center", "max_width": 0.6, "align": "start"}]);
    let base = parse(scene(vec![node("hero", None)]));
    assert_eq!(Vec::from_iter(base.diff(&parse(v)).unwrap()), ["#id", "#look", "#overlays/title"]);

    // Order is part of the scene too: diff is empty exactly when the canonical JSON is equal.
    let swapped = parse(scene(vec![node("stage", None), node("hero", None)]));
    let ordered = parse(scene(vec![node("hero", None), node("stage", None)]));
    assert_eq!(Vec::from_iter(ordered.diff(&swapped).unwrap()), ["#nodes"]);

    // Each container's order is its own key.
    let group = |a: &str, b: &str| {
        let mut kit = node("kit", None);
        kit["kind"] = json!({"kind": "group", "children": [node(a, None), node(b, None)]});
        parse(scene(vec![kit]))
    };
    assert_eq!(Vec::from_iter(group("pen", "cap").diff(&group("cap", "pen")).unwrap()), ["kit"]);

    // A list without ids is one section, empty or not.
    let mut near = scene(vec![node("hero", None)]);
    near["constraints"] = json!([{"kind": "near", "a": "hero", "b": "hero", "distance": 0.1, "priority": 1.0}]);
    assert_eq!(Vec::from_iter(base.diff(&parse(near)).unwrap()), ["#constraints"]);

    // Two things with one id cannot be told apart, so there is no diff.
    let twice = parse(scene(vec![node("hero", None), node("hero", None)]));
    assert_eq!(base.diff(&twice).unwrap_err()[0].code, "IR002");
}

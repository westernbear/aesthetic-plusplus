use aes_ir::Scene;
use aesthetic_plusplus_agent::{Edit, apply, guard};
use serde_json::{Value, json};

#[path = "../../aes-ir/tests/common/mod.rs"]
mod common;
use common::{node, scene};

fn edit(search: &str, replace: &str) -> Edit {
    Edit { search: search.into(), replace: replace.into() }
}

fn codes(r: Result<(), Vec<aes_ir::Diagnostic>>) -> Vec<String> {
    r.err().unwrap_or_default().into_iter().map(|d| d.code).collect()
}

#[test]
fn search_blocks_must_match_exactly_once_in_order() {
    assert_eq!(apply("a = 1\nb = 2\n", &[edit("a = 1", "a = 3"), edit("a = 3\nb", "c")]).unwrap(), "c = 2\n");
    assert_eq!(apply("x", &[edit("y", "z")]).unwrap_err()[0].code, "EDT003");
    // Overlapping occurrences count too.
    assert_eq!(apply("aaa", &[edit("aa", "b")]).unwrap_err()[0].code, "EDT004");
    // An empty search matches at every position.
    assert_eq!(apply("x", &[edit("", "y")]).unwrap_err()[0].code, "EDT004");
}

/// stage <- table, stage <- pedestal <- hero <- cap, and group `kit` holding `pen` on the table.
fn shot() -> Value {
    let mut kit = node("kit", None);
    kit["kind"] = json!({"kind": "group", "children": [node("pen", Some("table"))]});
    scene(vec![
        node("stage", None),
        node("table", Some("stage")),
        node("pedestal", Some("stage")),
        node("hero", Some("pedestal")),
        node("cap", Some("hero")),
        kit,
    ])
}

fn with(v: &Value, id: &str, change: impl Fn(&mut Value)) -> Value {
    fn find<'a>(n: &'a mut Value, id: &str) -> Option<&'a mut Value> {
        if n["id"] == id {
            return Some(n);
        }
        n.get_mut("kind")?.get_mut("children")?.as_array_mut()?.iter_mut().find_map(|c| find(c, id))
    }
    let mut v = v.clone();
    change(v["nodes"].as_array_mut().unwrap().iter_mut().find_map(|n| find(n, id)).unwrap());
    v
}

fn guarded(before: &Value, after: &Value, scope: &str) -> Vec<String> {
    let parse = |v: &Value| Scene::from_value(v.clone()).unwrap();
    codes(guard(&parse(before), &parse(after), &[scope.to_string()]))
}

#[test]
fn guard_allows_the_scoped_subtree_and_rejects_the_rest() {
    let none = Vec::<String>::new();
    let base = shot();
    let grown =
        with(&with(&base, "hero", |n| n["kind"]["radius"] = json!(0.2)), "cap", |n| n["kind"]["radius"] = json!(0.03));
    assert_eq!(guarded(&base, &grown, "hero"), none);
    let mut aimed = base.clone();
    aimed["camera"]["azimuth"] = json!(0.5);
    assert_eq!(guarded(&base, &aimed, "hero"), ["EDT001"]);
    assert_eq!(guarded(&base, &aimed, "#camera"), none);
    // `ca` is no key of the scene, and does not cover `cap`.
    assert_eq!(guarded(&base, &with(&base, "cap", |n| n["kind"]["radius"] = json!(0.03)), "ca"), ["EDT005", "EDT001"]);
    // Moving a node under the scoped one does not bring it into scope.
    let pulled = with(&base, "table", |n| {
        n["placement"]["on"]["node"] = json!("pedestal");
        n["kind"]["radius"] = json!(0.5);
    });
    assert_eq!(guarded(&base, &pulled, "pedestal"), ["EDT001"]);
}

#[test]
fn a_lock_freezes_the_node_and_what_rests_on_it_but_not_its_support() {
    let base = with(&shot(), "hero", |n| n["locked"] = json!(true));
    assert_eq!(guarded(&base, &with(&base, "cap", |n| n["kind"]["radius"] = json!(0.03)), "cap"), ["EDT002"]);
    // Unlocking is itself a change to a locked node.
    assert_eq!(guarded(&base, &with(&base, "hero", |n| n["locked"] = json!(false)), "hero"), ["EDT002"]);
    // Moving the pedestal carries the locked hero along without changing it.
    let moved = with(&base, "pedestal", |n| n["placement"]["on"]["node"] = json!("table"));
    assert_eq!(guarded(&base, &moved, "pedestal"), Vec::<String>::new());

    // A locked cutter cannot be moved under its host's scope.
    let carved = |face: &str| {
        with(&shot(), "pedestal", |n| {
            let mut niche = node("niche", None);
            niche["placement"] = json!({"kind": "carve", "face": face, "offset": [0.0, 0.0]});
            niche["locked"] = json!(true);
            n["voids"] = json!([niche]);
        })
    };
    assert_eq!(guarded(&carved("front"), &carved("top"), "pedestal"), ["EDT002"]);

    // A locked group covers a member that rests on something outside the group.
    let kit = with(&shot(), "kit", |n| n["locked"] = json!(true));
    assert_eq!(guarded(&kit, &with(&kit, "pen", |n| n["kind"]["radius"] = json!(0.2)), "pen"), ["EDT002"]);
}

#[test]
fn adding_or_removing_a_member_changes_only_the_member() {
    let none = Vec::<String>::new();
    let base = shot();
    let emptied = with(&base, "kit", |n| n["kind"]["children"] = json!([]));
    assert_eq!(guarded(&base, &emptied, "pen"), none);
    let mut grown = base.clone();
    grown["nodes"].as_array_mut().unwrap().push(node("prop", Some("table")));
    assert_eq!(guarded(&base, &grown, "prop"), none);
    assert_eq!(guarded(&base, &grown, "#nodes"), none);
    let mut constrained = base.clone();
    constrained["constraints"] = json!([{"kind": "near", "a": "hero", "b": "cap", "distance": 0.1, "priority": 1.0}]);
    assert_eq!(guarded(&base, &constrained, "#constraints"), none);
}

#[test]
fn an_edit_that_duplicates_an_id_is_refused() {
    let base = shot();
    let twice = with(&base, "pen", |n| n["id"] = json!("cap"));
    assert_eq!(guarded(&base, &twice, "kit"), ["IR002"]);
}

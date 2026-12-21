//! Fixtures shared by the IR tests and `aes-agent`'s edit tests.

use serde_json::{Value, json};

/// A sphere resting on `on`'s top, or unplaced.
pub fn node(id: &str, on: Option<&str>) -> Value {
    let placement =
        on.map(|s| json!({"kind": "place_on", "on": {"node": s, "face": "top"}, "offset": null, "yaw": null}));
    json!({"id": id, "kind": {"kind": "sphere", "radius": 0.1}, "material": null, "placement": placement,
           "bevel": null, "voids": [], "locked": false})
}

/// The scene fixture, with these top-level nodes.
pub fn scene(nodes: Vec<Value>) -> Value {
    let mut v: Value = serde_json::from_str(include_str!("../scene.json")).unwrap();
    v["nodes"] = json!(nodes);
    v
}

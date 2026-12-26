use aesthetic_plusplus_dsl::native::{Kind, MODULE, constants, native, natives};
use std::collections::BTreeSet;

fn kind(name: &str) -> &'static Kind {
    &native(name).unwrap_or_else(|| panic!("no native `{name}`")).kind
}

#[test]
fn names_are_unique_and_shapes_map_as_documented() {
    let all = natives();
    let names: BTreeSet<_> = all.iter().map(|n| n.name).collect();
    assert_eq!(names.len(), all.len());
    assert!(matches!(kind("Length"), Kind::Unit));
    assert!(matches!(kind("NodeId"), Kind::Alias));
    assert!(matches!(kind("Rgb"), Kind::Wrapper(_)));
    assert!(matches!(kind("Node"), Kind::Class { tag: None, .. }));
    match kind("Slot") {
        Kind::Literal(tags) => assert!(tags.contains(&"center")),
        _ => panic!("Slot is a Choice"),
    }
    match kind("Driver") {
        Kind::Union(members) => assert!(members.contains(&"Ease")),
        _ => panic!("Driver is a Union"),
    }
    assert!(matches!(kind("Ease"), Kind::Class { tag: Some(_), .. }));
    let constants: Vec<_> = constants().into_iter().map(|(n, _, _)| n).collect();
    assert_eq!(constants, ["IR_VERSION", "COMP_SCHEMA", "NEUTRAL_KELVIN", "DEFAULT_MATERIAL"]);
}

/// Everything the prelude takes from `aesthetic._ir` must exist there.
#[test]
fn the_prelude_names_only_what_is_native() {
    let known: BTreeSet<String> =
        natives().iter().map(|n| n.name.to_string()).chain(constants().iter().map(|(n, _, _)| n.to_string())).collect();
    let mut wanted = BTreeSet::new();
    for (_, source) in aesthetic_plusplus_dsl::prelude::MODULES {
        for (i, _) in source.match_indices("_ir.") {
            if !source[..i].ends_with(|c: char| c.is_alphanumeric()) {
                wanted.extend(
                    source[i + 4..].split(|c: char| !(c.is_alphanumeric() || c == '_')).next().map(String::from),
                );
            }
        }
        if let Some((_, rest)) = source.split_once(&format!("from {MODULE} import")) {
            let list = match rest.trim_start().strip_prefix('(') {
                Some(r) => r.split(')').next().unwrap(),
                None => rest.lines().next().unwrap(),
            };
            wanted.extend(list.split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty()));
        }
    }
    let unknown: Vec<_> = wanted.difference(&known).collect();
    assert!(unknown.is_empty(), "not in aesthetic._ir: {unknown:?}");
    assert!(wanted.len() > 40, "the scan found only {wanted:?}");
}

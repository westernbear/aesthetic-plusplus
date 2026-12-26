//! Tests for `ae.comp(...)` compilation, multi-file local modules and source scalability.

use aesthetic_plusplus_dsl::{Compiled, compile_comp, compile_file, compile_with_modules};
use std::collections::BTreeMap;

#[test]
fn reference_bridges_are_typed_and_do_not_triple_overlap() {
    let comp = compile_comp(
        r#"
import aesthetic as ae
mark = ae.layer.shape("lead", 50, 24)
a = ae.shot("a", 24, [mark])
b = ae.shot("b", 12, [mark], transition_in=ae.transition("match_move", 8, match_id="lead"))
c = ae.shot("c", 12, transition_in=ae.transition("iris", 10, reverse=True))
scene = ae.comp("check", shots=[a,b,c])
"#,
    )
    .unwrap();
    assert_eq!(comp.frames, 36);
    assert_eq!(comp.shots[1].transition_in.as_ref().unwrap().match_id.as_deref(), Some("lead"));
    assert_eq!(comp.shots[2].transition_in.as_ref().unwrap().reverse, Some(true));
}

#[test]
fn comp_program_compiles_to_keepframe_scene_3() {
    let src = r##"
import aesthetic as ae
import aesthetic.comp as c

box = ae.layer.shape(
    "card", 320, 180, fill="#1a1f2e", corner_radius=20,
    tracks=c.tracks(x=c.track([(0, 400), (30, 960)]), y=c.track([(0, 540)])),
)
scene = ae.comp(
    "demo",
    size=(1920, 1080),
    fps=60,
    frames=60,
    background=c.bg_color("#0b0d14"),
    elements=[box],
)
"##;
    let comp = compile_comp(src).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(comp.schema, "keepframe.scene/3");
    assert_eq!(comp.size, [1920, 1080]);
    assert_eq!(comp.fps, 60.0);
    assert_eq!(comp.frames, 60);
    assert_eq!(comp.elements.len(), 1);
    assert_eq!(comp.elements[0].id, "card");
}

#[test]
fn multi_file_local_modules_compile_and_forbid_stdlib() {
    let mut modules = BTreeMap::new();
    modules.insert(
        "shots_intro".to_string(),
        r##"
import aesthetic as ae
import aesthetic.comp as c

def build_intro():
    title = ae.layer.text("t1", "Hello", 400, 80, tracks=c.tracks(x=c.track([(0, 640)]), y=c.track([(0, 360)])))
    return ae.shot("intro", 30, elements=[title], background=c.bg_color("#101218"))
"##
        .to_string(),
    );
    let main = r##"
import aesthetic as ae
from shots_intro import build_intro

s1 = build_intro()
s2 = ae.shot("outro", 30, transition_in=ae.transition("crossfade", duration=10))
scene = ae.comp("multi", size=(1280, 720), fps=30, shots=[s1, s2])
"##;
    let Compiled::Comp(comp) = compile_with_modules(main, &modules, &BTreeMap::new()).unwrap() else {
        panic!("expected Comp");
    };
    assert_eq!(comp.shots.len(), 2);
    assert_eq!(comp.frames, 50);

    // Forbidden stdlib imports remain DSL002 even with user modules enabled.
    let bad = "import os\nscene = 1\n";
    let errs = compile_with_modules(bad, &modules, &BTreeMap::new()).unwrap_err();
    assert_eq!(errs[0].code, "DSL002");

    // Circular user imports are reported cleanly as DSL001.
    let mut cyc = BTreeMap::new();
    cyc.insert("mod_a".into(), "import mod_b\nx = 1\n".into());
    cyc.insert("mod_b".into(), "import mod_a\ny = 2\n".into());
    let cyc_errs = compile_with_modules("import mod_a\n", &cyc, &BTreeMap::new()).unwrap_err();
    assert!(cyc_errs.iter().any(|d| d.code == "DSL001" && d.message.contains("circular")), "{cyc_errs:?}");
}

#[test]
fn compile_file_loads_sibling_modules_and_exceeds_32k_budget() {
    let dir = std::env::temp_dir().join(format!("aes-dsl-multi-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("parts")).unwrap();
    std::fs::write(
        dir.join("parts/card.py"),
        "import aesthetic as ae\ndef make_card(id: str):\n    return ae.layer.shape(id, 100, 60, fill=\"#5b6cff\")\n",
    )
    .unwrap();
    // Program over 40 KiB of comments + valid code to verify MAX_COMP_SOURCE > 32 KiB.
    let padding = format!("#{}\n", "a".repeat(40_000));
    let main_path = dir.join("main.py");
    std::fs::write(
        &main_path,
        format!(
            "{padding}import aesthetic as ae\nfrom parts.card import make_card\nscene = ae.comp(\"big\", elements=[make_card(\"c1\")])\n"
        ),
    )
    .unwrap();
    let Compiled::Comp(comp) = compile_file(&main_path, &BTreeMap::new()).unwrap() else {
        panic!("expected Comp");
    };
    assert_eq!(comp.elements[0].id, "c1");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn c3_compile_file_ignores_unrelated_py_and_enforces_module_and_3d_contracts() {
    let dir = std::env::temp_dir().join(format!("aes-dsl-c3-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Unrelated sibling file with a syntax error must NOT break compile_file!
    std::fs::write(dir.join("broken_scratch.py"), "def ??? broken syntax ::::\n").unwrap();
    std::fs::write(
        dir.join("helper.py"),
        "import aesthetic as ae\ndef make_box():\n    return ae.layer.shape(\"b\", 50, 50, fill=\"#ffffff\")\n",
    )
    .unwrap();
    let main_path = dir.join("main.py");
    std::fs::write(
        &main_path,
        "import aesthetic as ae\nfrom helper import make_box\nscene = ae.comp(\"ok\", elements=[make_box()])\n",
    )
    .unwrap();
    let Compiled::Comp(comp) = compile_file(&main_path, &BTreeMap::new()).unwrap() else {
        panic!("expected Comp");
    };
    assert_eq!(comp.elements[0].id, "b");

    // Reserved module keys in compile_with_modules must be rejected with DSL002.
    for bad_key in ["typing", "math", "aesthetic", "sub.math", "123bad", ""] {
        let mut mods = BTreeMap::new();
        mods.insert(bad_key.to_string(), "x = 1\n".to_string());
        let errs = compile_with_modules("import aesthetic as ae\nscene = ae.comp(\"x\")\n", &mods, &BTreeMap::new())
            .unwrap_err();
        assert_eq!(errs[0].code, "DSL002", "expected DSL002 for module key {bad_key:?}: {errs:?}");
    }

    // 3D ae.scene must stay single-file and <= 32 KiB.
    let big_3d = format!(
        "#{}\nimport aesthetic as ae\nfrom aesthetic.units import cm, m, deg\nb = ae.geo.round_box(\"b\", (cm(10), cm(10), cm(10)))\nscene = ae.scene(\"s\", nodes=[b], camera=ae.cam.shot(\"c\", target=b, distance=m(1)), look=ae.presets.clean())\n",
        "x".repeat(33_000)
    );
    let errs = aesthetic_plusplus_dsl::compile_program(&big_3d, &BTreeMap::new()).unwrap_err();
    assert_eq!(errs[0].code, "DSL004", "3D scene over 32 KiB must fail with DSL004: {errs:?}");

    let mut mods = BTreeMap::new();
    mods.insert("helper3d".to_string(), "SIZE = 10\n".to_string());
    let mod_3d = "import aesthetic as ae\nimport helper3d\nfrom aesthetic.units import cm, m\nb = ae.geo.round_box(\"b\", (cm(helper3d.SIZE), cm(10), cm(10)))\nscene = ae.scene(\"s\", nodes=[b], camera=ae.cam.shot(\"c\", target=b, distance=m(1)), look=ae.presets.clean())\n";
    let errs = compile_with_modules(mod_3d, &mods, &BTreeMap::new()).unwrap_err();
    assert_eq!(errs[0].code, "DSL002", "3D scene with user module must fail with DSL002: {errs:?}");

    // Type and runtime errors inside an imported user module report module name and line.
    let mut bad_type_mods = BTreeMap::new();
    bad_type_mods.insert("bad_mod".to_string(), "x: int = 1\ny: int = \"oops\"\n".to_string());
    let errs = compile_with_modules("import bad_mod\n", &bad_type_mods, &BTreeMap::new()).unwrap_err();
    assert!(
        errs.iter().any(|d| d.message.starts_with("bad_mod:") && d.line == Some(2)),
        "expected bad_mod: at line 2, got {errs:?}"
    );

    let mut bad_rt_mods = BTreeMap::new();
    bad_rt_mods.insert("rt_mod".to_string(), "a = 1\nb = 1 / 0\n".to_string());
    let errs = compile_with_modules("import rt_mod\n", &bad_rt_mods, &BTreeMap::new()).unwrap_err();
    assert!(
        errs.iter().any(|d| d.message.starts_with("rt_mod:") && d.line == Some(2)),
        "expected rt_mod: at line 2, got {errs:?}"
    );

    // Multi-shot overlap in comp.py clamps to min(tr.duration, sh.frames, acc).
    let clamped = compile_comp(
        r##"
import aesthetic as ae
s1 = ae.shot("a", 5)
s2 = ae.shot("b", 4, transition_in=ae.transition("crossfade", duration=20))
scene = ae.comp("clamped", shots=[s1, s2])
"##,
    )
    .unwrap();
    assert_eq!(clamped.frames, 5, "overlap=min(20, 4, 5)=4 -> total=5+4-4=5");

    let _ = std::fs::remove_dir_all(&dir);
}

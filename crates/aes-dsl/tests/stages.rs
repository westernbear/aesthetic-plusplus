//! One row per rule the goldens in `front_end.rs` do not reach, stage by stage.
use aesthetic_plusplus_dsl::native::{Kind, native};
use aesthetic_plusplus_dsl::prelude::{MODULES, Prelude};
use aesthetic_plusplus_dsl::{check::check, compile, lex::lex, parse::parse};
use std::path::Path;

/// Line and message of every finding of lexing and parsing `source`; all are `DSL007`.
fn syntax(source: &str) -> Vec<(u32, String)> {
    let found = match lex(source) {
        Ok(tokens) => parse(&tokens, source).err().unwrap_or_default(),
        Err(found) => found,
    };
    assert!(found.iter().all(|d| d.code == "DSL007"), "{found:?}");
    found.into_iter().map(|d| (d.line.unwrap(), d.message)).collect()
}

#[test]
fn syntax_errors_name_the_construct_and_its_line() {
    let deep = format!("x = {}\n", vec!["1"; 101].join(" + "));
    let blocks =
        (0..101).map(|i| format!("{}if True:\n", " ".repeat(i))).collect::<String>() + &" ".repeat(101) + "x = 1\n";
    let rows: &[(&str, &[(u32, &str)])] = &[
        (&deep, &[(1, "nests more than 100 deep")]),
        (&blocks, &[(102, "blocks nest more than 100 deep")]),
        ("while True:\n    x = 1\n", &[(1, "`while`")]),
        ("x = lambda: 1\n", &[(1, "`lambda`")]),
        ("x += 1\n", &[(1, "augmented assignment")]),
        ("a.b = 1\n", &[(1, "attribute or an item")]),
        ("a[0] = 1\n", &[(1, "attribute or an item")]),
        ("a, *b = c\n", &[(1, "starred target")]),
        ("from . import x\n", &[(1, "relative imports")]),
        ("from math import *\n", &[(1, "`import *`")]),
        ("x = {1, 2}\n", &[(1, "sets")]),
        ("x = a[1:2:3]\n", &[(1, "slice step")]),
        ("x = 1; y = 2\n", &[(1, "`;`")]),
        ("def f(**k):\n    return 1\n", &[(1, "`**` parameters")]),
        ("def f(a, /):\n    return 1\n", &[(1, "positional-only")]),
        ("f(**k)\n", &[(1, "`**` arguments")]),
        ("@d\ndef f():\n    return 1\n", &[(1, "decorators")]),
        ("async def f():\n    return 1\n", &[(1, "`async`")]),
        ("x = (y := 1)\n", &[(1, "`:=`")]),
        ("x = yield 1\n", &[(1, "`yield`")]),
        ("x = a // b\n", &[(1, "`//`")]),
        ("x = a % b\n", &[(1, "`%`")]),
        ("x = a ^ b\n", &[(1, "`^`")]),
        ("x = 'a' 'b'\n", &[(1, "adjacent string literals")]),
        ("try:\n    x = 1\nexcept E:\n    x = 2\n", &[(1, "`try`")]),
        ("match x:\n    case 1:\n        y = 2\n", &[(1, "`match`")]),
        ("for x in y:\n    z = x\nelse:\n    z = 0\n", &[(1, "`for ... else`")]),
        ("def f():\n    def g():\n        return 1\n    return g\n", &[(2, "module level")]),
        ("class C:\n    x = 1\n", &[(1, "only a docstring")]),
        ("x = f'a{b}'\n", &[(1, "f-strings")]),
        ("x = 0x10\n", &[(1, "hex")]),
        ("x = 1j\n", &[(1, "complex")]),
        ("x = 99999999999999999999\n", &[(1, "64-bit")]),
        ("x = r'a'\n", &[(1, "prefixes")]),
        ("x = b'a'\n", &[(1, "bytes")]),
        ("x = '\\q'\n", &[(1, "`\\q`")]),
        ("x = 'abc\n", &[(1, "never closed")]),
        ("if x:\n\ty = 1\n", &[(2, "tab")]),
        ("if x:\n    y = 1\n  z = 2\n", &[(3, "matches no enclosing block")]),
        ("x = 1 + \\\n 2\n", &[(1, "backslash")]),
        ("x = (\n1,\n", &[(1, "`(` is never closed")]),
        ("x = )\ny = 1\nz = (]\n", &[(1, "unexpected `)`"), (3, "unexpected `]`")]),
        ("match = 1\nmatch(x)\ny = [\n  1,\n\n  # note\n  2]\n", &[]),
        ("x = 'a\\x41\\u00e9\\\nb'\n", &[]),
    ];
    for (source, want) in rows {
        let found = syntax(source);
        let lines: Vec<u32> = found.iter().map(|f| f.0).collect();
        assert_eq!(lines, want.iter().map(|w| w.0).collect::<Vec<_>>(), "{source:?}: {found:?}");
        for ((_, message), (_, fragment)) in found.iter().zip(*want) {
            assert!(message.contains(fragment), "{source:?}: {message:?} lacks {fragment:?}");
        }
    }
}

#[test]
fn the_prelude_and_every_program_parse() {
    Prelude::load().unwrap_or_else(|e| panic!("{e:#?}"));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for dir in ["examples", "examples/invalid", "crates/aes-dsl/tests"] {
        for entry in std::fs::read_dir(root.join(dir)).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|x| x == "py") {
                assert_eq!(syntax(&std::fs::read_to_string(&path).unwrap()), vec![], "{}", path.display());
            }
        }
    }
}

/// Code, line and message of every finding of the type checker on `source`.
fn checked(source: &str) -> Vec<(String, u32, String)> {
    let prelude = Prelude::load().unwrap();
    let main = parse(&lex(source).unwrap(), source).unwrap();
    let found = check(&main, &prelude, source).err().unwrap_or_default();
    found.into_iter().map(|d| (d.code, d.line.unwrap(), d.message)).collect()
}

/// Code, line and message of every finding of compiling `source`.
fn compiled(source: &str) -> Vec<(String, Option<u32>, String)> {
    compile(source).err().unwrap_or_default().into_iter().map(|d| (d.code, d.line, d.message)).collect()
}

/// A program and the code, line and message fragment of each finding it must get.
type Rows<'a> = &'a [(&'a str, &'a [(&'a str, u32, &'a str)])];

#[test]
fn the_checker_applies_each_rule_at_its_line() {
    let deep = "x = ()\n".to_string() + &"x = (x,)\n".repeat(100);
    let doubling = "x = (1,)\n".to_string() + &"x = (x, x)\n".repeat(9);
    let generic =
        format!("def f[T](x: T) -> tuple[T, T]:\n    return (x, x)\ny = {}1{}\n", "f(".repeat(9), ")".repeat(9));
    let chain = (1..70).map(|i| format!("def f{i}():\n    return f{}()\n", i - 1)).collect::<String>();
    let chain = format!("def f0() -> int:\n    return 1\n{chain}x: int = f69()\n");
    let rows: Rows = &[
        // Types kept in names, returns and call results are bounded.
        (&deep, &[("DSL004", 101, "nested 101 deep")]),
        (&doubling, &[("DSL004", 10, "1535 parts")]),
        (&generic, &[("DSL004", 3, "1023 parts")]),
        // A call past the nesting of inferred bodies is `Any`, which the annotation accepts.
        (&chain, &[]),
        // §5.2 assignability
        ("x: float = 1\n", &[]),
        ("x: int = 1.5\n", &[("DSL001", 1, "expected `int`, found `float`")]),
        ("from aesthetic.units import cm\nx: float = cm(1)\n", &[("DSL001", 2, "expected `float`, found `Length`")]),
        (
            "from aesthetic.units import deg\nfrom aesthetic._ir import Length\nx: Length = deg(1)\n",
            &[("DSL001", 3, "found `Angle`")],
        ),
        ("from aesthetic._ir import Slot\nx: Slot = \"center\"\n", &[]),
        ("from aesthetic._ir import Slot\nx: Slot = \"middle\"\n", &[("DSL001", 2, "found `Literal[\"middle\"]`")]),
        ("from aesthetic._ir import Slot\ns: str = \"center\"\nx: Slot = s\n", &[("DSL001", 3, "found `str`")]),
        ("a: dict[str, int] = {\"k\": 1}\nb: dict[str, float] = a\n", &[("DSL001", 2, "expected `dict[str, float]`")]),
        ("t: tuple[float, ...] = (1, 2.0)\n", &[]),
        ("import aesthetic as ae\np = {\"cap\": ae.mat.DEFAULT}\nb = ae.geo.asset(\"b\", \"k\", parts=p)\n", &[]),
        (
            "import aesthetic as ae\nx: ae.geo.Solid = ae.geo.asset(\"a\", \"k\")\n",
            &[("DSL001", 2, "found `Imported`")],
        ),
        // §5.3 displays
        ("x = []\n", &[("DSL001", 1, "empty `[]`")]),
        ("x = {}\n", &[("DSL001", 1, "empty `{}`")]),
        ("x = 1 | 2\n", &[("DSL007", 1, "`|`")]),
        // §5.4 calls
        ("import math\nx = math.radians(1, 2)\n", &[("DSL001", 2, "takes 1 positional argument")]),
        ("from aesthetic.units import cm\nx = cm(1, v=2)\n", &[("DSL001", 2, "got `v` twice")]),
        (
            "from aesthetic._ir import Anchor\na = Anchor(\"n\", face=\"top\")\n",
            &[("DSL001", 2, "takes 0 positional arguments"), ("DSL001", 2, "missing `node`")],
        ),
        ("def f():\n    return 1\nx: str = f()\n", &[("DSL001", 3, "expected `str`, found `int`")]),
        ("def f() -> int:\n    x = 1\n", &[("DSL001", 1, "can reach its end")]),
        ("x = 1\ny = x()\n", &[("DSL001", 2, "cannot be called")]),
        // §9.2 builtins keep their arguments' types
        ("x: int = max(1, 2)\n", &[]),
        ("x: int = max(1, 2.5)\n", &[("DSL001", 1, "found `float`")]),
        ("x: int = min(3.5)\n", &[("DSL001", 1, "cannot be iterated")]),
        ("x: int = abs(-1)\ny: int = round(2.5)\nz: float = round(2.55, 1)\n", &[]),
        ("x: int = round(2.55, 1)\n", &[("DSL001", 1, "found `float`")]),
        ("for i in range(1.5):\n    x = i\n", &[("DSL001", 1, "found `float`")]),
        // §5.6 flow
        ("x: float | None = None\ny: float = x\n", &[("DSL001", 2, "found `float | None`")]),
        ("x: float | None = None\nif x is not None:\n    y: float = x\n", &[]),
        ("x: float | None = None\ny: float = x if x is not None else 0.0\n", &[]),
        ("x: float | None = None\ny: float = x or 0.0\n", &[]),
        (
            "import aesthetic as ae\nk = ae.geo.asset(\"a\", \"k\").kind\nh = k.height\n",
            &[("DSL001", 3, "no attribute `height`")],
        ),
        (
            "import aesthetic as ae\nfrom aesthetic import _ir\nk = ae.geo.asset(\"a\", \"k\").kind\nif not isinstance(k, _ir.Asset):\n    raise ValueError(\"no\")\nh = k.height\n",
            &[],
        ),
        // §6 names, §4 imports
        ("y = x\nx = 1\n", &[("DSL001", 1, "used before assignment")]),
        ("def f() -> int:\n    return y\ny = 1\n", &[]),
        ("x = 1\ny = xx\n", &[("DSL001", 2, "unknown name `xx`")]),
        ("import aesthetic as ae\nx = ae.nope\n", &[("DSL001", 2, "no attribute `nope`")]),
        ("import os\n", &[("DSL002", 1, "`os`")]),
        ("import typing\n", &[("DSL002", 1, "`typing`")]),
    ];
    for (source, want) in rows {
        let found = checked(source);
        let got: Vec<(&str, u32)> = found.iter().map(|(c, l, _)| (c.as_str(), *l)).collect();
        assert_eq!(got, want.iter().map(|(c, l, _)| (*c, *l)).collect::<Vec<_>>(), "{source:?}: {found:?}");
        for ((_, _, message), (_, _, fragment)) in found.iter().zip(*want) {
            assert!(message.contains(fragment), "{source:?}: {message:?} lacks {fragment:?}");
        }
    }
}

/// Each row is an expression that must be true; the program raises with the row when it is not.
#[test]
fn operators_follow_python() {
    let rows = [
        "7 / 2 == 3.5",
        "2 ** 3 == 8",
        "2 ** -1 == 0.5",
        "-(3) == -3",
        "1 == 1.0",
        "\"ab\" + \"c\" == \"abc\"",
        "(1, 2) + (3,) == (1, 2, 3)",
        "\"hello\"[1:3] == \"el\"",
        "\"hello\"[-1] == \"o\"",
        "(1, 2, 3)[-2:] == (2, 3)",
        "\"hi\"[5:] == \"\"",
        "1 < 2 <= 2",
        "(1, 2) < (1, 3)",
        "\"b\" in \"abc\"",
        "2 in (1, 2)",
        "\"k\" in {\"k\": 1}",
        "(0 or 5) == 5",
        "(3 and 4) == 4",
        "int(\"ff\", 16) == 255",
        "int(2.9) == 2",
        "float(\"1.5\") == 1.5",
        "len(\"héllo\") == 5",
        "sorted((3, 1, 2)) == [1, 2, 3]",
        "range(3)[2] == 2",
        "len(range(2, 11, 3)) == 3",
        "[i for i in range(3, 0, -1)] == [3, 2, 1]",
        "len(range(5, 2)) == 0",
        "min(3, 1.5, 2) == 1.5",
        "max((1, 3, 2)) == 3",
        "max(len(w) for w in (\"a\", \"abc\")) == 3",
        "min(*[4, 2]) == 2",
        "abs(-2) == 2",
        "abs(-2.5) == 2.5",
        "round(2.5) == 2",
        "round(-0.5) == 0",
        "round(3.7) == 4",
        "round(2.675, 2) == 2.67",
        "round(0.125, 2) == 0.12",
        "round(7, 2) == 7",
        "min(cm(3), cm(2)) == cm(2)",
        "all(x > 0 for x in (1, 2))",
        "not all(x > 1 for x in (1, 2))",
        "{\"a\": 1, \"a\": 2}[\"a\"] == 2",
        "math.floor(2.5) == 2",
        "cm(10) * 2 == cm(20)",
        "-cm(1) == cm(-1)",
        "isinstance(ae.geo.sphere(\"s\", cm(1)), ae.geo.Solid)",
        "not isinstance(ae.geo.asset(\"a\", \"k\"), ae.geo.Solid)",
    ];
    let checks: String = rows.iter().map(|r| format!("if not ({r}):\n    raise ValueError({r:?})\n")).collect();
    let found = compiled(&format!("import math\nimport aesthetic as ae\nfrom aesthetic.units import cm\n{checks}"));
    assert!(matches!(found.as_slice(), [(code, None, _)] if code == "DSL005"), "{found:?}");
}

#[test]
fn running_reports_the_error_and_the_program_line() {
    let nesting = format!("x = ()\nfor c in \"{}\":\n    x = (x,)\n", "a".repeat(101));
    let sharing = format!("x = (1,)\nfor c in \"{}\":\n    x = (x, x)\n", "a".repeat(25));
    let long = format!("#{}\n", "x".repeat(40_000));
    let doubling = "x = [1]\n".to_string() + &"x = x + x\n".repeat(20);
    let rows: &[(&str, &str, Option<u32>, &str)] = &[
        ("x = 1 / 0\n", "DSL003", Some(1), "ZeroDivisionError"),
        ("x = 0.0 ** -1\n", "DSL003", Some(1), "ZeroDivisionError"),
        ("x = (-8.0) ** 0.5\n", "DSL003", Some(1), "ValueError"),
        ("x = 9223372036854775807 + 1\n", "DSL003", Some(1), "OverflowError"),
        ("i = 5\nx = (1, 2)[i]\n", "DSL003", Some(2), "IndexError"),
        ("x = {\"a\": 1}[\"b\"]\n", "DSL003", Some(1), "KeyError"),
        ("x = int(\"zz\")\n", "DSL003", Some(1), "ValueError"),
        ("x = max(())\n", "DSL003", Some(1), "ValueError"),
        ("x = range(0, 5, 0)\n", "DSL003", Some(1), "ValueError"),
        ("x = range(9223372036854775807)\n", "DSL004", Some(1), "elements"),
        ("x = abs(-9223372036854775807 - 1)\n", "DSL003", Some(1), "OverflowError"),
        ("x = round(1.5, -1)\n", "DSL003", Some(1), "ValueError"),
        ("import math\nx = math.log(0)\n", "DSL003", Some(2), "math domain error"),
        // An error inside the prelude points at the program line that called it.
        (
            "import aesthetic as ae\nc = ae.color.display(\"#zz0000\")\n",
            "DSL003",
            Some(2),
            "ValueError: expected #rrggbb",
        ),
        ("def f(n: int) -> int:\n    return f(n + 1)\nx = f(0)\n", "DSL004", Some(2), "calls and generators nest"),
        (
            "def h() -> bool:\n    return all(g)\ng = (y for x in [1] for y in [h()])\nok = h()\n",
            "DSL004",
            Some(2),
            "calls and generators nest",
        ),
        (&nesting, "DSL004", Some(3), "nests more than 100 deep"),
        (&sharing, "DSL004", Some(3), "written out"),
        // A dict's keys are found by a scan, so building one costs steps per key it holds.
        (
            "s = \"abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMN\"\nd = {(a, b): 1 for a in s for b in s}\n",
            "DSL004",
            Some(2),
            "steps",
        ),
        (&long, "DSL004", None, "the program is"),
        (
            "def f(n: int) -> int:\n    return 0 if n == 0 else f(n - 1) + f(n - 1)\nx = f(40)\n",
            "DSL004",
            Some(2),
            "steps",
        ),
        (&doubling, "DSL004", Some(20), "elements"),
        ("x = 1\n", "DSL005", None, "no module-level `scene`"),
        ("scene = 1\n", "DSL005", None, "`scene` is int"),
        (
            "import aesthetic as ae\nstage = ae.geo.stage(\"stage\")\nscene = ae.scene(\n    \"main\", nodes=[stage], camera=ae.cam.shot(\"cam\", target=stage),\n    look=ae.presets.hero().replace(fstop=float(\"inf\")),\n)\n",
            "DSL006",
            Some(4),
            "`scene.look.fstop` is inf",
        ),
    ];
    for (source, code, line, fragment) in rows {
        let found = compiled(source);
        assert!(
            matches!(found.as_slice(), [(c, l, m)] if c == code && l == line && m.contains(fragment)),
            "{source:?}: {found:?}"
        );
    }
}

/// `solidify` rebuilds a node field by field (the language has no reflection), so a field
/// added to `Node` must be added there too.
#[test]
fn solidify_copies_every_field_of_node() {
    let geo = MODULES.iter().find(|(n, _)| *n == "aesthetic.geo").unwrap().1;
    let solidify = geo.split("def solidify").nth(1).unwrap().split("\ndef ").next().unwrap();
    let Kind::Class { fields, .. } = &native("Node").unwrap().kind else { panic!("Node is a class") };
    for f in *fields {
        assert!(solidify.contains(&format!("{}=", f.name)), "solidify drops `{}`", f.name);
    }
}

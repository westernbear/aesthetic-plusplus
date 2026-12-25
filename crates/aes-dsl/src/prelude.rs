//! The prelude: the language's own library, written in the language. `aesthetic._ir` is not
//! here; it is native (`native.rs`).
use crate::{builtins, lex::lex, parse::parse, syntax::Module};
use aes_ir::Diagnostic;

/// Module name and source. A program imports `aesthetic` and `math`; the prelude itself also
/// imports `typing` (`Sequence`).
pub const MODULES: &[(&str, &str)] = &[
    ("aesthetic", include_str!("../python/aesthetic/__init__.py")),
    ("aesthetic.cam", include_str!("../python/aesthetic/cam.py")),
    ("aesthetic.color", include_str!("../python/aesthetic/color.py")),
    ("aesthetic.edit", include_str!("../python/aesthetic/edit.py")),
    ("aesthetic.geo", include_str!("../python/aesthetic/geo.py")),
    ("aesthetic.layout", include_str!("../python/aesthetic/layout.py")),
    ("aesthetic.light", include_str!("../python/aesthetic/light.py")),
    ("aesthetic.mat", include_str!("../python/aesthetic/mat.py")),
    ("aesthetic.motion", include_str!("../python/aesthetic/motion.py")),
    ("aesthetic.presets", include_str!("../python/aesthetic/presets.py")),
    ("aesthetic.scene", include_str!("../python/aesthetic/scene.py")),
    ("aesthetic.tex", include_str!("../python/aesthetic/tex.py")),
    ("aesthetic.text", include_str!("../python/aesthetic/text.py")),
    ("aesthetic.units", include_str!("../python/aesthetic/units.py")),
];

/// Every prelude module, parsed.
pub struct Prelude {
    pub modules: Vec<(&'static str, Module)>,
}

impl Prelude {
    pub fn load() -> Result<Prelude, Vec<Diagnostic>> {
        let mut modules = vec![];
        for (name, source) in MODULES {
            modules.push((*name, parse(&lex(source)?, source)?));
        }
        Ok(Prelude { modules })
    }

    pub fn module(&self, name: &str) -> Option<&Module> {
        self.modules.iter().find(|(n, _)| *n == name).map(|(_, m)| m)
    }
}

/// A prelude module or a native one (`aesthetic._ir`, `math`, `typing`).
pub fn is_module(name: &str) -> bool {
    MODULES.iter().any(|(n, _)| *n == name) || [builtins::IR, builtins::MATH_MODULE, builtins::TYPING].contains(&name)
}

/// `from package import name`, and `package.name` on a module: the package's own binding
/// first, else the submodule `package.name` (`docs/frontend-spec.md` §4). `check` and `eval`
/// both resolve through here.
pub fn member<T>(binding: Option<T>, package: &str, name: &str, submodule: impl FnOnce(&str) -> T) -> Option<T> {
    binding.or_else(|| {
        let full = format!("{package}.{name}");
        is_module(&full).then(|| submodule(&full))
    })
}

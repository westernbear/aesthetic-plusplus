//! The prelude: the language's own library, written in the language. `aesthetic._ir` is not
//! here; it is native (`native.rs`).
use crate::{builtins, lex::lex, parse::parse, syntax::Module};
use aes_ir::Diagnostic;
use std::collections::BTreeMap;

/// Module name and source. A program imports `aesthetic` and `math`; the prelude itself also
/// imports `typing` (`Sequence`).
pub const MODULES: &[(&str, &str)] = &[
    ("aesthetic", include_str!("../python/aesthetic/__init__.py")),
    ("aesthetic.audio", include_str!("../python/aesthetic/audio.py")),
    ("aesthetic.cam", include_str!("../python/aesthetic/cam.py")),
    ("aesthetic.color", include_str!("../python/aesthetic/color.py")),
    ("aesthetic.comp", include_str!("../python/aesthetic/comp.py")),
    ("aesthetic.edit", include_str!("../python/aesthetic/edit.py")),
    ("aesthetic.fx", include_str!("../python/aesthetic/fx.py")),
    ("aesthetic.geo", include_str!("../python/aesthetic/geo.py")),
    ("aesthetic.layer", include_str!("../python/aesthetic/layer.py")),
    ("aesthetic.layout", include_str!("../python/aesthetic/layout.py")),
    ("aesthetic.light", include_str!("../python/aesthetic/light.py")),
    ("aesthetic.mat", include_str!("../python/aesthetic/mat.py")),
    ("aesthetic.motion", include_str!("../python/aesthetic/motion.py")),
    ("aesthetic.presets", include_str!("../python/aesthetic/presets.py")),
    ("aesthetic.scene", include_str!("../python/aesthetic/scene.py")),
    ("aesthetic.tex", include_str!("../python/aesthetic/tex.py")),
    ("aesthetic.text", include_str!("../python/aesthetic/text.py")),
    ("aesthetic.ui", include_str!("../python/aesthetic/ui.py")),
    ("aesthetic.units", include_str!("../python/aesthetic/units.py")),
];

/// Every prelude module, parsed, plus optional sandboxed local user modules for multi-file programs.
pub struct Prelude {
    pub modules: Vec<(&'static str, Module)>,
    pub user: Vec<(String, String, Module)>,
}

impl Prelude {
    pub fn load() -> Result<Prelude, Vec<Diagnostic>> {
        let mut modules = vec![];
        for (name, source) in MODULES {
            modules.push((*name, parse(&lex(source)?, source)?));
        }
        Ok(Prelude { modules, user: vec![] })
    }

    /// Loads the built-in prelude plus local user modules (multi-shot / component files).
    pub fn load_with_user(user_sources: &BTreeMap<String, String>) -> Result<Prelude, Vec<Diagnostic>> {
        let mut prelude = Self::load()?;
        for (name, source) in user_sources {
            let tag = |mut diags: Vec<Diagnostic>| {
                for d in &mut diags {
                    d.message = format!("{name}: {}", d.message);
                }
                diags
            };
            let tokens = lex(source).map_err(tag)?;
            let parsed = parse(&tokens, source).map_err(tag)?;
            prelude.user.push((name.clone(), source.clone(), parsed));
        }
        Ok(prelude)
    }

    pub fn module(&self, name: &str) -> Option<&Module> {
        self.modules
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, m)| m)
            .or_else(|| self.user.iter().find(|(n, _, _)| n == name).map(|(_, _, m)| m))
    }

    pub fn source(&self, name: &str) -> Option<&str> {
        MODULES
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, s)| *s)
            .or_else(|| self.user.iter().find(|(n, _, _)| n == name).map(|(_, s, _)| s.as_str()))
    }

    pub fn is_user(&self, name: &str) -> bool {
        self.user.iter().any(|(n, _, _)| n == name)
    }

    pub fn is_known(&self, name: &str) -> bool {
        is_module(name) || self.is_user(name)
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

/// Like [`member`], also recognizing local user submodules in `prelude`.
pub fn member_in<T>(
    prelude: &Prelude,
    binding: Option<T>,
    package: &str,
    name: &str,
    submodule: impl FnOnce(&str) -> T,
) -> Option<T> {
    binding.or_else(|| {
        let full = format!("{package}.{name}");
        prelude.is_known(&full).then(|| submodule(&full))
    })
}

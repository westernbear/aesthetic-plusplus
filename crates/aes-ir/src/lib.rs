//! The IR contract between the DSL and the engine.
//!
//! A DSL program builds plain values; its final `scene` is converted to JSON
//! and deserialized into [`Scene`]. Everything the engine does afterwards is a
//! function of this IR, so these types define the language. `#[dsl]` derives
//! both faces of each type from its Rust shape: serde JSON, and the
//! [`schema`] that `aes-dsl` exposes to programs as `aesthetic._ir`.
//!
//! Units and axes are documented on [`Length`], [`Angle`] and [`Duration`], colors on
//! [`Rgb`] and [`DisplayRgb`]. Everything after the IR is a function of it: `aes_render`
//! states what is bit-exact, and randomness comes only from [`seed`].

mod canon;
mod comp;
mod edits;
mod field;
mod look;
mod material;
mod motion;
mod scene;
pub mod schema;

use aes_dsl_derive::dsl;
use serde::{Deserialize, Serialize};

pub use blake3::Hash;
pub use canon::{CODES, canonical_json, ir_hash, seed};
pub use comp::*;
pub use edits::*;
pub use field::*;
pub use look::*;
pub use material::*;
pub use motion::*;
pub use scene::*;

/// Bumped on any change to the IR's shape that an existing scene does not read under: a new
/// optional or list field is not one. `Scene.ir` must equal it.
pub const IR_VERSION: u32 = 2;

/// One kind of finding. Each stage declares its own with [`codes!`];
/// `cargo xtask gen` renders them all into `docs/errors.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Code {
    pub id: &'static str,
    pub severity: Severity,
    pub title: &'static str,
    /// Default repair hint; those of the shared stages are written for DSL programs.
    pub hint: &'static str,
}

/// Declares a stage's codes as constants plus `CODES`, the list of all of them.
///
/// ```
/// aesthetic_plusplus_ir::codes! {
///     PENETRATION = "PHY001" Error "Solids intersect" "Place one on the other, or add clearance(...).";
/// }
/// assert_eq!(CODES, [PENETRATION]);
/// ```
#[macro_export]
macro_rules! codes {
    ($($name:ident = $id:literal $sev:ident $title:literal $hint:literal;)*) => {
        $(pub const $name: $crate::Code =
            $crate::Code { id: $id, severity: $crate::Severity::$sev, title: $title, hint: $hint };)*
        pub const CODES: &[$crate::Code] = &[$($name),*];
    };
}

/// One finding from any stage, in the form the LLM repairs from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    /// What it is about: a declared id, or a section key as `Scene::diff` names them
    /// (`#camera`, `#overlays/title`). `SceneBackend::explain` may put it in the program's
    /// own names.
    pub at: Option<String>,
    /// 1-based program line: where the type checker or runtime put the error, else where the
    /// backend finds `at` (`aes_dsl::locate` for the DSL).
    pub line: Option<u32>,
    pub message: String,
    pub expected: Option<String>,
    pub actual: Option<String>,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Blocks a render; the LLM repairs it.
    Error,
    /// Shown to the LLM; the render goes on.
    Warning,
    /// A loss in the evaluation harness, not in the program: kept with the attempt for the
    /// report, never shown to the LLM or counted in metrics.
    Note,
}

impl Diagnostic {
    pub fn new(code: &Code, at: Option<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.id.into(),
            severity: code.severity,
            at,
            line: None,
            message: message.into(),
            expected: None,
            actual: None,
            hint: Some(code.hint.into()),
        }
    }
}

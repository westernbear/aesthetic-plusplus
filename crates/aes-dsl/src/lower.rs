use crate::check::Checked;
use crate::eval::{Interp, Value, type_name};
use crate::{NO_SCENE, NON_FINITE, RUNTIME_ERROR};
use aes_ir::Diagnostic;
use serde_json::{Map, Number, Value as Json};

/// What a program's `scene` is, as JSON.
pub enum Lowered {
    /// For `aes_ir::Scene::from_value`.
    Scene(Json),
    /// `aes_ir::Edits`.
    Edits(Json),
    /// `aes_ir::CompScene` (`keepframe.scene/3`).
    Comp(Json),
}

/// IR generation: runs a checked program and returns the JSON of its `scene` value
/// (`docs/frontend-spec.md` §7 and §8).
/// `DSL003` runtime error, `DSL004` budget, `DSL005` no `scene`, `DSL006` NaN or infinity.
pub fn lower(checked: &Checked, source: &str) -> Result<Lowered, Vec<Diagnostic>> {
    let mut run = Interp::new(checked.prelude, source);
    let main = run.run(checked.main).map_err(|f| vec![f.into()])?;
    let scene = main.names.borrow().get("scene").cloned();
    match scene {
        Some(v) if is(&v, "Scene") => json(&v, &mut "scene".into(), None).map(Lowered::Scene),
        Some(v) if is(&v, "Edits") => json(&v, &mut "scene".into(), None).map(Lowered::Edits),
        Some(v) if is(&v, "CompScene") => json(&v, &mut "scene".into(), None).map(Lowered::Comp),
        Some(other) => Err(vec![Diagnostic::new(
            &NO_SCENE,
            None,
            format!("`scene` is {}, not the result of ae.scene(...), ae.comp(...) or ae.edit(...)", type_name(&other)),
        )]),
        None => Err(vec![Diagnostic::new(&NO_SCENE, None, "the program binds no module-level `scene`")]),
    }
}

fn is(v: &Value, class: &str) -> bool {
    matches!(v, Value::Instance(i) if i.class.native.is_some_and(|n| n.name == class))
}

/// One value as the IR's JSON (§8). `path` names it for a message, `id` is the id of the
/// object around it, for `locate`.
fn json(v: &Value, path: &mut String, id: Option<&str>) -> Result<Json, Vec<Diagnostic>> {
    Ok(match v {
        Value::None => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Int(i) => Json::from(*i),
        Value::Float(f) | Value::Unit(_, f) => match Number::from_f64(*f) {
            Some(n) => Json::Number(n),
            None => return Err(vec![Diagnostic::new(&NON_FINITE, id.map(String::from), format!("`{path}` is {f}"))]),
        },
        Value::Str(s) => Json::String(s.to_string()),
        Value::Wrap(_, inner) => json(inner, path, id)?,
        Value::Tuple(xs) | Value::List(xs) => {
            let mut out = vec![];
            for (i, x) in xs.iter().enumerate() {
                let len = path.len();
                path.push_str(&format!("[{i}]"));
                out.push(json(x, path, id)?);
                path.truncate(len);
            }
            Json::Array(out)
        }
        Value::Instance(i) => {
            let fields = i.class.fields();
            let id = match fields.iter().position(|f| f.name == "id").map(|at| &i.fields[at]) {
                Some(Value::Str(own)) => Some(&**own),
                _ => id,
            };
            let mut out = Map::new();
            for (f, x) in fields.iter().zip(&i.fields) {
                let len = path.len();
                path.push_str(&format!(".{}", f.name));
                out.insert(f.name.into(), json(x, path, id)?);
                path.truncate(len);
            }
            if let Some((key, tag)) = i.class.tag() {
                out.insert(key.into(), tag.into());
            }
            Json::Object(out)
        }
        other => {
            let message = format!("`{path}` holds {}, which a scene cannot", type_name(other));
            return Err(vec![Diagnostic::new(&RUNTIME_ERROR, id.map(String::from), message)]);
        }
    })
}

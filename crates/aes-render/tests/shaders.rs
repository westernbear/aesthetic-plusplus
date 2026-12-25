//! The shaders parse and validate without a GPU, with readable errors.

/// What field.rs writes after trace.wgsl for a scene without fields.
const PLAIN: &str = "
fn vary(s: Surface, r: ptr<function, Raw>) {}
fn vary_solid(s: Surface, r: ptr<function, Raw>) {}
fn vary_height(s: Surface) -> f32 { return 0.0; }
";

#[test]
fn every_shader_validates() {
    let trace = [include_str!("../src/trace.wgsl"), include_str!("../src/field.wgsl"), PLAIN].concat();
    for (name, src) in [("draft.wgsl", include_str!("../src/draft.wgsl")), ("trace.wgsl", &trace)] {
        let module =
            naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{}", e.emit_to_string_with_path(src, name)));
        let mut v = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all());
        if let Err(e) = v.validate(&module) {
            panic!("{}", e.emit_to_string_with_path(src, name));
        }
    }
}

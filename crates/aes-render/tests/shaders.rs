//! The shaders parse and validate without a GPU, with readable errors.

#[test]
fn every_shader_validates() {
    for (name, src) in
        [("draft.wgsl", include_str!("../src/draft.wgsl")), ("trace.wgsl", include_str!("../src/trace.wgsl"))]
    {
        let module =
            naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{}", e.emit_to_string_with_path(src, name)));
        let mut v = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::all());
        if let Err(e) = v.validate(&module) {
            panic!("{}", e.emit_to_string_with_path(src, name));
        }
    }
}

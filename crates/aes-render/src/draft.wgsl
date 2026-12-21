// Flat-lit color, depth along the view and node ids, in one pass.

struct View {
    clip: mat4x4<f32>,
    eye: vec4<f32>,
    // xyz forward; w is 1 for a perspective view.
    forward: vec4<f32>,
}

@group(0) @binding(0) var<uniform> view: View;

struct Vertex {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) id: u32,
}

struct Varying {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    @location(3) @interpolate(flat) id: u32,
}

struct Targets {
    @location(0) color: vec4<f32>,
    @location(1) depth: f32,
    @location(2) id: u32,
}

@vertex
fn vs(v: Vertex) -> Varying {
    return Varying(view.clip * vec4<f32>(v.position, 1.0), v.position, v.normal, v.color, v.id);
}

@fragment
fn fs(v: Varying) -> Targets {
    // A headlight: toward the eye for a perspective view, against the view for the others.
    var light = -view.forward.xyz;
    if view.forward.w > 0.5 {
        light = normalize(view.eye.xyz - v.world);
    }
    // Both sides lit, so a flipped mesh still reads.
    let shade = 0.25 + 0.75 * abs(dot(normalize(v.normal), light));
    let depth = dot(v.world - view.eye.xyz, view.forward.xyz);
    return Targets(vec4<f32>(v.color * shade, 1.0), depth, v.id);
}

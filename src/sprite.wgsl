struct Pose {
    uv: vec4f,
    placement: vec4f,
}
@group(0) @binding(0) var atlas: texture_2d<f32>;
@group(0) @binding(1) var bilinear: sampler;
@group(0) @binding(2) var<uniform> pose: Pose;
struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}
@vertex fn vs(@builtin(vertex_index) i: u32) -> Vertex {
    let corner = vec2f(f32(i & 1u), f32((i >> 1u) & 1u));
    let screen = pose.placement.xy + corner * pose.placement.zw;
    return Vertex(vec4f(screen * vec2f(2,-2) + vec2f(-1,1),0,1),
                  pose.uv.xy + corner * pose.uv.zw);
}
@fragment fn fs(in: Vertex) -> @location(0) vec4f {
    return textureSample(atlas, bilinear, in.uv);
}

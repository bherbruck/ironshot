// Packed on the host by pipeline.rs. All matrices use column vectors.
struct Globals {
    vp: mat4x4f,
    eye: vec4f,
    ambient: vec4f,
    studio: vec4f,
    counts: vec4u,
}
struct Light { direction: vec4f, radiance: vec4f }
struct Material { albedo: vec4f, emission: vec4f, surface: vec4f }
struct Object {
    model: mat4x4f,
    normal: mat4x4f,
    material: Material,
    keys: vec4u,
}
@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<storage,read> objects: array<Object>;
@group(0) @binding(2) var<storage,read> lights: array<Light>;

struct Vertex {
    @builtin(position) clip: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) @interpolate(flat) index: u32,
    @location(3) @interpolate(flat) face: u32,
}
@vertex
fn vertex(@location(0) pos: vec3f, @location(1) normal: vec3f,
          @location(2) face: u32, @builtin(instance_index) i: u32) -> Vertex {
    let p = objects[i].model * vec4f(pos, 1.);
    let n = objects[i].normal * vec4f(normal, 0.);
    return Vertex(globals.vp * p, p.xyz, n.xyz, i, face);
}

struct Fragment {
    @location(0) color: vec4f,
    @location(1) linear: vec4f,
    @location(2) keys: vec2u,
}
@fragment
fn fragment(v: Vertex) -> Fragment {
    let obj = objects[v.index];
    let view = normalize(globals.eye.xyz - v.world * globals.eye.w);
    var geom = normalize(cross(dpdx(v.world), dpdy(v.world)));
    if dot(geom,view) < 0. { geom = -geom; }
    var n = normalize(v.normal);
    if dot(n,geom) < 0. { n = -n; }
    if dot(v.normal,v.normal) == 0. || dot(n,view) <= 0. { n = geom; }
    let rgb = shade(obj.material,n,view);
    return Fragment(vec4f(grade(rgb),1.), vec4f(rgb,1.), vec2u(obj.keys.x, v.face));
}

// All geometry is in world space. Directions are unit length.
struct Globals {
    vp: mat4x4f,
    eye: vec4f, forward: vec4f, right: vec4f, up: vec4f,
    ambient: vec4f, studio: vec4f, background: vec4f,
    counts: vec4u, // lights, nodes, bounces, seed
    image: vec4u,  // width, height, first path, paths this dispatch
    panorama: vec4f, sampling:vec4u,
}
struct Material { albedo: vec4f, emission: vec4f, surface: vec4f, axis: vec4f, medium: vec4f }
struct Object { material: Material, glass: vec4f, keys: vec4u, maps:vec4u }
struct Light { direction: vec4f, radiance: vec4f, u: vec4f, v: vec4f }
struct Node { lo: vec3f, first: u32, hi: vec3f, end: u32 }
struct Triangle {
    p: vec3f, object: u32, e: vec3f, face: u32, f: vec3f, attributes: u32,
    na: vec4f, nb: vec4f, nc: vec4f,
}
@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<storage, read> objects: array<Object>;
@group(0) @binding(2) var<storage, read> lights: array<Light>;
@group(0) @binding(3) var<storage, read> nodes: array<Node>;
@group(0) @binding(4) var<storage, read> triangles: array<Triangle>;
@group(0) @binding(5) var<storage, read_write> sums: array<vec4f>;
@group(0) @binding(6) var<storage, read_write> picks: array<vec2u>;

const MISS = 0xffffffffu;
const FAR = 1e30;
struct Ray { o: vec3f, d: vec3f }
struct Hit { t: f32, index: u32, uv: vec2f }

fn intersect(ray: Ray, near: f32, far: f32, shadow: bool) -> Hit {
    return trace_except(ray,near,far,shadow,MISS);
}

// A mesh-light endpoint is part of the BVH. Ignore exactly that triangle
// instead of shortening the shadow segment and losing close occluders.
fn trace_except(ray: Ray, near: f32, far: f32, shadow: bool, skip:u32) -> Hit {
    var best = Hit(far, MISS, vec2f(0.));
    let inv = 1. / select(ray.d, vec3f(1e-25), abs(ray.d) < vec3f(1e-25));
    var i = 0u;
    while i < globals.counts.y {
        let node = nodes[i];
        let a = (node.lo - ray.o) * inv;
        let b = (node.hi - ray.o) * inv;
        let lo = min(a,b);
        let hi = max(a,b);
        let enter = max(max(lo.x,lo.y),max(lo.z,near));
        let leave = min(min(hi.x,hi.y),min(hi.z,best.t));
        let branch = node.first == MISS;
        if enter > leave * 1.000002 {
            i = select(i + 1u, node.end, branch);
            continue;
        }
        i++;
        if branch { continue; }
        for (var j = node.first; j < node.end; j++) {
            if j==skip {continue;}
            let tri = triangles[j];
            let p = cross(ray.d,tri.f);
            let det = dot(tri.e,p);
            if abs(det) < 1e-28 { continue; }
            let s = ray.o - tri.p;
            let u = dot(s,p) / det;
            if u < 0. || u > 1. { continue; }
            let q = cross(s,tri.e);
            let v = dot(ray.d,q) / det;
            if v < 0. || u + v > 1. { continue; }
            let t = dot(tri.f,q) / det;
            if t >= near && t < best.t {
                best = Hit(t,j,vec2f(u,v));
                if shadow { return best; }
            }
        }
    }
    return best;
}

fn primary(pixel: vec2f, disk: vec2f) -> Ray {
    // Use one host-rounded reciprocal for every dispatch. A driver may
    // otherwise change how repeated divisions by viewport size are lowered.
    let uv = pixel * bitcast<vec2f>(globals.sampling.zw);
    let offset = (2.*uv.x-1.)*globals.right.xyz + (1.-2.*uv.y)*globals.up.xyz;
    if globals.eye.w == 0. {
        return Ray(globals.eye.xyz + offset, globals.forward.xyz);
    }
    let lens = (normalize(globals.right.xyz)*disk.x + normalize(globals.up.xyz)*disk.y)*globals.forward.w;
    let focus = (globals.forward.xyz + offset)*globals.eye.w;
    return Ray(globals.eye.xyz + lens,normalize(focus-lens));
}

fn primary_hit(ray: Ray) -> Hit {
    let scale = dot(ray.d,globals.forward.xyz);
    return intersect(ray,globals.right.w/scale,globals.up.w/scale,false);
}

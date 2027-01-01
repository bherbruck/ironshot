@group(0) @binding(3) var<storage, read> nodes: array<Node>;
const EDGE_BIAS = 0.;

// A mesh-light endpoint is part of the BVH. Ignore exactly that triangle
// instead of shortening the shadow segment and losing close occluders.
fn trace_except(ray: Ray, near: f32, far: f32, shadow: bool, skip:u32) -> Hit {
    if ALPHA {ray_number++;}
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
                if ALPHA && !covered(tri,vec2f(u,v)) {continue;}
                best = Hit(t,j,vec2f(u,v));
                if shadow { return best; }
            }
        }
    }
    return best;
}

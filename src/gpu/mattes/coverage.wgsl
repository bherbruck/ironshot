// Reuse the path tracer's world buffers, alpha maps and Sobol camera rays.
// Matte visibility needs each intersection's exact fractional contribution,
// including distinct objects at the same depth. Exclude the preceding
// object's shared triangle edges when advancing an equal-depth ray.
@group(0) @binding(3) var<storage,read> nodes: array<Node>;
@group(0) @binding(9) var<storage,read> atlas: array<u32>;
@group(0) @binding(13) var<storage,read> materials: array<u32>;

fn trace_except(ray: Ray, near: f32, far: f32, shadow: bool, previous: u32) -> Hit {
    var closest = Hit(far, MISS, vec2f(0.));
    var owner = MISS;
    let inv = 1. / select(ray.d, vec3f(1e-25), abs(ray.d) < vec3f(1e-25));
    var i = 0u;
    while i < globals.counts.y {
        let node = nodes[i];
        let a = (node.lo - ray.o) * inv;
        let b = (node.hi - ray.o) * inv;
        let lo = min(a,b);
        let hi = max(a,b);
        let enter = max(max(lo.x,lo.y),max(lo.z,near));
        let leave = min(min(hi.x,hi.y),min(hi.z,closest.t));
        let branch = node.first == MISS;
        if enter > leave * 1.000002 {
            i = select(i+1u,node.end,branch);
            continue;
        }
        i++;
        if branch { continue; }
        for (var j = node.first; j < node.end; j++) {
            let tri = triangles[j];
            let p = cross(ray.d,tri.f);
            let det = dot(tri.e,p);
            if abs(det) < 1e-28 { continue; }
            let s = ray.o - tri.p;
            let u = dot(s,p) / det;
            if u < 0. || u > 1. { continue; }
            let q = cross(s,tri.e);
            let v = dot(ray.d,q) / det;
            if v < 0. || u+v > 1. { continue; }
            let t = dot(tri.f,q) / det;
            if !(t>=near && t<far) { continue; }
            if t==near && previous!=MISS && tri.object<=previous { continue; }
            if t<closest.t || (t==closest.t && tri.object<owner) {
                closest = Hit(t,j,vec2f(u,v));
                owner = tri.object;
            }
        }
    }
    return closest;
}

// The two lanes hold independent object and material histograms. Each
// invocation owns one pixel across the full dispatch. A negative weight
// asks the host to replay this batch with more bins and fewer pixels.
struct Bin { ids:vec2u, weights:vec2f }
@group(0) @binding(14) var<storage,read_write> bins:array<Bin>;
@group(0) @binding(15) var<storage,read_write> ranks:array<Bin>;

fn contribute(base:u32, ids:vec2u, weight:f32) -> bool {
    var pending = vec2<bool>(true);
    for (var j=0u; j<globals.counts.x; j++) {
        let i = base+j;
        let old = bins[i];
        let use_bin = pending & ((old.ids==ids) | (old.ids==vec2u(0u)));
        if any(use_bin) {
            bins[i] = Bin(select(old.ids,ids,use_bin),
                          old.weights + select(vec2f(0.),vec2f(weight),use_bin));
            pending = pending & !use_bin;
            if !any(pending) { return true; }
        }
    }
    return false;
}

@compute @workgroup_size(64)
fn accumulate(@builtin(global_invocation_id) invocation:vec3u) {
    let local = invocation.x;
    if local >= globals.image.w { return; }
    let base = local*globals.counts.x;
    if bins[base].weights.x < 0. { return; }
    let pixel = local+globals.counts.z;
    let corner = vec2f(f32(pixel%globals.image.x),f32(pixel/globals.image.x));
    pixel_seed = scramble(pixel+globals.counts.w*0x9e3779b9u);
    for (var s=0u; s<globals.image.z; s++) {
        path_index = s;
        var jitter = vec2f(0.5);
        var disk = vec2f(0.);
        if globals.image.z > 1u {
            jitter = vec2f(draw(pixel_seed,0u),draw(pixel_seed,1u));
            if globals.forward.w>0. {
                dimension = 2u;
                disk = sample_disk();
            }
        }
        let ray = primary(corner+jitter,disk);
        let scale = dot(ray.d,globals.forward.xyz);
        var near = globals.right.w/scale;
        let far = globals.up.w/scale;
        var remaining = globals.ambient.x;
        var previous = MISS;
        while remaining>0. {
            let hit = trace_except(ray,near,far,false,previous);
            if hit.index==MISS { break; }
            let tri = triangles[hit.index];
            let alpha = surface_coverage(tri,hit.uv);
            if alpha>0. {
                let ids = vec2u(objects[tri.object].keys.x,materials[tri.object]);
                let weight=remaining*alpha;
                if weight>0. && !contribute(base,ids,weight) {
                    bins[base].weights = vec2f(-1.);
                    return;
                }
                remaining *= 1.-alpha;
            }
            near = hit.t;
            previous = tri.object;
        }
    }
}

// Only now drop all but the six heaviest IDs. A material shared across
// dozens of small contributors can still win the first material rank.
@compute @workgroup_size(64)
fn rank(@builtin(global_invocation_id) invocation:vec3u) {
    let pixel = invocation.x;
    if pixel >= globals.image.w { return; }
    let base = pixel*globals.counts.x;
    if bins[base].weights.x<0. {
        ranks[pixel*6u] = Bin(vec2u(0u),vec2f(-1.));
        return;
    }
    var top:array<Bin,6>;
    for (var j=0u; j<globals.counts.x; j++) {
        var candidate = bins[base+j];
        if all(candidate.ids==vec2u(0u)) { break; }
        for (var k=0u; k<6u; k++) {
            let old = top[k];
            let better = (candidate.weights>old.weights) |
                ((candidate.weights==old.weights) & (candidate.ids<old.ids));
            top[k] = Bin(select(old.ids,candidate.ids,better),
                         select(old.weights,candidate.weights,better));
            candidate = Bin(select(candidate.ids,old.ids,better),
                            select(candidate.weights,old.weights,better));
            if all(candidate.ids==vec2u(0u)) { break; }
        }
    }
    for (var k=0u; k<6u; k++) {
        let weights = min(vec2f(1.),top[k].weights/f32(globals.image.z));
        ranks[pixel*6u+k] = Bin(select(vec2u(0u),top[k].ids,weights>vec2f(0.)),weights);
    }
}

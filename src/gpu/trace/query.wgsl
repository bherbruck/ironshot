enable wgpu_ray_query;
// Intersections on large triangles can round behind the surface even
// when the incoming ray is short. Allow for error at the edge scale.
const EDGE_BIAS = 1.8e-7;
@group(0) @binding(3) var acceleration: acceleration_structure;

// The BLAS references immutable object-space mesh indices. The TLAS
// instance stores the first corresponding world-space shading triangle.
fn trace_except(ray: Ray, near: f32, far: f32, shadow: bool, skip:u32) -> Hit {
    let miss=Hit(far,MISS,vec2f(0.));
    if near>=far {return miss;}
    var flags=select(RAY_FLAG_NONE,RAY_FLAG_TERMINATE_ON_FIRST_HIT,shadow);
    // Mesh shadows ignore only the sampled endpoint. Expose candidates
    // on these rays so even a blocker right against the lamp can win.
    if ALPHA {ray_number++;}
    if ALPHA || skip!=MISS {flags |= RAY_FLAG_FORCE_NO_OPAQUE;}
    var q:ray_query;
    rayQueryInitialize(&q,acceleration,RayDesc(flags,255u,near,far,ray.o,ray.d));
    while rayQueryProceed(&q) {
        let candidate=rayQueryGetCandidateIntersection(&q);
        let i=candidate.instance_custom_data+candidate.primitive_index;
        if i==skip {continue;}
        if ALPHA {
            let tri=triangles[i];
            let uv=candidate.barycentrics;
            if !covered(tri,select(uv,uv.yx,tri.nc.w>0.)) {continue;}
        }
        rayQueryConfirmIntersection(&q);
    }
    let hit=rayQueryGetCommittedIntersection(&q);
    if hit.kind==0u || hit.t>=far {return miss;}
    let i=hit.instance_custom_data+hit.primitive_index;
    let uv=hit.barycentrics;
    // World-space triangles swap corners 1 and 2 on mirrored instances.
    return Hit(hit.t,i,select(uv,uv.yx,triangles[i].nc.w>0.));
}

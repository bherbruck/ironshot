// Pinhole geometry is independent of the shutter and lens integration.
// Keys stay integer throughout, including the original triangle ordinal.
struct SurfacePixel {
    keys:vec4u,        // part, CAD face, source triangle, visible instance
    bary:vec3f, distance:f32,
    position:vec3f, roughness:f32,
    normal:vec3f, metallic:f32,
    albedo:vec4f, emission:vec4f,
    uv:vec2f, valid:u32, padding:u32,
    motion:vec4f,
}
struct Pose {
    project:mat4x4f,   // local -> clip, with axial camera depth in z
    offsets:vec4u,     // triangle indices, positions, UVs, alpha map
    params:vec4f,
}
struct Part {
    keys:vec4u,        // CAD label stream, mirrored, unused, unused
    emission:vec4f,
    previous:Pose, following:Pose,
}
@group(0) @binding(16) var<storage,read> parts:array<Part>;
@group(0) @binding(17) var<storage,read> labels:array<u32>;
@group(0) @binding(18) var<storage,read_write> pixels:array<SurfacePixel>;

fn center_surface(ray:Ray) -> SurfacePixel {
    var pixel:SurfacePixel;
    let scale = dot(ray.d,globals.forward.xyz);
    var near = globals.right.w/scale;
    let far = globals.up.w/scale;
    var previous = MISS;
    var hit:Hit;
    loop {
        hit = trace_except(ray,near,far,false,previous);
        if hit.index==MISS { return pixel; }
        let candidate = triangles[hit.index];
        if surface_coverage(candidate,hit.uv)>0. { break; }
        near = hit.t;
        previous = candidate.object;
    }
    let tri = triangles[hit.index];
    let part = parts[tri.object];
    let obj = objects[tri.object];
    let weights = vec3f(1.-hit.uv.x-hit.uv.y,hit.uv);
    var face = tri.face;
    if part.keys.x!=0u { face=labels[part.keys.x+tri.face]; }
    pixel.keys = vec4u(obj.keys.x,face,tri.face,tri.object);
    // World construction swaps b and c under a reflection. The caller
    // and both neighboring poses use the original mesh winding.
    pixel.bary = select(weights,weights.xzy,part.keys.y!=0u);
    pixel.distance = hit.t;
    pixel.position = ray.o + ray.d*hit.t;
    var geometric = normalize(cross(tri.e,tri.f));
    if dot(geometric,ray.d)>0. { geometric = -geometric; }
    var n = tri.na.xyz*weights.x + tri.nb.xyz*weights.y + tri.nc.xyz*weights.z;
    if dot(n,geometric)<0. { n = -n; }
    if dot(n,ray.d)<0. { n=normalize(n); } else { n=geometric; }
    let attr = tri.attributes;
    var uv = vec2f(0.);
    if attr!=0u {
        uv = pair(attr)*weights.x + pair(attr+2u)*weights.y + pair(attr+4u)*weights.z;
        if obj.keys.y!=0u {
            let mapped = mapped_normal(tri,obj,weights,uv,n);
            if dot(mapped,-ray.d)>0. && dot(mapped,geometric)>0. { n=mapped; }
        }
    }
    let mr = sample_map(obj.maps.y,uv,false);
    pixel.normal = n;
    pixel.uv = uv;
    pixel.albedo = vec4f(obj.material.albedo.rgb*sample_map(obj.maps.x,uv,true),0.);
    pixel.emission = vec4f(part.emission.rgb*sample_map(obj.maps.z,uv,true),0.);
    pixel.roughness = obj.material.emission.w*mr.y;
    pixel.metallic = obj.material.albedo.w*mr.z;
    return pixel;
}

@compute @workgroup_size(64)
fn trace_surfaces(@builtin(global_invocation_id) invocation:vec3u) {
    if invocation.x>=globals.image.w { return; }
    let i = invocation.x+globals.counts.z;
    let xy = vec2f(f32(i%globals.image.x),f32(i/globals.image.x));
    pixels[invocation.x] = center_surface(primary(xy+vec2f(0.5),vec2f(0.)));
}

// For the projection pass the neighboring geometry replaces the center
// atlas at binding 9, so the alpha sampler is identical in both passes.
fn point(offset:u32, vertex:u32)->vec3f {
    let i=offset+3u*vertex;
    return bitcast<vec3f>(vec3u(atlas[i],atlas[i+1u],atlas[i+2u]));
}

fn displacement(pose:Pose, ordinal:u32, bary:vec3f, current:vec2f)->vec3f {
    if pose.offsets.x==0u { return vec3f(0.); }
    let i=pose.offsets.x+3u*ordinal;
    let a=atlas[i];
    let b=atlas[i+1u];
    let c=atlas[i+2u];
    var alpha=1.;
    if pose.offsets.w!=0u {
        let uv=pose.offsets.z;
        let st=pair(uv+2u*a)*bary.x+pair(uv+2u*b)*bary.y+pair(uv+2u*c)*bary.z;
        alpha=sample_rgba(pose.offsets.w,st,false).a;
    }
    if coverage(pose.params.xy,alpha)<=0. { return vec3f(0.); }
    let p=pose.offsets.y;
    let position=point(p,a)*bary.x+point(p,b)*bary.y+point(p,c)*bary.z;
    let clip=pose.project*vec4f(position,1.);
    if !(clip.z>0. && clip.w>0.) { return vec3f(0.); }
    // Neighbors can be outside the viewport. Test axial depth, without
    // rejecting points outside near/far planes or behind another object.
    let motion=(clip.xy/clip.w-current)*vec2f(0.5,-0.5)*vec2f(globals.image.xy);
    if !all(abs(motion)<vec2f(3.4028234e38)) { return vec3f(0.); }
    return vec3f(motion,1.);
}

@compute @workgroup_size(64)
fn reproject(@builtin(global_invocation_id) invocation:vec3u) {
    let i=invocation.x;
    if i>=globals.image.w { return; }
    let pixel=pixels[i];
    if pixel.keys.x==0u { return; }
    let part=parts[pixel.keys.w];
    let clip=globals.vp*vec4f(pixel.position,1.);
    let center=clip.xy/clip.w;
    let a=displacement(part.previous,pixel.keys.z,pixel.bary,center);
    let b=displacement(part.following,pixel.keys.z,pixel.bary,center);
    pixels[i].valid=u32(a.z)+2u*u32(b.z);
    pixels[i].motion=vec4f(a.xy,b.xy);
}

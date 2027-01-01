@group(0) @binding(9) var<storage,read> atlas: array<u32>;
@group(0) @binding(10) var<storage,read> dome: array<u32>;

fn dome_value(cell:vec2u)->vec3f {
    let p=globals.panorama;
    let rgbe=dome[cell.y*u32(p.x)+cell.x];
    return unpack4x8unorm(rgbe).rgb * (p.w * exp2(f32(rgbe>>24u)-128.));
}
fn optical_maps(offset:u32,uv:vec2f)->vec2f {
    if offset==0u {return vec2f(1.);}
    var thickness=1.;
    if SCATTERING {
        thickness=sample_map(atlas[offset+1u],uv,false).y;
    }
    return vec2f(sample_map(atlas[offset],uv,false).x,thickness);
}
fn mapped_normal(tri:Triangle, obj:Object, weights:vec3f, uv:vec2f, n:vec3f)->vec3f {
    let a=tri.attributes;
    var t:vec3f;
    var b:vec3f;
    if (obj.keys.w&1u)!=0u {
        let tangent=read_tangent(a+6u)*weights.x + read_tangent(a+10u)*weights.y + read_tangent(a+14u)*weights.z;
        t=tangent.xyz;
        b=cross(n,t)*sign(tangent.w);
    } else {
        let ab=pair(a+2u)-pair(a);
        let ac=pair(a+4u)-pair(a);
        let s=sign(ab.x*ac.y-ac.x*ab.y);
        t=(tri.e*ac.y-tri.f*ab.y)*s;
        b=(tri.f*ab.x-tri.e*ac.x)*s;
    }
    t -= n*dot(t,n);
    if dot(t,t)==0. {return n;}
    t=normalize(t);
    let axis=cross(n,t);
    let normal=sample_map(obj.keys.y,uv,false)*2.-vec3f(1.);
    let side=select(-1.,1.,dot(axis,b)>=0.);
    let world=(t*normal.x + axis*side*normal.y)*bitcast<f32>(obj.keys.z)+n*normal.z;
    if dot(world,world)==0. {return n;}
    return normalize(world);
}

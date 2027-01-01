// The host specializes this out of the ordinary opaque pipelines.
override ALPHA:bool=false;
var<private> center_test:bool;
var<private> ray_number:u32;

fn surface_coverage(tri:Triangle, w:vec2f)->f32 {
    let obj=objects[tri.object];
    let record=obj.keys.w>>1u;
    if record==0u { return 1.; }
    var a=1.;
    if obj.maps.x!=0u {
        let i=tri.attributes;
        let uv=pair(i)*(1.-w.x-w.y)+pair(i+2u)*w.x+pair(i+4u)*w.y;
        a=sample_rgba(obj.maps.x,uv,false).a;
    }
    return coverage(pair(record),a);
}

// Stateless per-candidate decisions are independent of traversal order.
// Repeating an intersection in a hardware query gives the same decision.
// A rejected surface consumes neither a bounce nor a BSDF sample dimension.
fn covered(tri:Triangle,w:vec2f)->bool {
    let probability=surface_coverage(tri,w);
    if center_test || probability==0. || probability>=1. {return probability>0.;}
    let primitive=u32(abs(tri.nc.w));
    let key=scramble(objects[tri.object].keys.x+primitive*0x9e3779b9u);
    let stream=scramble(pixel_seed+path_index*0x85ebca6bu);
    let bits=scramble(stream^key^(ray_number*0xc2b2ae35u));
    return f32(bits>>8u)<probability*16777216.;
}

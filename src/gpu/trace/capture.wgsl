// Native lighting capture. The host enables the marked recorder calls only
// in this shader variant. Every invocation owns one pixel in the row band.
// The first ten entries match LightPass::ALL. Up to 32 groups follow.
var<private> aov_path: array<vec3f,42>;
var<private> aov_sum: array<vec3f,42>;
var<private> aov_count: u32;
var<private> aov_sources: u32;
var<private> aov_base: u32;
var<private> aov_band: u32;
var<private> aov_family: u32;
var<private> aov_indirect: u32;
var<private> aov_gloss: vec3f;
var<private> aov_weight: vec3f;

// Reuse the unused tail of the picking buffer to stay within WebGPU's
// eight storage bindings even with the software BVH. Each RGB occupies
// two vec2u words. The first record also carries the sample denominator.
fn aov_begin(i:u32) {
    let header=globals.image.x*globals.image.y*select(1u,2u,globals.background.w==0.);
    let layout_info=picks[header];
    aov_count=layout_info.x;
    aov_sources=header+1u;
    let local_index=i-globals.image.x*globals.sampling.y;
    aov_base=layout_info.y+local_index*2u*(1u+aov_count);
    for (var k=0u;k<aov_count;k++) {
        let offset=aov_base+2u*(1u+k);
        if globals.image.z==0u {
            aov_sum[k]=vec3f(0.);
        } else {
            aov_sum[k]=bitcast<vec3f>(vec3u(picks[offset],picks[offset+1u].x));
        }
    }
}

// The first sensor pass traces RGB. If glass requires another wavelength,
// overwrite only the replayed channel, including events before the glass.
fn aov_sensor(band:u32) {
    aov_band=band;
    aov_family=6u; // volume until the first surface is reached
    aov_gloss=vec3f(0.);
    for (var k=0u;k<aov_count;k++) {
        if band==0u {aov_path[k]=vec3f(0.);}
        else {aov_path[k][band]=0.;}
    }
}

fn aov_add(slot:u32,value:vec3f) {
    if aov_band==0u {aov_path[slot]+=value;}
    else {aov_path[slot][aov_band]+=value[aov_band];}
}

// Source indices are environment, backdrop, packed lights, visible meshes.
fn aov_source(source:u32,value:vec3f) {
    if aov_count>10u {aov_add(10u+picks[aov_sources+source].x,value);}
}

fn aov_mesh(object:u32)->u32 {return 2u+globals.counts.x+object;}

fn aov_primary(slot:u32,source:u32,value:vec3f) {
    aov_add(slot,value);
    aov_source(source,value);
}

fn aov_light(source:u32,radiance:vec3f) {
    let value=aov_weight*radiance;
    aov_source(source,value);
    if aov_family==0u {
        let glossy=value*aov_gloss;
        aov_add(aov_indirect,value-glossy);
        aov_add(2u+aov_indirect,glossy);
    } else {
        aov_add(aov_family+aov_indirect,value);
    }
}

// Match the integrator's per-sample half-float range guard. Applying the
// same channel gain to every contribution preserves additive reconstruction.
fn aov_accumulate(value:vec3f) {
    let gain=vec3f(65504.)/max(value,vec3f(65504.));
    for (var k=0u;k<aov_count;k++) {
        aov_sum[k]+=aov_path[k]*gain;
    }
}

fn aov_store(beauty:vec3f,denominator:u32) {
    picks[aov_base]=bitcast<vec2u>(beauty.xy);
    picks[aov_base+1u]=bitcast<vec2u>(vec2f(beauty.z,f32(denominator)));
    for (var k=0u;k<aov_count;k++) {
        let offset=aov_base+2u*(1u+k);
        picks[offset]=bitcast<vec2u>(aov_sum[k].xy);
        picks[offset+1u]=vec2u(bitcast<u32>(aov_sum[k].z),0u);
    }
}

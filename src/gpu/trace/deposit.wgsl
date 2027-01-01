// One header texel, a power of two bucket heads and four texels
// per successful photon. Zero is the end of a chain. The read pass
// starts after all writes, so each path only needs exclusive ownership
// of its own slot and atomic access to the counter and bucket head.
struct Launch { start:vec4u, direction:vec4u, energy:vec4u }
@group(0) @binding(15) var<storage,read> launches:array<Launch>;
@group(0) @binding(16) var<storage,read_write> deposits:array<atomic<u32>>;

fn photon_row(i:u32,v:vec3f,tag:u32) {
    let bits=bitcast<vec3u>(v);
    atomicStore(&deposits[i],bits.x);
    atomicStore(&deposits[i+1u],bits.y);
    atomicStore(&deposits[i+2u],bits.z);
    atomicStore(&deposits[i+3u],tag);
}

fn store_photon(index:u32,instance:u32,p:vec3f,geo:vec3f,incoming:vec3f,flux:vec3f) {
    let radius=bitcast<f32>(globals.sampling.y);
    let mask=globals.sampling.z;
    let bucket=photon_bucket(photon_cell(p,radius),mask);
    let slot=atomicAdd(&deposits[3],1u);
    let next=atomicExchange(&deposits[(1u+bucket)*4u],slot+1u);
    let base=(2u+mask)*4u+slot*16u;
    photon_row(base,p,instance);
    photon_row(base+4u,geo,next);
    photon_row(base+8u,incoming,launches[index].energy.w>>1u);
    photon_row(base+12u,flux,0u);
}

@compute @workgroup_size(64)
fn emit_photons(@builtin(global_invocation_id) id:vec3u) {
    let index=globals.image.z+id.x;
    if index>=globals.image.w {return;}
    let ray=launches[index];
    trace_photon(index,ray.start,ray.direction,vec4u(ray.energy.xyz,ray.energy.w&1u),globals.sampling.w);
}

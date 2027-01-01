// One list per pixel. Counter and links are zeroed between tiles. The
// gather pass completes before resolve reads any list. Node indices in
// the links are one-based so zero denotes an empty list.
struct Layer {
    rgb:vec2u, opacity:f32, depth:f32,
    instance:u32, triangle:u32, face:u32, next:u32,
}
@group(0) @binding(4) var backdrop:texture_2d<f32>;
@group(0) @binding(5) var opaque_depth:texture_depth_2d;
@group(0) @binding(6) var opaque_keys:texture_2d<u32>;
@group(0) @binding(7) var<storage,read_write> links:array<atomic<u32>>;
@group(0) @binding(8) var<storage,read_write> fragments:array<Layer>;
@group(0) @binding(9) var<uniform> tile:vec4u;

fn head(pixel:vec2u)->u32 {
    let local=pixel-tile.xy;
    return 1u+local.x+local.y*tile.z;
}

@fragment fn gather(v:Vertex)->@location(0) vec4f {
    let pixel=vec2u(v.clip.xy);
    let color=surface(v,true);
    if color.a>0. && v.clip.z<textureLoad(opaque_depth,vec2i(pixel),0) {
        let slot=atomicAdd(&links[0],1u);
        if slot>=arrayLength(&fragments) {return vec4f(0.);}
        let prev=atomicExchange(&links[head(pixel)],slot+1u);
        let rgb=vec2u(pack2x16float(color.rg),pack2x16float(vec2f(color.b,0.)));
        fragments[slot]=Layer(rgb,color.a,v.clip.z,v.index,v.triangle,v.face,prev);
    }
    return vec4f(0.);
}

// Submission order breaks equal-depth ties. Neither allocation order nor
// application-defined face labels affect the ordering.
fn nearer(a:Layer,b:Layer)->bool {
    if a.depth!=b.depth {return a.depth<b.depth;}
    if a.instance!=b.instance {return a.instance<b.instance;}
    return a.triangle<b.triangle;
}

@vertex fn fullscreen(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    let uv=vec2f(f32((i<<1u)&2u),f32(i&2u));
    return vec4f(uv*2.-vec2f(1.),0.,1.);
}

struct Display {
    @location(0) color:vec4f,
    @location(1) linear:vec4f,
    @location(2) keys:vec2u,
    @builtin(frag_depth) depth:f32,
}

@fragment fn composite(@builtin(position) p:vec4f)->Display {
    let pixel=vec2i(p.xy);
    let base=textureLoad(backdrop,pixel,0);
    var keys=textureLoad(opaque_keys,pixel,0).xy;
    var depth=textureLoad(opaque_depth,pixel,0);
    let first=atomicLoad(&links[head(vec2u(p.xy))]);
    var rgb=vec3f(0.);
    var alpha=0.;
    var remaining=1.;
    var previous:Layer;
    var picked=false;
    // Re-scan only the short list local to this pixel. No fixed-size
    // private array or layer cutoff. Stop as soon as a sheet is opaque.
    while first!=0u && remaining>0. {
        var best:Layer;
        var found=false;
        var more=false;
        var i=first;
        while i!=0u {
            let layer=fragments[i-1u];
            i=layer.next;
            if picked && !nearer(previous,layer) {continue;}
            if found {more=true;}
            if !found || nearer(layer,best) {
                best=layer;
                found=true;
            }
        }
        if !found {break;}
        if !picked {
            keys=vec2u(objects[best.instance].keys.x,best.face);
            depth=best.depth;
            picked=true;
        }
        let radiance=vec3f(unpack2x16float(best.rgb.x),unpack2x16float(best.rgb.y).x);
        let weight=remaining*best.opacity;
        rgb+=weight*radiance;
        alpha+=weight;
        remaining*=1.-best.opacity;
        previous=best;
        if !more {break;}
    }
    if base.a>0. {
        rgb+=remaining*base.rgb;
        alpha=1.;
    } else if alpha>0. {
        rgb/=alpha;
    } else {
        return Display(vec4f(0.),vec4f(0.),keys,depth);
    }
    return Display(vec4f(grade(rgb),alpha),vec4f(rgb,alpha),keys,depth);
}

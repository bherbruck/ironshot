fn path(start: Ray) -> vec3f {
    var ray = start;
    var hit = primary_hit(ray);
    var result = vec3f(0.);
    var weight = vec3f(1.);
    // At most one entry per bounce. The host enforces a 32-bounce limit.
    var media: array<u32,32>;
    var count = 0u;
    var pdf = 0.;
    // The filter threshold is the largest density that can trigger blur.
    // Start there so primary hits and chains of ideal interfaces stay sharp.
    var min_pdf = globals.studio.w;
    var eta_compensation = 1.;
    var opaque_bounces = 0u;
    for (var depth = 0u; depth <= globals.counts.z; depth++) {
        var absorption = vec3f(0.);
        var extinction = vec3f(0.);
        var incident_ior = 1.;
        var flight = FAR;
        var g = 0.;
        if count>0u {
            let medium = objects[media[count-1u]];
            absorption = medium.glass.rgb;
            incident_ior = medium.material.surface.x;
            let sigma = medium.material.medium.y;
            extinction=absorption+sigma;
            if sigma>0. {
                flight = -log(random())/sigma;
                g = medium.material.medium.z;
            }
        }
        if depth>0u {
            result += weight * cards(ray,min(hit.t,flight),pdf,absorption);
        }
        if flight<hit.t {
            if depth==globals.counts.z {break;}
            pdf=0.;
            weight *= exp(-absorption*flight);
            ray = Ray(ray.o+flight*ray.d,phase(ray.d,g));
            hit = intersect(ray,0.,FAR,false);
            continue;
        }
        if hit.index == MISS {
            if depth == 0u { return globals.background.rgb; }
            return result + weight * (environment(ray.d)+dome_escape(ray.d,pdf));
        }
        weight *= exp(-absorption*hit.t);
        let tri = triangles[hit.index];
        let obj = objects[tri.object];
        var m = obj.material;
        var transmission = obj.glass.w;
        let v = -ray.d;
        let outside = normalize(cross(tri.e,tri.f));
        let entering = dot(outside,v) >= 0.;
        let geo = select(-outside,outside,entering);
        let ns = tri.na.xyz*(1.-hit.uv.x-hit.uv.y)+tri.nb.xyz*hit.uv.x+tri.nc.xyz*hit.uv.y;
        var n = geo;
        if dot(ns,ns) > 0. {
            let normal = normalize(select(ns,-ns,dot(ns,geo)<0.));
            if dot(normal,v)>0. { n=normal; }
        }
        if tri.attributes != 0u {
            let a=tri.attributes;
            let w=vec3f(1.-hit.uv.x-hit.uv.y,hit.uv);
            let uv=pair(a)*w.x+pair(a+2u)*w.y+pair(a+4u)*w.z;
            let data=sample_map(obj.maps.y,uv,false);
            m.albedo *= vec4f(sample_map(obj.maps.x,uv,true),data.z);
            m.emission.w *= data.y;
            transmission *= sample_map(obj.maps.w,uv,false).x;
            if obj.keys.y!=0u {
                let mapped=mapped_normal(tri,obj,w,uv,n);
                if dot(mapped,geo)>0. && dot(mapped,v)>0. { n=mapped; }
            }
        }
        transmission *= 1.-m.albedo.w;
        let p = ray.o + ray.d * hit.t;
        let bias = max(peak(abs(p))+hit.t,0.001)*0.000001;
        let origin = p + geo * bias;
        if peak(m.emission.rgb)>0. {
            result += weight * mesh_hit(tri,hit,ray.d,pdf);
        }
        let min_slope=filter_slope(min_pdf);
        if transmission > 0. && random() < transmission {
            var eta = incident_ior/m.surface.x;
            if !entering {
                eta = incident_ior;
                if count>1u {eta /= objects[media[count-2u]].material.surface.x;}
                if count==0u {
                    eta = m.surface.x;
                    weight *= exp(-obj.glass.rgb*hit.t);
                }
            }
            let b = lobe(m,n,v,vec3f(0.),min_slope);
            let rough = (m.emission.w>0. || min_slope>0.) && eta!=1.;
            // A filtered dielectric exit can connect a broad transmitted
            // lobe directly to a card or sky. Only sample the air side.
            let through = min_slope>0. && !entering && count<=1u;
            if rough {
                m.medium.w = eta;
                result += weight * direct(Surface(origin,p-geo*bias,geo,through,extinction,hit.index),m,b);
            }
            let event = cross_boundary(b,eta,rough,origin,geo,depth==0u && entering);
            result += weight * event.reflection;
            let side = dot(geo,event.direction);
            if event.factor<=0. || (event.transmitted && side>=0.) || (!event.transmitted && side<=0.) {break;}
            weight *= event.factor;
            if rough {min_pdf=min(min_pdf,event.pdf);}
            pdf = select(event.pdf,0.,event.transmitted && !through);
            if event.transmitted {
                if entering {
                    if count>=32u {break;}
                    media[count] = tri.object;
                    count++;
                } else if count>0u {
                    count--;
                }
                eta_compensation /= eta*eta;
                ray=Ray(p-geo*bias,normalize(event.direction));
            } else {
                ray=Ray(origin,normalize(event.direction));
            }
        } else {
            opaque_bounces++;
            if transmission>0. {m.albedo.w=min(m.albedo.w/(1.-transmission),1.);}
            let f0 = mix(vec3f(dielectric(m.surface.x)),m.albedo.rgb,m.albedo.w);
            let b = lobe(m,n,v,f0,min_slope);
            result += weight * direct(Surface(origin,origin,geo,false,extinction,hit.index),m,b);
            let event = scatter(m,b);
            if event.pdf<=0. || dot(event.direction,geo)<=0. { break; }
            pdf = event.pdf;
            min_pdf=min(min_pdf,event.pdf);
            weight *= event.weight;
            ray = Ray(origin,event.direction);
        }
        // Trace one final visibility ray for direct illumination. In particular,
        // a path trapped by total internal reflection cannot see the sky.
        if depth==globals.counts.z {
            let blocker=intersect(ray,0.,FAR,false);
            var outgoing_extinction=vec3f(0.);
            if count>0u {
                let medium=objects[media[count-1u]];
                outgoing_extinction=medium.glass.rgb+medium.material.medium.y;
            }
            result+=weight*cards(ray,blocker.t,pdf,outgoing_extinction);
            if blocker.index==MISS {
                result+=weight*(environment(ray.d)+dome_escape(ray.d,pdf));
            } else {
                let lamp=triangles[blocker.index];
                result+=weight*exp(-outgoing_extinction*blocker.t)*mesh_hit(lamp,blocker,ray.d,pdf);
            }
            break;
        }
        // Let the first diffuse bounce finish its glass chain before roulette.
        // Otherwise only a few paths connect a dark receiver to a bright light
        // through the refractive boundaries above it.
        if depth >= 2u && opaque_bounces>=2u {
            let survival = clamp(peak(weight)*eta_compensation,0.05,0.95);
            if random()>=survival { break; }
            weight /= survival;
        }
        hit = intersect(ray,0.,FAR,false);
    }
    return result;
}

fn film(pixel: vec2u) -> vec2f {
    let uv = vec2f(random(),random());
    // Inverse CDF of a normalized tent. Widen the footprint across pixel edges.
    let lo = select(vec2f(0.),vec2f(0.125),pixel == vec2u(0u));
    let hi = select(vec2f(1.),vec2f(0.875),pixel + 1u == globals.image.xy);
    let centered = 2.*mix(lo,hi,uv) - 1.;
    return 0.5 + sign(centered) * (1. - sqrt(1. - abs(centered)));
}

@compute @workgroup_size(8,8,1)
fn integrate(@builtin(global_invocation_id) local_id: vec3u) {
    let id = local_id + vec3u(0u,globals.sampling.y,0u);
    if any(id.xy >= globals.image.xy) { return; }
    let i = id.x + id.y * globals.image.x;
    var accum = vec4f(0.,0.,0.,1.);
    if globals.image.z == 0u {
        // Center-ray picks stay stable under lens sampling and pixel jitter.
        let center = primary(vec2f(id.xy)+vec2f(0.5),vec2f(0.));
        let h = primary_hit(center);
        var keys = vec2u(0u);
        if h.index != MISS {
            let tri = triangles[h.index];
            keys = vec2u(objects[tri.object].keys.x,tri.face);
            let clip = globals.vp * vec4f(center.o+center.d*h.t,1.);
            accum.w = saturate(clip.z/clip.w);
        }
        picks[i] = keys;
    } else {
        accum = sums[i];
    }
    pixel_seed = scramble(i+globals.counts.w*0x9e3779b9u);
    for (var s=0u; s<globals.image.w; s++) {
        path_index = globals.image.z+s;
        dimension = 0u;
        let pixel = vec2f(id.xy)+film(id.xy);
        let value = path(primary(pixel,sample_disk()));
        accum = vec4f(accum.rgb + clamp(value,vec3f(0.),vec3f(65504.)),accum.w);
    }
    sums[i] = accum;
}

// Resolve through the same grade, color space, depth and CAD ID attachments
// as the raster preview. Storage buffers are read-only in the fragment stage.
@group(0) @binding(7) var<storage,read> colors: array<vec4f>;
@group(0) @binding(8) var<storage,read> keys_in: array<vec2u>;
@vertex fn fullscreen(@builtin(vertex_index) i:u32) -> @builtin(position) vec4f {
    let uv = vec2f(f32((i<<1u)&2u),f32(i&2u));
    return vec4f(uv*2.-vec2f(1.),0.,1.);
}
struct Fragment {
    @location(0) color: vec4f,
    @location(1) linear: vec4f,
    @location(2) keys: vec2u,
    @builtin(frag_depth) depth: f32,
}
@fragment fn resolve(@builtin(position) pos: vec4f) -> Fragment {
    let index = u32(pos.x) + u32(pos.y)*globals.image.x;
    let value = colors[index];
    let rgb = value.rgb / f32(globals.image.z + globals.image.w);
    return Fragment(vec4f(grade(rgb),1.),vec4f(rgb,1.),keys_in[index],value.w);
}

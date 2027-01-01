fn path(start: Ray) -> vec3f {
    var ray = start;
    var hit = primary_hit(ray);
    var result = vec3f(0.);
    var weight = vec3f(1.);
    // At most one entry per bounce. The host enforces a 32-bounce limit.
    var media: array<u32,32>;
    var count = 0u;
    var pdf = 0.;
    var eta_compensation = 1.;
    for (var depth = 0u; depth <= globals.counts.z; depth++) {
        var absorption = vec3f(0.);
        var incident_ior = 1.;
        var flight = FAR;
        var g = 0.;
        if count>0u {
            let medium = objects[media[count-1u]];
            absorption = medium.glass.rgb;
            incident_ior = medium.material.surface.x;
            let sigma = medium.material.medium.y;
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
        pdf=0.;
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
            m.emission *= vec4f(sample_map(obj.maps.z,uv,true),data.y);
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
        result += weight * m.emission.rgb;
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
            let b = lobe(m,n,v,vec3f(0.));
            let rough = m.emission.w>0. && eta!=1.;
            if rough {
                m.medium.w = eta;
                result += weight * direct(origin,geo,m,b,depth<globals.counts.z);
            }
            let event = cross_boundary(b,eta,rough);
            let side = dot(geo,event.direction);
            if event.factor<=0. || (event.transmitted && side>=0.) || (!event.transmitted && side<=0.) {break;}
            if depth==globals.counts.z {
                var sky=environment(event.direction);
                if globals.panorama.w>0. {
                    let escape=Ray(select(origin,p-geo*bias,event.transmitted),normalize(event.direction));
                    if intersect(escape,0.,FAR,true).index==MISS {
                        sky+=event.factor*dome_escape(escape.d,event.pdf);
                    }
                }
                return result + weight * sky;
            }
            weight *= event.factor;
            pdf = event.pdf;
            if event.transmitted {
                if entering {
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
            if transmission>0. {m.albedo.w=min(m.albedo.w/(1.-transmission),1.);}
            let f0 = mix(vec3f(dielectric(m.surface.x)),m.albedo.rgb,m.albedo.w);
            let b = lobe(m,n,v,f0);
            result += weight * direct(origin,geo,m,b,depth<globals.counts.z);
            if depth == globals.counts.z {
                var indirect = globals.ambient.rgb*m.albedo.rgb;
                if globals.studio.x>0. {
                    indirect += studio_reflection(m,n,v,f0);
                }
                if globals.panorama.w>0. {
                    // A terminal BSDF visibility ray keeps sharp metallic
                    // reflections low-variance, even with zero extra bounces.
                    let event=scatter(m,b);
                    if event.pdf>0. && dot(event.direction,geo)>0. &&
                       intersect(Ray(origin,event.direction),0.,FAR,true).index==MISS {
                        indirect += event.weight*dome_escape(event.direction,event.pdf);
                    }
                }
                return result + weight*indirect;
            }
            let event = scatter(m,b);
            if event.pdf<=0. || dot(event.direction,geo)<=0. { break; }
            pdf = event.pdf;
            weight *= event.weight;
            ray = Ray(origin,event.direction);
        }
        if depth >= 2u {
            let survival = clamp(peak(weight)*eta_compensation,0.05,0.95);
            if random()>=survival { break; }
            weight /= survival;
        }
        hit = intersect(ray,0.,FAR,false);
    }
    return result;
}

// First two Sobol dimensions with an independent digital shift per pixel.
// The second direction matrix is Pascal's triangle modulo two. Factor the
// transform into butterfly stages. Batch boundaries never reset the sequence.
fn film(index: u32, seed: u32, pixel: vec2u) -> vec2f {
    let x = reverseBits(index);
    var y = x;
    y ^= (y & 0x55555555u) << 1u;
    y ^= (y & 0x33333333u) << 2u;
    y ^= (y & 0x0f0f0f0fu) << 4u;
    y ^= (y & 0x00ff00ffu) << 8u;
    y ^= y << 16u;
    let shift = vec2u(scramble(seed ^ 0x7389b3ddu),scramble(seed ^ 0x5c419b79u));
    let uv = (vec2f((vec2u(x,y) ^ shift) >> vec2u(9u)) + 0.5) / 8388608.;
    // Inverse CDF of a normalized tent. Widen the footprint across pixel edges.
    let lo = select(vec2f(0.),vec2f(0.125),pixel == vec2u(0u));
    let hi = select(vec2f(1.),vec2f(0.875),pixel + 1u == globals.image.xy);
    let centered = 2.*mix(lo,hi,uv) - 1.;
    return 0.5 + sign(centered) * (1. - sqrt(1. - abs(centered)));
}

@compute @workgroup_size(8,8,1)
fn integrate(@builtin(global_invocation_id) id: vec3u) {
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
    for (var s=0u; s<globals.image.w; s++) {
        state = scramble(i+globals.counts.w*0x9e3779b9u) ^ scramble(globals.image.z+s);
        let pixel = vec2f(id.xy)+film(globals.image.z+s,i+globals.counts.w*0x9e3779b9u,id.xy);
        // Keep the existing independent lens and bounce dimensions.
        state += 0x3c6ef372u;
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

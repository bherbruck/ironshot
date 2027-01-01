const GRID_ENABLED=false;
fn trace_band(start: Ray, first: Hit, band:u32) -> BandResult {
    // @fiber fiber_travel=0.;
    // @capture if GRID_ENABLED {aov_family=6u;}
    var ray = start;
    var hit = first;
    var result = vec3f(0.);
    var weight = vec3f(1.);
    // At most one entry per bounce. The host enforces a 32-bounce limit.
    var media: array<u32,32>;
    // Preserve the entry sample across reflections and nested dielectrics.
    // Specialization removes this stack for the ordinary RGB shader.
    var thickness: array<f32,32>;
    var count = 0u;
    var dispersed=false;
    var delta=0.;
    if (DISPERSION || SCATTERING || GRID_ENABLED) && first.index!=MISS {
        // A back face on a fully transmitting first hit means the camera
        // starts inside this shell. Reflections must stay in that medium.
        let tri=triangles[first.index];
        let obj=objects[tri.object];
        let mapped=SCATTERING && tri.attributes!=0u && obj.maps.w!=0u && atlas[obj.maps.w+1u]!=0u;
        if (GRID_ENABLED || mapped || obj.material.medium.w>0. || obj.material.medium.y>0.) &&
           obj.glass.w==1. &&
           dot(cross(tri.e,tri.f),ray.d)>0. {
            var optics=vec2f(1.);
            var metallic=obj.material.albedo.w;
            if tri.attributes!=0u {
                let a=tri.attributes;
                let w=vec3f(1.-first.uv.x-first.uv.y,first.uv);
                let uv=pair(a)*w.x+pair(a+2u)*w.y+pair(a+4u)*w.z;
                optics=optical_maps(obj.maps.w,uv);
                metallic*=sample_map(obj.maps.y,uv,false).z;
            }
            if optics.x==1. && metallic==0. {
                media[0]=tri.object;
                if SCATTERING {thickness[0]=optics.y;}
                count=1u;
                if DISPERSION && obj.material.medium.w>0. {
                    delta=sensor_delta(band);
                    dispersed=true;
                }
            }
        }
    }
    var pdf = 0.;
    // The filter threshold is the largest density that can trigger blur.
    // Start there so primary hits and chains of ideal interfaces stay sharp.
    var min_pdf = globals.studio.w;
    var eta_compensation = 1.;
    var opaque_bounces = 0u;
    // @caustics let photon_info=photon(0u);
    // @caustics var photon_chain=MISS;
    for (var depth = 0u; depth <= globals.counts.z; depth++) {
        // The guide belongs to this vertex only. A medium, terminal hit or
        // spectral replay must never inherit a previous surface proposal.
        // @guiding surface_guide=GuideProposal();
        var absorption = vec3f(0.);
        var extinction = vec3f(0.);
        var incident_ior = 1.;
        var flight = FAR;
        var g = 0.;
        if count>0u {
            let medium = objects[media[count-1u]];
            absorption = medium.glass.rgb;
            if SCATTERING {absorption*=thickness[count-1u];}
            incident_ior = index_at(medium.material,delta);
            let sigma = medium.material.medium.y;
            extinction=absorption+sigma;
            if SCATTERING && sigma>0. {
                flight = -log(random())/sigma;
                g = medium.material.medium.z;
            }
        }
        // A light reached by the first continuation is still direct.
        // @capture aov_weight=weight;
        // @capture aov_indirect=select(0u,1u,depth>1u);
        // @grid let leg=grid_leg(ray,min(hit.t,flight),absorption,depth==0u,count>0u);
        // @grid if leg.distance<flight {flight=leg.distance;g=leg.phase;}
        // @grid result+=weight*leg.emission;
        // @grid // @capture if depth==0u {aov_primary(8u,0u,weight*leg.emission);}
        // @grid // @capture else {aov_light(0u,leg.emission);}
        // @caustics let photon_path=photon_covered(photon_chain,count);
        // @caustics if !photon_path {
        if depth>0u {
            result += weight * cards(ray,min(hit.t,flight),pdf,absorption);
        }
        // @caustics }
        // @grid weight*=leg.trans;
        // @grid // @capture aov_weight=weight;
        if !GRID_ENABLED && SCATTERING && flight<hit.t {
            // @caustics photon_chain=MISS;
            // @fiber fiber_travel=0.;
            if depth==globals.counts.z {break;}
            weight *= exp(-absorption*flight);
            // @capture aov_weight=weight;
            // @capture aov_indirect=select(0u,1u,depth>0u);
            let point=ray.o+flight*ray.d;
            let outgoing=phase(ray.d,g);
            scattering_g=g;
            let medium=Surface(point,point,ray.d,false,extinction,MISS);
            result+=weight*direct(medium,Material(),Lobe());
            pdf=phase_density(ray.d,outgoing,g);
            ray = Ray(point,outgoing);
            hit = intersect(ray,0.,FAR,false);
            continue;
        }
        // @grid if flight<hit.t {
        // @caustics // @grid     photon_chain=MISS;
        // @grid     weight*=exp(-absorption*flight);
        // @grid     // @capture aov_weight=weight;
        // @grid     // @capture aov_indirect=select(0u,1u,depth>0u);
        // @grid     // @fiber fiber_travel=0.;
        // @grid     let point=ray.o+flight*ray.d;
        // @grid     let medium=Surface(point,point,ray.d,false,extinction,MISS);
        // @grid     scattering_g=g;
        // @grid     result+=weight*direct(medium,Material(),Lobe());
        // @grid     let outgoing=phase(ray.d,g);
        // @grid     pdf=phase_density(ray.d,outgoing,g);
        // @grid     ray=Ray(point,outgoing);
        // @grid } else {
        if hit.index == MISS {
            if depth == 0u {
                let backdrop=weight*globals.background.rgb*globals.background.w;
                // @capture aov_primary(9u,1u,backdrop);
                return BandResult(result+backdrop,false);
            }
            let sky=environment(ray.d)+dome_escape(ray.d,pdf);
            result+=weight*sky;
            // @capture aov_light(0u,sky);
            break;
        }
        weight *= exp(-absorption*hit.t);
        // @capture aov_weight=weight;
        let tri = triangles[hit.index];
        let obj = objects[tri.object];
        var m = obj.material;
        // The local BSDF reuses this lane for a relative index, set only
        // on a rough dielectric event. The stored medium stays immutable.
        m.medium.w=0.;
        var transmission = obj.glass.w;
        var density = 1.;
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
        // @film var film_uv=vec2f(0.);
        if tri.attributes != 0u {
            let a=tri.attributes;
            let w=vec3f(1.-hit.uv.x-hit.uv.y,hit.uv);
            let uv=pair(a)*w.x+pair(a+2u)*w.y+pair(a+4u)*w.z;
            // @film film_uv=uv;
            let data=sample_map(obj.maps.y,uv,false);
            m.albedo *= vec4f(sample_map(obj.maps.x,uv,true),data.z);
            m.emission.w *= data.y;
            let optics=optical_maps(obj.maps.w,uv);
            transmission *= optics.x;
            density=optics.y;
            if obj.keys.y!=0u {
                let mapped=mapped_normal(tri,obj,w,uv,n);
                if dot(mapped,geo)>0. && dot(mapped,v)>0. { n=mapped; }
            }
        }
        // @film base_film=vec3f(0.);
        // @film if obj.maps.w!=0u && m.medium.x>=0. {
        // @film     base_film=sample_film(atlas[obj.maps.w+2u],film_uv);
        // @film     film_roughness=m.emission.w;
        // @film }
        transmission *= 1.-m.albedo.w;
        let p = ray.o + ray.d * hit.t;
        let distance_bias = max(peak(abs(p))+hit.t,0.001)*0.000001;
        let bias = max(distance_bias, peak(max(abs(tri.e),abs(tri.f)))*EDGE_BIAS);
        let origin = p + geo * bias;
        // @caustics if !photon_path {
        if peak(m.emission.rgb)>0. {
            let emission=mesh_hit(tri,hit,ray.d,pdf);
            result += weight * emission;
            // @capture if depth==0u {aov_primary(8u,aov_mesh(tri.object),weight*emission);}
            // @capture else {aov_light(aov_mesh(tri.object),emission);}
        }
        // @caustics }
        // @fiber fiber_travel=0.;
        let min_slope=filter_slope(min_pdf);
        // Match CPU training eligibility after applying all surface maps.
        // The opaque layered override shares the reflection proposal.
        // @guiding if depth<globals.counts.z && transmission==0. && m.medium.x!=-1. &&
        // @guiding    m.albedo.w<0.5 && peak(m.albedo.rgb)>0. && !(m.medium.x>0. && m.medium.y>0.) {
        // @guiding     surface_guide=guide_lookup(origin,n);
        // @guiding }
        // Lighting sampled at a second scattering point is indirect.
        // @capture aov_indirect=select(0u,1u,depth>0u);
        // @caustics let previous_chain=photon_chain;
        // @caustics let receives_photons=photon_info.w!=0u && count==0u && transmission==0. &&
        // @caustics     m.albedo.w<1. && m.medium.x!=-1.;
        // @caustics photon_chain=select(MISS,0u,receives_photons);
        if transmission > 0. && random() < transmission {
            if DISPERSION && obj.material.medium.w>0. {
                if !dispersed {
                    delta=sensor_delta(band);
                    dispersed=true;
                }
                m.surface.x=index_at(obj.material,delta);
            }
            var eta = incident_ior/m.surface.x;
            if !entering {
                eta = incident_ior;
                if count>1u {eta /= index_at(objects[media[count-2u]].material,delta);}
                if count==0u {
                    eta = m.surface.x;
                    weight *= exp(-obj.glass.rgb*density*hit.t);
                }
            }
            let b = lobe(m,n,v,vec3f(0.),min_slope);
            let rough = (m.emission.w>0. || min_slope>0.) && eta!=1.;
            // A filtered dielectric exit can connect a broad transmitted
            // lobe directly to a card or sky. Only sample the air side.
            let through = min_slope>0. && !entering && count<=1u;
            // @capture aov_weight=weight;
            // @capture if depth==0u {aov_family=2u;}
            if rough {
                m.medium.w = eta;
                var mapped_exit=false;
                // @caustics mapped_exit=through && count==1u && previous_chain>=1u && previous_chain<photon_info.z;
                result += weight * direct_surface(Surface(origin,p-geo*bias,geo,through,extinction,hit.index),m,b,mapped_exit);
            }
            let event = cross_boundary(b,eta,rough,origin,geo,!GRID_ENABLED && depth==0u && entering);
            // @caustics if previous_chain<photon_info.z && (count>0u || event.transmitted) {
            // @caustics     photon_chain=previous_chain+1u;
            // @caustics }
            result += weight * event.reflection;
            // @capture if depth==0u && event.transmitted {aov_family=4u;}
            let side = dot(geo,event.direction);
            if peak(event.factor)<=0. || (event.transmitted && side>=0.) || (!event.transmitted && side<=0.) {break;}
            weight *= event.factor;
            if rough {min_pdf=min(min_pdf,event.pdf);}
            pdf = select(event.pdf,0.,event.transmitted && !through);
            if event.transmitted {
                if entering {
                    if count>=32u {break;}
                    media[count] = tri.object;
                    if SCATTERING {thickness[count]=density;}
                    count++;
                } else if count>0u {
                    count--;
                }
                eta_compensation /= eta*eta;
                ray=Ray(p-geo*bias,normalize(event.direction));
            } else {
                ray=Ray(origin,normalize(event.direction));
            }
        // @openpbr } else if m.medium.x==-2. {
        // @openpbr     openpbr_prepare(obj.maps.w+2u,m,n,v);
        // @openpbr     // @capture if depth==0u {aov_family=0u;}
        // @caustics // @openpbr     if receives_photons {
        // @caustics // @openpbr         result+=weight*gather_photons(photon_info,tri.object,p,geo,n,m,Lobe());
        // @caustics // @openpbr     }
        // @openpbr     let surface=Surface(origin,origin,geo,false,extinction,hit.index);
        // @openpbr     result+=weight*direct(surface,m,Lobe());
        // @openpbr     let event=layered_scatter();
        // @openpbr     if event.pdf<=0. || dot(event.direction,geo)<=0. {break;}
        // @openpbr     pdf=event.pdf;
        // @openpbr     min_pdf=min(min_pdf,pdf);
        // @openpbr     weight*=event.weight;
        // @openpbr     ray=Ray(origin,event.direction);
        // @openpbr     opaque_bounces++;
        // @fiber } else if m.medium.x==-1. {
        // @fiber     let surface=Surface(p,p,geo,false,extinction,hit.index);
        // @fiber     fiber_prepare(tri,hit,v,geo,bias,entering);
        // @fiber     result+=weight*direct(surface,m,Lobe());
        // @fiber     let event=fiber_scatter();
        // @fiber     if event.pdf<=0. {break;}
        // @fiber     pdf=event.pdf;
        // @fiber     min_pdf=min(min_pdf,pdf);
        // @fiber     weight*=event.weight;
        // @fiber     ray=fiber_spawn(p,event.direction);
        // @fiber     fiber_travel=max(0.,dot(ray.o-p,event.direction));
        // @fiber     opaque_bounces++;
        } else {
            opaque_bounces++;
            if transmission>0. {m.albedo.w=min(m.albedo.w/(1.-transmission),1.);}
            let f0 = mix(vec3f(dielectric(m.surface.x)),m.albedo.rgb,m.albedo.w);
            let b = lobe(m,n,v,f0,min_slope);
            // @capture if depth==0u {aov_family=0u;}
            // @caustics if receives_photons {
            // @caustics     result+=weight*gather_photons(photon_info,tri.object,p,geo,n,m,lobe(m,n,v,f0,0.));
            // @caustics }
            result += weight * direct(Surface(origin,origin,geo,false,extinction,hit.index),m,b);
            let event = scatter(m,b);
            if event.pdf<=0. || dot(event.direction,geo)<=0. { break; }
            pdf = event.pdf;
            min_pdf=min(min_pdf,event.pdf);
            weight *= event.weight;
            ray = Ray(origin,event.direction);
        }
        // Both scatter routines return throughput divided by the material
        // density. Replace that denominator for either proposal, leaving
        // the physical lobe width used by glossy filtering unchanged. The
        // next card, mesh or environment hit competes against this mixture.
        // @guiding if surface_guide.strength>0. {
        // @guiding     let mixture=guide_pdf(surface_guide,ray.d,pdf);
        // @guiding     weight*=pdf/mixture;
        // @guiding     pdf=mixture;
        // @guiding }
        // @grid }
        // Trace one final visibility ray for direct illumination. In particular,
        // a path trapped by total internal reflection cannot see the sky.
        if depth==globals.counts.z {
            let blocker=intersect(ray,0.,FAR,false);
            var outgoing_extinction=vec3f(0.);
            if count>0u {
                let medium=objects[media[count-1u]];
                outgoing_extinction=medium.glass.rgb;
                if SCATTERING {outgoing_extinction*=thickness[count-1u];}
                outgoing_extinction+=vec3f(medium.material.medium.y);
            }
            // @capture aov_weight=weight;
            // @grid grid_terminal=true;
            // @caustics let terminal_caustic=photon_covered(photon_chain,count);
            // @caustics if !terminal_caustic {
            result+=weight*cards(ray,blocker.t,pdf,outgoing_extinction);
            // @caustics }
            // @grid let last=grid_march(ray,0.,blocker.t,outgoing_extinction,BALLISTIC,FAR,0.);
            // @grid result+=weight*last.emission;
            // @grid // @capture aov_light(0u,last.emission);
            // @grid weight*=last.trans;
            // @grid // @capture aov_weight=weight;
            if blocker.index==MISS {
                let sky=environment(ray.d)+dome_escape(ray.d,pdf);
                result+=weight*sky;
                // @capture aov_light(0u,sky);
            } else {
                // @caustics if terminal_caustic {break;}
                let lamp=triangles[blocker.index];
                let value=weight*exp(-outgoing_extinction*blocker.t)*mesh_hit(lamp,blocker,ray.d,pdf);
                result+=value;
                // @capture aov_weight=vec3f(1.);
                // @capture aov_light(aov_mesh(lamp.object),value);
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
    return BandResult(result,dispersed);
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
    let transparent=globals.background.w==0.;
    // @capture aov_begin(i);
    let matte=i+globals.image.x*globals.image.y;
    var count=0.;
    var accum = vec4f(0.,0.,0.,1.);
    if globals.image.z == 0u {
        // Center-ray picks stay stable under lens sampling and pixel jitter.
        let center = primary(vec2f(id.xy)+vec2f(0.5),vec2f(0.));
        if ALPHA {center_test=true;}
        let h = primary_hit(center);
        if ALPHA {center_test=false;}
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
        if transparent {count=bitcast<f32>(picks[matte].x);}
    }
    pixel_seed = scramble(i+globals.counts.w*0x9e3779b9u);
    for (var s=0u; s<globals.image.w; s++) {
        path_index = globals.image.z+s;
        dimension = 0u;
        let pixel = vec2f(id.xy)+film(id.xy);
        if ALPHA {ray_number=0u;}
        let start=primary(pixel,sample_disk());
        let first=primary_hit(start);
        if transparent && first.index==MISS && !GRID_ENABLED {continue;}
        let value = path(start,first);
        if transparent {
            if first.index!=MISS {count+=1.;}
            // @grid else {count+=grid_alpha;}
        }
        // @capture aov_accumulate(value);
        accum = vec4f(accum.rgb + clamp(value,vec3f(0.),vec3f(65504.)),accum.w);
    }
    sums[i] = accum;
    // @capture aov_store(accum.rgb,select(f32(globals.image.z+globals.image.w),count,transparent));
    if transparent {picks[matte]=vec2u(bitcast<u32>(count),0u);}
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
    return resolve_color(index,colors[index]);
}
fn resolve_color(index:u32,value:vec4f) -> Fragment {
    if globals.background.w==0. {
        let count=bitcast<f32>(keys_in[index+globals.image.x*globals.image.y].x);
        let samples=f32(globals.image.z+globals.image.w);
        if count==0. && all(value.rgb==vec3f(0.)) {
            return Fragment(vec4f(0.),vec4f(0.),keys_in[index],value.w);
        }
        // A purely emissive transparent field carries additive RGB at
        // zero opacity. Retain its average without dividing by zero.
        let rgb=value.rgb/select(samples,count,count>0.);
        let alpha=count/samples;
        return Fragment(vec4f(grade(rgb),alpha),vec4f(rgb,alpha),keys_in[index],value.w);
    }
    let rgb = value.rgb / f32(globals.image.z + globals.image.w);
    return Fragment(vec4f(grade(rgb),1.),vec4f(rgb,1.),keys_in[index],value.w);
}

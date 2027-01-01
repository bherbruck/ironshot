// Power heuristic. Use ratios bounded by one to avoid overflow.
fn mis(pdf:f32, other:f32)->f32 {
    if pdf<=0. {return 0.;}
    let scale=max(pdf,other);
    let p=pdf/scale;
    let q=other/scale;
    return p*p/(p*p+q*q);
}

// Light cards add radiance along unoccluded secondary rays. They never
// obscure the backdrop or block another card. A delta reflection/refraction
// has no competing next-event sample, signaled by a zero scattering pdf.
fn cards(ray:Ray,far:f32,pdf:f32,absorption:vec3f)->vec3f {
    var sum=vec3f(0.);
    for(var i=0u;i<globals.counts.x;i++){
        let light=lights[i];
        if light.direction.w<=0. {continue;}
        let area=cross(light.u.xyz,light.v.xyz);
        let facing=dot(-ray.d,area);
        if facing==0. || (facing<0. && light.radiance.w==0.) {continue;}
        let delta=ray.o-light.direction.xyz;
        let t=dot(delta,area)/facing;
        if t<=0. || t>=far {continue;}
        if !card_contains(light,area,delta+ray.d*t) {continue;}
        var pdf_distance=t;
        var pdf_origin=delta;
        // @fiber pdf_distance+=fiber_travel;
        // @fiber pdf_origin-=ray.d*fiber_travel;
        // Evaluate exactly the proposal used at the previous vertex.
        // For a beam, s = tan(theta) / tan(half spread).
        let plane=card_footprint(light,area,pdf_origin);
        var density:vec2f;
        if plane.w!=0. {
            let cosine=abs(dot(plane.xyz,ray.d));
            if cosine<=0. {continue;}
            let s=length(cross(plane.xyz,ray.d))*light.u.w/cosine;
            if s>=1. {continue;}
            density=beam_density(light,cosine,s);
        } else {
            density=card_density(light,area,ray.d,pdf_distance*pdf_distance);
        }
        if density.y<=0. {continue;}
        let weight=select(1.,mis(pdf,density.x),pdf>0.);
        var value=light.radiance.rgb * density.y * weight * exp(-absorption*t);
        // @grid value*=grid_shadow(ray,t,grid_terminal);
        sum+=value;
        // @capture aov_light(2u+i,value);
    }
    return sum;
}

// Shadow rays on opposite sides need opposite geometric offsets. Check
// both the geometric and smooth normal, as in continuation sampling.
struct Surface {
    origin:vec3f, other:vec3f, geo:vec3f, through:bool,
    extinction:vec3f, triangle:u32,
}

// Both homogeneous media and grids use the phase function in place of
// cosine-weighted surface scattering. Its PDF competes with each light PDF.
var<private> scattering_g:f32;
fn medium_transfer(s:Surface,l:vec3f,t:f32,pdf:f32,skip:u32)->vec3f {
    let shadow=Ray(s.origin,l);
    if trace_except(shadow,0.,t,true,skip).index!=MISS {return vec3f(0.);}
    let density=phase_density(s.geo,l,scattering_g);
    var value=density*exp(-s.extinction*t);
    // @grid value*=grid_shadow(shadow,t,true);
    if pdf==0. {return value;}
    return value*(mis(pdf,density)/pdf);
}

fn light_transfer(s:Surface,m:Material,b:Lobe,l:vec3f,t:f32,pdf:f32,skip:u32)->vec3f {
    if (GRID_ENABLED || SCATTERING) && s.triangle==MISS {return medium_transfer(s,l,t,pdf,skip);}
    // @openpbr if m.medium.x==-2. {return layered_transfer(s,l,t,pdf,skip);}
    // @fiber if m.medium.x==-1. {return fiber_transfer(s,l,t,pdf,skip);}
    let local=transpose(b.basis)*l;
    let front=dot(s.geo,l);
    var e:Evaluation;
    var attenuation=vec3f(1.);
    if local.z>0. && front>0. {
        if trace_except(Ray(s.origin,l),0.,t,true,skip).index!=MISS {return vec3f(0.);}
        attenuation=exp(-s.extinction*t);
        // @grid attenuation*=grid_shadow(Ray(s.origin,l),t,true);
        e=evaluate(m,b,local);
        // All non-delta surface NEE (area, mesh and dome) shares this path.
        // @guiding if pdf>0. {e.pdf=guide_pdf(surface_guide,l,e.pdf);}
    } else if s.through && local.z<0. && front<0. {
        if trace_except(Ray(s.other,l),0.,t,true,skip).index!=MISS {return vec3f(0.);}
        // @grid attenuation=grid_shadow(Ray(s.other,l),t,true);
        e=evaluate_transmission(b,local,m.medium.w);
    } else {return vec3f(0.);}
    let cosine=abs(local.z);
    if pdf==0. {return e.value*cosine*attenuation;}
    return e.value*(cosine*mis(pdf,e.pdf)/pdf)*attenuation;
}

// Every direct proposal competes with a BSDF or phase sample for visibility.
fn direct(s:Surface,m:Material,b:Lobe)->vec3f {
    return direct_surface(s,m,b,false);
}

fn direct_surface(surface:Surface,m:Material,b:Lobe,mapped_exit:bool)->vec3f {
    var s=surface;
    var result=dome_direct(s,m,b);
    // Filtered glass can connect the receiver to an explicit emitter
    // through its final boundary. The map already sampled transmission
    // along this chain. Reflections and the dome still need camera MIS.
    s.through=s.through && !mapped_exit;
    if mesh_cells()>0u {result+=mesh_direct(s,m,b);}
    for (var i=0u;i<globals.counts.x;i++) {
        let light=lights[i];
        var l=light.direction.xyz;
        var distance_to_light=FAR;
        var pdf=0.;
        var intensity=light.radiance.rgb;
        if light.direction.w>0. {
            let uv=vec2f(random(),random());
            var card=sample_card(light,s.origin,uv);
            if s.through && (card.pdf<=0. || dot(s.geo,card.dir)<0.) {
                // Re-evaluate the same draw about the transmitted ray origin.
                // Its distance and potentially its footprint have changed.
                card=sample_card(light,s.other,uv);
                if dot(s.geo,card.dir)>=0. {continue;}
            }
            if card.pdf<=0. || card.gain<=0. {continue;}
            distance_to_light=card.distance;
            l=card.dir;
            pdf=card.pdf;
            intensity*=card.gain;
        } else if light.direction.w<0. {
            let opposite=s.through && dot(s.geo,l-s.origin)<0.;
            let delta=l-select(s.origin,s.other,opposite);
            distance_to_light=length(delta);
            if distance_to_light<=1e-10 {continue;}
            l=delta/distance_to_light;
            let gain=punctual_gain(light,l,distance_to_light);
            if gain<=0. {continue;}
            intensity*=gain;
        }
        let value=intensity*light_transfer(s,m,b,l,distance_to_light,pdf,MISS);
        result+=value;
        // @capture aov_light(2u+i,value);
    }
    return result;
}

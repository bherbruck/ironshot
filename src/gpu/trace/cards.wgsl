// Power heuristic. Use ratios bounded by one to avoid overflow.
fn mis(pdf:f32, other:f32)->f32 {
    if pdf<=0. {return 0.;}
    let scale=max(pdf,other);
    let p=pdf/scale;
    let q=other/scale;
    return p*p/(p*p+q*q);
}

fn projected_area(light:Light,dir:vec3f)->f32 {
    let projected=dot(cross(light.u.xyz,light.v.xyz),-dir);
    return select(max(0.,projected),abs(projected),light.radiance.w>0.);
}

// Light cards add radiance along unoccluded secondary rays. They never
// obscure the backdrop or block another card. A delta reflection/refraction
// has no competing next-event sample, signaled by a zero scattering pdf.
fn cards(ray:Ray,far:f32,pdf:f32,absorption:vec3f)->vec3f {
    var sum=vec3f(0.);
    for(var i=0u;i<globals.counts.x;i++){
        let light=lights[i];
        if light.direction.w<=0. {continue;}
        let projected=projected_area(light,ray.d);
        if projected<=0. {continue;}
        let area=cross(light.u.xyz,light.v.xyz);
        let delta=ray.o-light.direction.xyz;
        let t=dot(delta,area)/dot(-ray.d,area);
        if t<=0. || t>=far {continue;}
        let offset=delta+ray.d*t;
        let half_area=0.5*dot(area,area);
        if abs(dot(cross(offset,light.v.xyz),area))>half_area ||
           abs(dot(cross(light.u.xyz,offset),area))>half_area {continue;}
        var pdf_distance=t;
        // @fiber pdf_distance+=fiber_travel;
        let light_pdf=pdf_distance*pdf_distance/projected;
        let weight=select(1.,mis(pdf,light_pdf),pdf>0.);
        var value=light.radiance.rgb * weight * exp(-absorption*t);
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

fn light_transfer(s:Surface,m:Material,b:Lobe,l:vec3f,t:f32,pdf:f32,skip:u32)->vec3f {
    // @grid if s.triangle==MISS {return grid_transfer(s,l,t,pdf,skip);}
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

// Sample each rectangle uniformly in area, converting the pdf to inverse
// steradians. Every depth also draws a BSDF sample for direct visibility.
fn direct(s:Surface,m:Material,b:Lobe)->vec3f {
    var result=dome_direct(s,m,b);
    if mesh_cells()>0u {result+=mesh_direct(s,m,b);}
    for (var i=0u;i<globals.counts.x;i++) {
        let light=lights[i];
        var l=light.direction.xyz;
        var distance_to_light=FAR;
        var pdf=0.;
        var intensity=light.radiance.rgb;
        if light.direction.w>0. {
            let point=l+light.u.xyz*(random()-0.5)+light.v.xyz*(random()-0.5);
            let opposite=s.through && dot(s.geo,point-s.origin)<0.;
            let delta=point-select(s.origin,s.other,opposite);
            let r2=dot(delta,delta);
            if r2<=1e-20 {continue;}
            distance_to_light=sqrt(r2);
            l=delta/distance_to_light;
            let projected=projected_area(light,l);
            if projected<=0. {continue;}
            pdf=r2/projected;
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

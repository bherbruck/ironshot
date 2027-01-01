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
        if light.direction.w==0. {continue;}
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
        let light_pdf=t*t/projected;
        let weight=select(1.,mis(pdf,light_pdf),pdf>0.);
        sum+=light.radiance.rgb * weight * exp(-absorption*t);
    }
    return sum;
}

// Sample each rectangle uniformly in area, converting the pdf to inverse
// steradians. Only compare techniques when a BSDF sample will also be drawn.
fn direct(origin:vec3f,geo:vec3f,m:Material,b:Lobe,secondary:bool)->vec3f {
    var result=dome_direct(origin,geo,m,b);
    for (var i=0u;i<globals.counts.x;i++) {
        let light=lights[i];
        var l=light.direction.xyz;
        var distance_to_light=FAR;
        var pdf=1.;
        let finite=light.direction.w>0.;
        if finite {
            let delta=l-origin+light.u.xyz*(random()-0.5)+light.v.xyz*(random()-0.5);
            let r2=dot(delta,delta);
            if r2<=1e-20 {continue;}
            distance_to_light=sqrt(r2);
            l=delta/distance_to_light;
            let projected=projected_area(light,l);
            if projected<=0. {continue;}
            pdf=r2/projected;
        }
        let local=transpose(b.basis)*l;
        if local.z<=0. || dot(geo,l)<=0. {continue;}
        if intersect(Ray(origin,l),0.,distance_to_light,true).index!=MISS {continue;}
        let e=evaluate(m,b,local);
        let weight=select(1.,mis(pdf,e.pdf),secondary && finite);
        result+=e.value*light.radiance.rgb*(local.z*weight/pdf);
    }
    return result;
}

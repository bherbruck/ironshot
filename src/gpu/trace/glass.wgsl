// Compile the initial medium lookup and volume lighting only when a
// visible transmitting material scatters or uses textured absorption.
override SCATTERING:bool = false;

// Glass sampling depends on the path tracer's scattering specialization.
// The shared atlas also compiles independently for surface and matte passes.
fn optical_maps(offset:u32,uv:vec2f)->vec2f {
    if offset==0u {return vec2f(1.);}
    var thickness=1.;
    if SCATTERING {
        thickness=sample_map(atlas[offset+1u],uv,false).y;
    }
    return vec2f(sample_map(atlas[offset],uv,false).x,thickness);
}

// Dielectric Fresnel reflectance for relative IOR = incident / transmitted.
fn boundary(cos_in:f32,eta:f32)->f32 {
    if eta==1. {return 0.;}
    let sin2=eta*eta*(1.-cos_in*cos_in);
    if sin2>=1. {return 1.;}
    let cos_out=sqrt(1.-sin2);
    let s=(eta*cos_in-cos_out)/(eta*cos_in+cos_out);
    let p=(cos_in-eta*cos_out)/(cos_in+eta*cos_out);
    return 0.5*(s*s+p*p);
}

// Sample the Henyey-Greenstein phase function. Sampling the actual phase
// density cancels its weight. Absorption is integrated along each free flight.
fn phase(forward:vec3f,g:f32)->vec3f {
    let u=random();
    var cosine=2.*u-1.;
    // @grid if g==2. {cosine=clamp(2.*sinh(asinh(4.*u-2.)/3.),-1.,1.);} else
    if abs(g)>1e-4 {
        let ratio=(1.-g*g)/(1.-g+2.*g*u);
        cosine=clamp((1.+g*g-ratio*ratio)/(2.*g),-1.,1.);
    }
    let azimuth=TURN*random();
    let axis=select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(forward.y)>0.9);
    let x=normalize(cross(axis,forward));
    let ring=x*cos(azimuth)+cross(forward,x)*sin(azimuth);
    return forward*cosine+ring*sqrt(max(0.,1.-cosine*cosine));
}

fn phase_density(forward:vec3f,dir:vec3f,g:f32)->f32 {
    if abs(g)<=1e-4 {return 0.25*INV_PI;}
    let projected=clamp(dot(forward,dir),-1.,1.);
    // @grid if g==2. {return (3./16.)*INV_PI*(1.+projected*projected);}
    let a=abs(g);
    let d=(1.-a)*(1.-a)+2.*a*(1.-sign(g)*projected);
    return 0.25*INV_PI*(1.-g*g)/(d*sqrt(d));
}

// A point or spot cannot be reached by phase-function sampling. Connect
// it explicitly inside the current medium. A boundary between the point
// and the collision blocks this straight connection as it would refract.
fn punctual_in_scatter(point:vec3f,forward:vec3f,g:f32,extinction:vec3f)->vec3f {
    var sum=vec3f(0.);
    for (var i=0u;i<globals.counts.x;i++) {
        let light=lights[i];
        if light.direction.w>=0. {continue;}
        let delta=light.direction.xyz-point;
        let distance_to_light=length(delta);
        if distance_to_light<=1e-10 {continue;}
        let l=delta/distance_to_light;
        let gain=punctual_gain(light,l,distance_to_light);
        if gain<=0. || intersect(Ray(point,l),0.,distance_to_light,true).index!=MISS {
            continue;
        }
        let value=light.radiance.rgb*exp(-extinction*distance_to_light)*
            (gain*phase_density(forward,l,g));
        sum+=value;
        // @capture aov_light(2u+i,value);
    }
    return sum;
}

struct BoundaryEvent {
    direction:vec3f, factor:vec3f, transmitted:bool, pdf:f32, reflection:vec3f,
}

fn masking(l:vec3f, slopes:vec2f)->f32 {
    return 2.*abs(l.z)*visibility(vec3f(l.xy,abs(l.z)),slopes);
}

// Jacobian for visible-normal sampling of the refractive half-vector.
fn refraction_pdf(eta:f32,vh:f32,lh:f32,visible_density:f32,reflectance:f32)->f32 {
    let denom=eta*vh+lh;
    return visible_density*vh*(1.-reflectance)*abs(lh)/max(1e-30,denom*denom);
}

fn evaluate_transmission(b:Lobe,l:vec3f,eta:f32)->Evaluation {
    let axis=eta*b.view+l;
    let h=normalize(select(axis,-axis,axis.z<0.));
    let vh=dot(b.view,h);
    let lh=dot(l,h);
    if vh<=0. || lh>=0. {return Evaluation(vec3f(0.),0.);}
    let density=2.*distribution(h,b.slopes)*visibility(b.view,b.slopes);
    let plain=boundary(saturate(vh),eta);
    // @film if film_active(base_film) {
    // @film     let response=coated_boundary(saturate(vh),eta,plain);
    // @film     let kernel=refraction_pdf(eta,vh,lh,density,0.);
    // @film     let value=(1.-response.rgb)*(eta*eta*kernel*masking(l,b.slopes)/abs(l.z));
    // @film     return Evaluation(value,kernel*(1.-response.w));
    // @film }
    let pdf=refraction_pdf(eta,vh,lh,density,plain);
    let value=eta*eta*pdf*masking(l,b.slopes)/abs(l.z);
    return Evaluation(vec3f(value),pdf);
}

fn cross_boundary(b:Lobe,eta:f32,rough:bool,origin:vec3f,geo:vec3f,primary_entry:bool)->BoundaryEvent {
    var h=vec3f(0.,0.,1.);
    if rough {h=visible_normal(b.view,b.slopes,sample_disk());}
    let vh=saturate(dot(b.view,h));
    var reflectance=boundary(vh,eta);
    var reflected_rgb=vec3f(reflectance);
    // @film if film_active(base_film) {
    // @film     let response=coated_boundary(vh,eta,reflectance);
    // @film     reflectance=response.w;
    // @film     reflected_rgb=response.rgb;
    // @film }
    var transmitted=random()>=reflectance;
    var outgoing=reflect(-b.view,h);
    var pdf=0.;
    var visible_density=0.;
    if rough {
        visible_density=2.*distribution(h,b.slopes)*visibility(b.view,b.slopes);
        pdf=0.25*reflectance*visible_density;
    }
    // At the first air/glass interface, integrate both Fresnel outcomes
    // when reflection escapes. This removes branch noise from bright cards
    // while retaining the original MIS weights for each microfacet normal.
    // With a reflected blocker, sample one branch as usual.
    var factor=vec3f(1.);
    // @film if film_active(base_film) && reflectance>0. && reflectance<1. {
    // @film     factor=select(reflected_rgb/reflectance,(1.-reflected_rgb)/(1.-reflectance),transmitted);
    // @film }
    var reflection=vec3f(0.);
    if primary_entry && reflectance>0. && reflectance<1. && outgoing.z>0. {
        let ray=Ray(origin,normalize(b.basis*outgoing));
        if dot(ray.d,geo)>0. && intersect(ray,0.,FAR,true).index==MISS {
            // The escaping Fresnel branch is a direct glossy path even
            // when its paired continuation refracts through the solid.
            // @capture let saved_weight=aov_weight;
            // @capture aov_weight*=reflected_rgb*select(1.,masking(outgoing,b.slopes),rough);
            let sky=environment(ray.d);
            let hdr=dome_escape(ray.d,pdf);
            let radiance=cards(ray,FAR,pdf,vec3f(0.))+sky+hdr;
            // @capture aov_light(0u,sky+hdr);
            // @capture aov_weight=saved_weight;
            reflection=reflected_rgb*radiance*select(1.,masking(outgoing,b.slopes),rough);
            transmitted=true;
            factor=1.-reflected_rgb;
        }
    }
    if transmitted {
        outgoing=refract(-b.view,h,eta);
        pdf=refraction_pdf(eta,vh,dot(outgoing,h),visible_density,reflectance);
        factor*=eta*eta;
    }
    if rough {factor*=masking(outgoing,b.slopes);}
    if (outgoing.z<=0. && !transmitted) || (outgoing.z>=0. && transmitted) {
        factor=vec3f(0.);
    }
    return BoundaryEvent(b.basis*outgoing,factor,transmitted,pdf,reflection);
}

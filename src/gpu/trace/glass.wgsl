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

struct BoundaryEvent { direction:vec3f, factor:f32, transmitted:bool, pdf:f32 }

fn cross_boundary(b:Lobe,eta:f32,rough:bool)->BoundaryEvent {
    var h=vec3f(0.,0.,1.);
    if rough {h=visible_normal(b.view,b.slopes,sample_disk());}
    let cosine=saturate(dot(b.view,h));
    let reflectance=boundary(cosine,eta);
    let transmitted=random()>=reflectance;
    var outgoing=reflect(-b.view,h);
    var pdf=0.;
    if transmitted {
        outgoing=refract(-b.view,h,eta);
    } else if rough {
        pdf=0.5*reflectance*distribution(h,b.slopes)*visibility(b.view,b.slopes);
    }
    var factor=select(1.,eta*eta,transmitted);
    if rough {
        let l=vec3f(outgoing.xy,abs(outgoing.z));
        factor *= 2.*l.z*visibility(l,b.slopes);
    }
    if (outgoing.z<=0. && !transmitted) || (outgoing.z>=0. && transmitted) {
        factor=0.;
    }
    return BoundaryEvent(b.basis*outgoing,factor,transmitted,pdf);
}

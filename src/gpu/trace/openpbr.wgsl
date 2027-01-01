// Opaque OpenPBR layers shared by direct lighting and continuation.
// All public directions point away from the surface in world space.
// The CPU provides the same GGX directional integrals and LTC fit used
// by trace::OpenPbrBsdf. No numerical integration runs in the shader.
struct OpenResponse {
    diffuse: vec3f,
    glossy: vec3f,
    pdf: f32,
}

struct OpenGgx {
    slopes: vec2f,
    view_factor: f32,
}

struct OpenKernel {
    frame: mat3x3f,
    view: vec3f,
    // Sampling order is coat, base reflection, fuzz, diffuse.
    weights: vec4f,
    base: OpenGgx,
    f0: vec3f,
    edge: vec3f,
    correction: vec3f,
    // Preweighted single and multiple scattering terms of EON.
    diffuse: vec3f,
    diffuse_ms: vec3f,
    roughness: f32,
    coat: OpenGgx,
    coat_color: vec3f,
    coat_scale: vec3f,
    coat_return: vec3f,
    coat_weight: f32,
    coat_roughness: f32,
    coat_ior: f32,
    film: vec4f,
    // LTC inverse stretch, shear and coverage.
    fuzz: vec3f,
    fuzz_axis: vec2f,
    fuzz_color: vec3f,
}
var<private> op: OpenKernel;

// One atlas texel is four packed f32 values. The first axis of every
// table contains 32 entries. The upper endpoint uses the final interval.
fn op_row(offset:u32, x:f32)->vec4f {
    let i=min(u32(x),30u);
    let p=offset+4u*i;
    return mix(read_tangent(p),read_tangent(p+4u),x-f32(i));
}

fn op_slice(offset:u32, rows:u32, x:f32, y:f32)->vec4f {
    if rows==1u {return op_row(offset,x);}
    let i=min(u32(y),30u);
    let p=offset+128u*i;
    return mix(op_row(p,x),op_row(p+128u,x),y-f32(i));
}

// The host interpolates the fixed anisotropic stretch. A constant
// roughness needs only one row. Textures retain the full roughness axis.
fn op_energy(offset:u32, rows:u32, v:vec3f, roughness:f32, anisotropy:f32)->vec4f {
    let x=sqrt(saturate(v.z))*31.;
    let y=saturate(roughness)*31.;
    if anisotropy==0. {return op_slice(offset,rows,x,y);}
    let axis=select(v.x,v.y,anisotropy<0.);
    let heading=4.*saturate(axis*axis/max(dot(v.xy,v.xy),1e-7));
    let i=min(u32(heading),3u);
    let stride=128u*rows;
    let p=offset+stride*i;
    return mix(op_slice(p,rows,x,y),op_slice(p+stride,rows,x,y),heading-f32(i));
}

fn op_frame(n:vec3f, tangent:vec3f)->mat3x3f {
    let cross_axis=cross(n,tangent);
    if dot(cross_axis,cross_axis)>dot(tangent,tangent)*1e-12 {
        let y=normalize(cross_axis);
        return mat3x3f(cross(y,n),y,n);
    }
    // Match glam's orthonormal pair at the tangent pole.
    let s=select(1.,-1.,n.z<0.);
    let a=-1./(s+n.z);
    let b=n.x*n.y*a;
    let x=vec3f(1.+s*n.x*n.x*a,s*b,-s*n.x);
    let y=vec3f(b,s+n.y*n.y*a,-n.y);
    return mat3x3f(x,y,n);
}

fn op_ggx(v:vec3f, roughness:f32, anisotropy:f32)->OpenGgx {
    let aspect=sqrt(1.-0.92*abs(anisotropy));
    let a=roughness*roughness;
    let stretch=max(vec2f(a/aspect,a*aspect),vec2f(0.0004));
    let slopes=select(stretch,stretch.yx,anisotropy<0.);
    return OpenGgx(slopes,0.5*INV_PI*visibility(v,slopes)/(slopes.x*slopes.y));
}

// Visible-normal reflection density and projected GGX without Fresnel.
fn op_ggx_response(b:OpenGgx, h:vec3f, l:vec3f)->vec2f {
    let p=h/vec3f(b.slopes,1.);
    let d=dot(p,p);
    let pdf=b.view_factor/(d*d);
    return vec2f(pdf,pdf*(2.*l.z*visibility(l,b.slopes)));
}

fn op_compensate(f0:vec3f, mass:f32)->vec3f {
    return vec3f(1.)+f0*(max(0.,1.-mass)/max(mass,1e-4));
}

// The same three basis functions describe Fresnel at an individual
// half-vector and its directional integral over the GGX distribution.
fn op_project(b:vec3f)->vec3f {
    return max(op.f0*b.x+op.edge*b.y-op.correction*b.z,vec3f(0.));
}

fn op_transmitted(mu:f32, ior:f32)->f32 {
    return sqrt(max(1e-10,1.-(1.-mu*mu)/(ior*ior)));
}

fn op_ratio(a:f32, b:f32)->f32 {
    return (a-b)/(a+b);
}

// Airy reflectance for one polarization. A distribution of film
// thicknesses blends the coherent response into the incoherent sum.
fn op_airy(a:f32, b:f32, phase:vec3f, coherence:vec3f)->vec3f {
    let oscillation=(2.*a*b)*phase;
    let ab=a*b;
    let t=(1.-a*a)*b;
    let mean=vec3f(a*a+t*t/max(1e-8,1.-ab*ab));
    let numerator=vec3f(a*a+b*b)+oscillation;
    let denominator=vec3f(1.+ab*ab)+oscillation;
    return mix(mean,numerator/max(denominator,vec3f(1e-8)),coherence);
}

fn op_reflectance(cosine:f32)->vec3f {
    let mu=clamp(cosine,1e-5,1.);
    let nc=op.coat_ior;
    let mc=op_transmitted(mu,nc);
    let rs=op_ratio(mu,nc*mc);
    let rp=op_ratio(nc*mu,mc);
    let plain=vec3f(select(0.5*(rs*rs+rp*rp),0.,nc==1.));
    let nf=op.film.w;
    let thickness=op.film.y;
    if op.film.x==0. || thickness==0. || nf==nc || nf==1. {return plain;}
    let mf=op_transmitted(mu,nf);
    let spread=op.coat_roughness*op.coat_roughness*(1.-mf);
    let sigma2=op.film.z*op.film.z+thickness*thickness*(0.0016+spread*spread);
    let wave=vec3f(TURN*nf*mf)/vec3f(610.,550.,460.);
    let phase=cos((2.*thickness)*wave);
    let coherence=exp((-2.*sigma2)*wave*wave);
    let s=op_airy(op_ratio(mu,nf*mf),op_ratio(nf*mf,nc*mc),phase,coherence);
    let p=op_airy(op_ratio(nf*mu,mf),op_ratio(nc*mf,nf*mc),phase,coherence);
    return saturate(mix(plain,0.5*(s+p),op.film.x));
}

fn op_coat_path(mu:f32)->vec3f {
    if all(op.coat_color==vec3f(1.)) {return vec3f(1.);}
    return pow(op.coat_color,vec3f(0.5/op_transmitted(mu,op.coat_ior)));
}

fn op_transmission(mu:f32)->vec3f {
    return mix(vec3f(1.),op.coat_return*op_coat_path(mu),op.coat_weight);
}

// Energy-preserving Oren–Nayar (Portsmouth et al.). Factor out the
// view-dependent half of the multiple scattering term once per vertex.
const OP_C1=0.5-2.*INV_PI/3.;
const OP_C2=2./3.-28.*INV_PI/15.;

fn op_eon_deficit(mu:f32)->f32 {
    let m=saturate(mu);
    let s=sqrt(max(0.,1.-m*m));
    let a=s*(acos(m)-m*s);
    let b=(2./3.)*s*(m*(1.+s+s*s)/(1.+s)-1.);
    return max(0.,OP_C1-(a+b)*INV_PI);
}

fn op_prepare_diffuse(albedo:vec3f, substrate:vec3f, roughness:f32) {
    op.roughness=roughness;
    let a=1./(1.+OP_C1*roughness);
    let scale=substrate*(a*INV_PI);
    op.diffuse=albedo*scale;
    if roughness>0. {
        let mean=a*(1.+OP_C2*roughness);
        let ms=albedo*albedo*mean/(vec3f(1.)-albedo*(1.-mean));
        op.diffuse_ms=ms*scale*(roughness*op_eon_deficit(op.view.z)/(OP_C1-OP_C2));
    }
}

fn op_diffuse(l:vec3f)->vec3f {
    if op.roughness==0. {return op.diffuse*l.z;}
    let s=dot(op.view.xy,l.xy);
    let t=select(1.,max(max(op.view.z,l.z),1e-6),s>0.);
    let single=op.diffuse*max(0.,1.+op.roughness*s/t);
    return (single+op.diffuse_ms*op_eon_deficit(l.z))*l.z;
}

fn op_prepare_fuzz(offset:u32, weight:f32, color:vec4f) {
    op.fuzz=vec3f(0.);
    op.fuzz_color=vec3f(0.);
    if weight==0. {return;}
    let fit=op_slice(offset,32u,saturate(op.view.z)*31.,clamp(color.w,0.01,1.)*31.);
    if fit.x<1e-5 {return;}
    op.fuzz=vec3f(fit.xy,weight*fit.z);
    op.fuzz_color=color.rgb*op.fuzz.z;
    op.fuzz_axis=vec2f(1.,0.);
    if dot(op.view.xy,op.view.xy)>1e-36 {op.fuzz_axis=normalize(op.view.xy);}
}

fn op_fuzz_pdf(l:vec3f)->f32 {
    if op.fuzz.z==0. {return 0.;}
    let xy=l.xy*op.fuzz.x+op.fuzz_axis*(l.z*op.fuzz.y);
    let factor=op.fuzz.x/(dot(xy,xy)+l.z*l.z);
    return l.z*INV_PI*factor*factor;
}

fn op_importance(color:vec3f)->f32 {
    let e=peak(color);
    return select(0.,max(e,0.005),e>0.);
}

// All offsets refer to u32 words in the existing texture atlas.
// Host-side packing computes the angular profile of each clear coat.
fn openpbr_prepare(a:u32, m:Material, n:vec3f, view:vec3f) {
    let params=read_tangent(a); // base weight, EON roughness, specular weight, coat anisotropy
    let tint=read_tangent(a+4u); // specular color and coat darkening
    let dye=read_tangent(a+8u); // coat color and fuzz weight
    let fuzz=read_tangent(a+12u); // fuzz color and roughness
    op.frame=op_frame(n,m.axis.xyz);
    let v=transpose(op.frame)*view;
    op.view=v;
    let c=m.surface.y;
    let metal=m.albedo.w;
    let albedo=m.albedo.rgb*params.x;

    // The base roughness incorporates the two trips through the coat.
    let base_a=m.emission.w*m.emission.w;
    let coat_a=m.surface.z*m.surface.z;
    let rough=sqrt(sqrt(min(1.,base_a*base_a+2.*c*coat_a*coat_a)));
    op.base=op_ggx(v,rough,m.axis.w);
    let moments=op_energy(atlas[a+24u],atlas[a+27u],v,rough,m.axis.w).xyz;
    let r=mix(dielectric(m.surface.x),dielectric(m.surface.x/m.surface.w),c);
    let dielectric_f0=tint.rgb*(r*params.z);
    let dielectric_edge=tint.rgb*((1.-r)*params.z*min(1.,25.*r));
    let at_edge=mix(albedo,vec3f(1.),schlick_edge(1./7.));
    let f0=mix(dielectric_f0,albedo*params.z,metal);
    let scale=op_compensate(f0,moments.x);
    op.f0=f0*scale;
    op.edge=mix(dielectric_edge,(vec3f(1.)-albedo)*params.z,metal)*scale;
    op.correction=at_edge*(vec3f(1.)-tint.rgb)*(metal*params.z)*scale;
    let spec=min(op_project(moments),vec3f(1.));
    let diel=op_compensate(dielectric_f0,moments.x)*(dielectric_f0*moments.x+dielectric_edge*moments.y);
    let substrate=clamp((vec3f(1.)-diel)*(1.-metal),vec3f(0.),vec3f(1.)-spec);
    let diffuse=albedo*substrate;
    op_prepare_diffuse(albedo,substrate,params.y);

    op.coat_weight=c;
    var coat_energy=vec3f(0.);
    var through=vec3f(1.);
    if c>0. {
        op.coat_roughness=m.surface.z;
        op.coat_ior=m.surface.w;
        op.coat_color=dye.rgb;
        op.film=read_tangent(a+16u);
        op.coat=op_ggx(v,op.coat_roughness,params.w);
        let e=op_energy(atlas[a+25u],1u,v,op.coat_roughness,params.w);
        let boost=op_compensate(read_tangent(a+28u).xyz,e.w);
        let reflectance=min(e.xyz*boost,vec3f(1.));
        coat_energy=reflectance*c;
        op.coat_scale=boost*c;
        // Sum the losses from internal returns to the substrate. Color
        // is the two-way normal-incidence transmission through the dye.
        let k=read_tangent(a+20u).xyz;
        let factor=(vec3f(1.)-k)/max(vec3f(1.)-k*(spec+diffuse)*dye.rgb,vec3f(1e-6));
        let dark=mix(vec3f(1.),min(factor,vec3f(1.)),tint.w);
        op.coat_return=(vec3f(1.)-reflectance)*dark*op_coat_path(v.z);
        through=op_transmission(2./3.);
    }

    op_prepare_fuzz(atlas[a+26u],dye.w,fuzz);
    let lower=1.-op.fuzz.z;
    let under=through*lower;
    let weights=vec4f(
        op_importance(coat_energy*lower),
        op_importance(spec*under),
        op_importance(op.fuzz_color),
        op_importance(diffuse*under)
    );
    let sum=dot(weights,vec4f(1.));
    op.weights=vec4f(0.,0.,0.,1.);
    if sum>0. {op.weights=weights/sum;}
}

// Return BSDF times N.L, already split for the additive lighting passes,
// and the complete sampling density in inverse steradians.
fn openpbr_evaluate(direction:vec3f)->OpenResponse {
    let l=transpose(op.frame)*direction;
    if l.z<=0. {return OpenResponse(vec3f(0.),vec3f(0.),0.);}
    let h=normalize(op.view+l);
    let mu=saturate(dot(op.view,h));
    let base=op_ggx_response(op.base,h,l);
    let fifth=schlick_edge(mu);
    // Metallic F82 tint peaks at mu=1/7.
    let edge82=mu*(1.-mu)*fifth*(7./pow(6./7.,6.));
    var glossy=op_project(vec3f(1.,fifth,edge82))*base.y;
    var diffuse=op_diffuse(l);
    var coat_pdf=0.;
    if op.coat_weight>0. {
        let coat=op_ggx_response(op.coat,h,l);
        let through=op_transmission(l.z);
        coat_pdf=coat.x;
        glossy=glossy*through+op.coat_scale*op_reflectance(mu)*coat.y;
        diffuse*=through;
    }
    let fuzz_pdf=op_fuzz_pdf(l);
    let pdf=dot(op.weights,vec4f(coat_pdf,base.x,fuzz_pdf,l.z*INV_PI));
    let lower=1.-op.fuzz.z;
    return OpenResponse(diffuse*lower+op.fuzz_color*fuzz_pdf,glossy*lower,pdf);
}

// u = (lobe selection, azimuth, squared disk radius). A visible GGX
// normal can send a ray below the horizon. Reject without resampling.
fn openpbr_sample(u:vec3f)->vec3f {
    // @guiding if surface_guide.strength>0. && random()<surface_guide.strength {
    // @guiding     return guide_sample(surface_guide,u.x,u.yz);
    // @guiding }
    let angle=TURN*u.y;
    let disk=vec2f(cos(angle),sin(angle))*sqrt(u.z);
    let weights=op.weights;
    var l=vec3f(disk,sqrt(max(0.,1.-u.z)));
    if u.x<weights.x {
        l=reflect(-op.view,visible_normal(op.view,op.coat.slopes,disk));
    } else if u.x<weights.x+weights.y {
        l=reflect(-op.view,visible_normal(op.view,op.base.slopes,disk));
    } else if u.x<weights.x+weights.y+weights.z {
        let xy=disk-op.fuzz_axis*(l.z*op.fuzz.y);
        l=normalize(vec3f(xy,l.z*op.fuzz.x));
    }
    if l.z<=0. {return vec3f(0.);}
    return op.frame*l;
}

// GGX visible-normal sampling and evaluation share a single local frame.
// Compute distribution and pdf from the same projected half-vector so tiny
// slope values on polished surfaces survive f32 rounding.
struct Lobe {
    basis: mat3x3f, view: vec3f, slopes: vec2f, gain: vec3f,
    specular: f32, coat: f32, coat_slope: f32,
}
struct Evaluation { value: vec3f, pdf: f32 }
struct Scatter { direction: vec3f, weight: vec3f, pdf: f32 }
// @guiding var<private> surface_guide:GuideProposal;

// A low-density scatter spreads a ray over a wide solid angle. Resolving
// a narrow specular peak afterwards has high variance. Use a minimum GGX
// slope on this suffix of the path, following Cycles' Filter Glossy model.
// This trades caustic detail for convergence. Primary rays stay sharp.
fn filter_slope(min_pdf:f32)->f32 {
    let threshold=globals.studio.w;
    if min_pdf>=threshold {return 0.;}
    return 0.5*sqrt(1.-min_pdf/threshold);
}

fn lobe(m:Material,n:vec3f,view:vec3f,f0:vec3f,min_slope:f32)->Lobe {
    let axis = select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(n.y)>0.9);
    var x = normalize(cross(axis,n));
    let y = cross(n,m.axis.xyz);
    if m.axis.w!=0. && dot(y,y)>dot(m.axis.xyz,m.axis.xyz)*1e-12 {
        x = cross(normalize(y),n);
    }
    let basis = mat3x3f(x,cross(n,x),n);
    let aspect = sqrt(1.-0.92*abs(m.axis.w));
    // Local half-vectors preserve the narrow GGX peak of polished glass.
    // Clamp only the slopes, after applying the anisotropic stretch.
    let alpha = m.emission.w*m.emission.w;
    let stretch = max(vec2f(alpha/aspect,alpha*aspect),vec2f(max(0.0001,min_slope)));
    let slopes = select(stretch,stretch.yx,m.axis.w<0.);
    let specular = clamp(max(m.albedo.w,peak(f0)),0.2,1.);
    let coat = m.surface.y*0.25;
    let gain = metal_gain(m, dot(n,view), sqrt(max(alpha,min_slope)));
    return Lobe(basis,transpose(basis)*view,slopes,gain,specular,coat,max(min_slope,slope(m.surface.z)));
}

fn stretched_length(dir:vec3f,alpha:vec2f)->f32 {
    let v=dir.xy * alpha;
    return sqrt(dot(v,v)+dir.z*dir.z);
}

fn visibility(dir:vec3f,alpha:vec2f)->f32 {
    return 1./(dir.z+stretched_length(dir,alpha));
}

fn distribution(h:vec3f,alpha:vec2f)->f32 {
    let p=h.xy/alpha;
    let d=dot(p,p)+h.z*h.z;
    return INV_PI/(alpha.x*alpha.y*d*d);
}

// The BRDF uses correlated masking and shadowing. Sampling a visible
// normal only conditions on the view, so its PDF uses one-sided G1.
fn reflection_kernel(h:vec3f,v:vec3f,l:vec3f,alpha:vec2f)->vec2f {
    let d=distribution(h,alpha);
    let pv=stretched_length(v,alpha);
    let pl=stretched_length(l,alpha);
    return vec2f(d*joint_visibility(v.z,l.z,pv,pl),0.5*d/(v.z+pv));
}

fn evaluate(m:Material,b:Lobe,l:vec3f)->Evaluation {
    let v=b.view;
    if v.z<=0. || l.z<=0. {return Evaluation(vec3f(0.),0.);}
    let h=normalize(l+v);
    let vh=saturate(dot(v,h));
    // The rough dielectric component uses exact Fresnel for both methods.
    if m.medium.w>0. {
        let plain=boundary(vh,m.medium.w);
        // @film if film_active(base_film) {
        // @film     let response=coated_boundary(vh,m.medium.w,plain);
        // @film     let kernel=0.5*distribution(h,b.slopes)*visibility(v,b.slopes);
        // @film     return Evaluation(response.rgb*(2.*kernel*visibility(l,b.slopes)),response.w*kernel);
        // @film }
        let pdf=0.5*plain*distribution(h,b.slopes)*visibility(v,b.slopes);
        return Evaluation(vec3f(2.*pdf*visibility(l,b.slopes)),pdf);
    }
    let reflection=boundary(vh,1./m.surface.x);
    let metal=mix(m.albedo.rgb,vec3f(1.),schlick_edge(vh))*b.gain;
    var fresnel=mix(vec3f(reflection),metal,m.albedo.w);
    var diffuse=(1.-reflection)*m.albedo.rgb*((1.-m.albedo.w)*INV_PI);
    // @film let response=film_response(m,base_film,vh,fresnel,diffuse,INV_PI);
    // @film fresnel=response.fresnel;
    // @film diffuse=response.diffuse;
    if m.medium.x>0. {
        let grazing=m.emission.w*vh*vh;
        let back=(1.+(grazing-1.)*schlick_edge(v.z))*(1.+(grazing-1.)*schlick_edge(l.z));
        let factor=1.25*(back*(1./max(l.z+v.z,1e-6)-0.5)+0.5);
        diffuse *= mix(1.,factor,m.medium.x);
    }
    let base=reflection_kernel(h,v,l,b.slopes);
    var value=diffuse+fresnel*base.x;
    var pdf=mix(l.z*INV_PI,base.y,b.specular);
    if b.coat>0. {
        let coat=reflection_kernel(h,v,l,vec2f(b.coat_slope));
        let weight=m.surface.y*boundary(vh,1./m.surface.w);
        value=mix(value,vec3f(coat.x),weight);
        // @capture diffuse*=1.-weight;
        pdf=mix(pdf,coat.y,b.coat);
    }
    // A first surface shares direct samples and the chosen continuation
    // between the diffuse and glossy passes by their actual RGB response.
    // @capture if aov_family==0u && aov_indirect==0u {
    // @capture     aov_gloss=clamp((value-diffuse)/max(value,vec3f(1e-30)),vec3f(0.),vec3f(1.));
    // @capture }
    return Evaluation(value,pdf);
}

// Warp a projected disk onto the visible GGX hemisphere.
fn visible_normal(view: vec3f, alpha: vec2f, disk: vec2f) -> vec3f {
    let stretch = vec3f(alpha,1.);
    let v = normalize(view * stretch);
    var tangent = vec3f(1.,0.,0.);
    if v.z < 0.99999 { tangent = normalize(vec3f(-v.y,v.x,0.)); }
    let y = mix(sqrt(max(1.-disk.x*disk.x,0.)),disk.y,0.5+0.5*v.z);
    let z = sqrt(max(1.-disk.x*disk.x-y*y,0.));
    let h = tangent*disk.x + cross(v,tangent)*y + v*z;
    return normalize(vec3f(h.xy,max(0.,h.z))*stretch);
}

fn scatter(m:Material,b:Lobe)->Scatter {
    // Draw an independent component choice. Each branch then consumes
    // three variates and evaluates the full BSDF, including the coat.
    // @guiding if surface_guide.strength>0. && random()<surface_guide.strength {
    // @guiding     let jitter=vec2f(random(),random());
    // @guiding     let dir=guide_sample(surface_guide,random(),jitter);
    // @guiding     let l=transpose(b.basis)*dir;
    // @guiding     let e=evaluate(m,b,l);
    // @guiding     return Scatter(dir,e.value*(l.z/max(e.pdf,1e-20)),e.pdf);
    // @guiding }
    let disk=sample_disk();
    let choice=random();
    var l=vec3f(disk,sqrt(max(0.,1.-dot(disk,disk))));
    if choice<b.coat+(1.-b.coat)*b.specular {
        let alpha=select(b.slopes,vec2f(b.coat_slope),choice<b.coat);
        l=reflect(-b.view,visible_normal(b.view,alpha,disk));
    }
    let e=evaluate(m,b,l);
    let dir=normalize(b.basis*l);
    return Scatter(dir,e.value*(l.z/max(e.pdf,1e-20)),e.pdf);
}

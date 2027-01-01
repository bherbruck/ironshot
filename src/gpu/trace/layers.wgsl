// OpenPBR returns projected diffuse and glossy responses and the density
// of their full mixture. Keep the same split for a direct light and for
// every later contribution along the sampled continuation.
fn layered_response(l:vec3f)->Evaluation {
    let e=openpbr_evaluate(l);
    let value=e.diffuse+e.glossy;
    // @capture if aov_family==0u && aov_indirect==0u {
    // @capture     aov_gloss=saturate(e.glossy/max(value,vec3f(1e-30)));
    // @capture }
    return Evaluation(value,e.pdf);
}

fn layered_transfer(s:Surface,l:vec3f,t:f32,pdf:f32,skip:u32)->vec3f {
    if dot(l,s.geo)<=0. {return vec3f(0.);}
    let shadow=Ray(s.origin,l);
    if trace_except(shadow,0.,t,true,skip).index!=MISS {return vec3f(0.);}
    let e=layered_response(l);
    var value=e.value*exp(-s.extinction*t);
    // @grid value*=grid_shadow(shadow,t,true);
    if pdf==0. {return value;}
    // @guiding if surface_guide.strength>0. {return value*(mis(pdf,guide_pdf(surface_guide,l,e.pdf))/pdf);}
    return value*(mis(pdf,e.pdf)/pdf);
}

fn layered_scatter()->Scatter {
    let angle=random();
    let radius2=random();
    let l=openpbr_sample(vec3f(random(),angle,radius2));
    if dot(l,l)==0. {return Scatter();}
    let e=layered_response(l);
    if !(e.pdf>0.) {return Scatter();}
    return Scatter(l,e.value/e.pdf,e.pdf);
}

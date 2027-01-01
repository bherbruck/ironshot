// A receiver starts a chain at zero. Only an unbroken trip through a
// refractor can reconnect to a finite emitter represented by the map.
fn photon_covered(chain:u32,media_count:u32)->bool {
    return chain!=MISS && chain>=2u && media_count==0u;
}

fn gather_photons(info:vec4u,object:u32,p:vec3f,geo:vec3f,n:vec3f,m:Material,b:Lobe)->vec3f {
    let radius=bitcast<f32>(info.x);
    let r2=radius*radius;
    let normalization=2.*INV_PI/r2;
    var sum=vec3f(0.);
    // @capture let saved_gloss=aov_gloss;
    // @capture let saved_indirect=aov_indirect;

    // The cell width is the kernel diameter, so its support intersects
    // at most two cells on each axis. Distinct cells can hash to one list.
    let lower=photon_cell(p-vec3f(radius),radius);
    for (var i=0u;i<8u;i++) {
        let cell=lower+vec3i(i32(i&1u),i32((i>>1u)&1u),i32(i>>2u));
        let bucket=photon_bucket(cell,info.y);
        var id=photon(1u+bucket).x;
        for (var steps=0u;id!=0u && id<=info.w && steps<info.w;steps++) {
            let base=2u+info.y+4u*(id-1u);
            let position=photon(base);
            let normal_link=photon(base+1u);
            id=normal_link.w;
            if position.w!=object {continue;}
            let q=bitcast<vec3f>(position.xyz);
            let delta=q-p;
            let d2=dot(delta,delta);
            if d2>=r2 || abs(dot(delta,geo))>0.1*radius ||
               dot(bitcast<vec3f>(normal_link.xyz),geo)<0.8 ||
               any(photon_cell(q,radius)!=cell) {continue;}

            // The photon density already contains the receiver cosine.
            // Layered response includes it, whereas evaluate returns BRDF.
            let incident=photon(base+2u);
            let incoming=bitcast<vec3f>(incident.xyz);
            let cosine=dot(n,incoming);
            if cosine<=0. {continue;}
            var response=vec3f(0.);
            // @openpbr if m.medium.x==-2. {
            // @openpbr     response=layered_response(incoming).value/cosine;
            // @openpbr } else {
            response=evaluate(m,b,transpose(b.basis)*incoming).value;
            // @openpbr }
            let flux=bitcast<vec3f>(photon(base+3u).xyz);
            let value=flux*response*(1.-d2/r2);
            sum+=value;
            // Evaluate the first-hit glossy share above, then record
            // the refracted contribution as indirect even on this hit.
            // @capture aov_indirect=1u;
            // @capture aov_light(incident.w,value*normalization);
            // @capture aov_indirect=saved_indirect;
        }
    }
    // @capture aov_gloss=saved_gloss;
    return sum*normalization;
}

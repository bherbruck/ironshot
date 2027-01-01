// A single, read-only cross-bilateral resolve. Transfer light between
// compatible pairs using symmetric weights. Rejected taps retain their
// weight at the center, so borders and thin regions do not gain energy.
// The normalized separable binomial kernel is [1,4,6,4,1] / 16.
fn spatial_tap(d:i32)->f32 {
    return select(select(1.,4.,abs(d)==1),6.,d==0);
}

@fragment fn denoise(@builtin(position) pos:vec4f)->Fragment {
    let size=globals.image.xy;
    let p=vec2i(pos.xy);
    let index=u32(p.y)*size.x+u32(p.x);
    let center=colors[index];
    let object=keys_in[index].x;
    let samples=f32(globals.image.z+globals.image.w);
    let transparent=globals.background.w==0.;
    let plane=size.x*size.y;
    var covered=samples;
    if transparent {covered=bitcast<f32>(keys_in[index+plane].x);}
    // Preserve camera misses, including zero-alpha additive emission.
    if object==0u || covered==0. {return resolve_color(index,center);}

    // Range gates narrow as the estimator stabilizes. Fade the whole
    // correction as well, so a long progressive render converges to raw.
    let bandwidth=inverseSqrt(1.+(samples-1.)/16.);
    let strength=128./(127.+samples);
    let pixel=2.*length(globals.up.xyz)/f32(size.y);
    let clip_range=globals.up.w-globals.right.w;
    var transfer=vec3f(0.);
    for (var y=-2;y<=2;y++) {
        for (var x=-2;x<=2;x++) {
            if x==0 && y==0 {continue;}
            let q=p+vec2i(x,y);
            if any(q<vec2i(0)) || any(q>=vec2i(size)) {continue;}
            let j=u32(q.y)*size.x+u32(q.x);
            if keys_in[j].x!=object {continue;}
            // Only mix sums with identical normalization. Never spread
            // straight RGB across cutouts or the partially covered fringe.
            if transparent && bitcast<f32>(keys_in[j+plane].x)!=covered {continue;}
            let neighbor=colors[j];
            let difference=neighbor.rgb-center.rgb;
            // A compact range kernel protects sharp reflected details,
            // including two very different HDR values behind one glass ID.
            let contrast=peak(abs(difference));
            let scale=0.04*covered+1.25*sqrt(peak(center.rgb)*peak(neighbor.rgb));
            let limit=bandwidth*scale;
            if contrast>=limit {continue;}
            let ratio=contrast/limit;
            let range_weight=1.-ratio*ratio;

            // Express NDC depth change in projected pixel footprints,
            // accounting for inverse depth in perspective projections.
            let z=0.5*(center.w+neighbor.w);
            let distance_scale=select(1.,globals.up.w-z*clip_range,globals.eye.w>0.);
            let step_z=max(5e-7,pixel*distance_scale/clip_range);
            let slope=(center.w-neighbor.w)/step_z;
            let depth_weight=1./(1.+slope*slope/(4.*f32(x*x+y*y)));
            let spatial=spatial_tap(x)*spatial_tap(y);
            transfer+=difference*(spatial*depth_weight*range_weight*range_weight);
        }
    }
    let filtered=center.rgb+transfer*(strength/256.);
    return resolve_color(index,vec4f(filtered,center.w));
}

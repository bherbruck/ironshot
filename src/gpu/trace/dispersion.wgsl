// The host specializes this constant per pipeline. The normal RGB
// pipeline makes no wavelength draws and traces one path per sample.
override DISPERSION:bool = false;

struct BandResult {
    color:vec3f,
    dispersed:bool,
}

// Match the three normalized triangular sensor bands of the CPU tracer.
// A separately scrambled Sobol stream leaves the path dimensions untouched.
// 0xb92dbf53 is the wrapped product of the CPU spectrum tag and stream key.
fn sensor_delta(band:u32)->f32 {
    let u=draw(scramble(pixel_seed^0xb92dbf53u),77u);
    let x=2.*u-1.;
    let offset=sign(x)*(1.-sqrt(1.-abs(x)));
    let nm=625.-80.*f32(band)+80.*offset;
    let um=0.001*nm;
    return 1./(um*um)-1./(0.5876*0.5876);
}

// The uploaded medium stores Cauchy B in square micrometers. Keep the
// wavelength fixed when transitioning between nested solids.
fn index_at(m:Material,delta:f32)->f32 {
    if !DISPERSION {return m.surface.x;}
    return max(1.,m.surface.x+m.medium.w*delta);
}

fn path(start:Ray,first:Hit)->vec3f {
    let cursor=dimension;
    var rgb=vec3f(0.);
    for (var band=0u;band<3u;band++) {
        // Reuse the same camera ray, first intersection and random choices.
        // Replay green and blue only if red found a dispersive interface.
        dimension=cursor;
        if ALPHA {ray_number=1u;}
        // @capture aov_sensor(band);
        var sample=BandResult();
        // @grid grid_probability=0.;
        // @grid for (var part=0u;part<2u;part++) {
        // @grid     grid_forced=part==1u;
        // @grid     if grid_forced && grid_probability<=0. {break;}
        // @grid     grid_terminal=false;
        let branch=trace_band(start,first,band);
        sample.color+=branch.color;
        sample.dispersed=sample.dispersed || branch.dispersed;
        // @grid }
        if !DISPERSION || !sample.dispersed {return sample.color;}
        rgb[band]=sample.color[band];
    }
    return rgb;
}

// Address each path by pixel and sample index. Dispatch boundaries do not
// alter the stream, so N passes of one path reproduce a single N-path pass.
fn scramble(x: u32) -> u32 {
    var k = (x ^ (x >> 16u)) * 0x7feb352du;
    k = (k ^ (k >> 15u)) * 0x846ca68bu;
    return k ^ (k >> 16u);
}

var<private> state: u32;
fn random() -> f32 {
    state += 0x9e3779b9u;
    return (f32(scramble(state) >> 9u) + 0.5) * (1.0 / 8388608.);
}

fn sample_disk() -> vec2f {
    let a = TURN * random();
    return vec2f(cos(a),sin(a)) * sqrt(random());
}

fn peak(v: vec3f) -> f32 { return max(v.x,max(v.y,v.z)); }

fn environment(d: vec3f) -> vec3f {
    var sky = globals.ambient.rgb + panorama(d);
    if globals.studio.x > 0. {
        var angle = 0.;
        if d.x != 0. || d.z != 0. { angle = atan2(d.x,d.z); }
        let az = (fract((angle - globals.studio.y)/TURN+0.5)-0.5)*TURN;
        sky += globals.studio.x * studio_room(az,asin(clamp(d.y,-1.,1.)),0.);
    }
    return sky;
}

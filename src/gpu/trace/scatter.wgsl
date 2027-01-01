// Address each path by pixel and sample index. Dispatch boundaries do not
// alter the stream, so N passes of one path reproduce a single N-path pass.
fn scramble(x: u32) -> u32 {
    var k = (x ^ (x >> 16u)) * 0x7feb352du;
    k = (k ^ (k >> 15u)) * 0x846ca68bu;
    return k ^ (k >> 16u);
}

// The first 1024 paths share the CPU tracer's digital net and nested
// scramble. Hash dimensions beyond the table instead of cycling its rows.
@group(0) @binding(12) var sobol: texture_2d<u32>;
var<private> pixel_seed: u32;
var<private> path_index: u32;
var<private> dimension: u32;
fn draw(stream:u32, axis:u32) -> f32 {
    let cell = vec2u(axis, path_index);
    let key = stream + axis;
    var bits = 0u;
    if all(cell < textureDimensions(sobol)) {
        let seed = scramble(key);
        var x = textureLoad(sobol, vec2i(cell), 0).x;
        x ^= x * 0x3d20adeau;
        x = (x + seed) * ((seed >> 16u) | 1u);
        x ^= x * 0x05526c56u;
        x ^= x * 0x53a22864u;
        bits = reverseBits(x);
    } else {
        bits = scramble(key + path_index * 0x9e3779b9u);
    }
    return (f32(bits >> 9u) + 0.5) * (1.0 / 8388608.);
}

fn random() -> f32 {
    let value = draw(pixel_seed, dimension);
    dimension++;
    return value;
}

fn sample_disk() -> vec2f {
    let a = TURN * random();
    return vec2f(cos(a),sin(a)) * sqrt(random());
}

fn peak(v: vec3f) -> f32 { return max(v.x,max(v.y,v.z)); }

fn environment(d: vec3f) -> vec3f {
    var sky = globals.ambient.rgb;
    if globals.studio.x > 0. {
        var angle = 0.;
        if d.x != 0. || d.z != 0. { angle = atan2(d.x,d.z); }
        let az = (fract((angle - globals.studio.y)/TURN+0.5)-0.5)*TURN;
        sky += globals.studio.x * studio_room(az,asin(clamp(d.y,-1.,1.)),0.);
    }
    return sky;
}

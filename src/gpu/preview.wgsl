// Packed on the host by pipeline.rs. All matrices use column vectors.
struct Globals {
    vp: mat4x4f,
    eye: vec4f,
    ambient: vec4f,
    studio: vec4f,
    background: vec4f,
    counts: vec4u,
}
struct Light { direction: vec4f, radiance: vec4f, u: vec4f, v: vec4f }
struct Material { albedo: vec4f, emission: vec4f, surface: vec4f }
struct Object {
    model: mat4x4f,
    normal: mat4x4f,
    material: Material,
    keys: vec4u,
}
@group(0) @binding(0) var<uniform> globals: Globals;
@group(0) @binding(1) var<storage,read> objects: array<Object>;
@group(0) @binding(2) var<storage,read> lights: array<Light>;
@group(0) @binding(3) var<storage,read> atlas: array<u32>;

struct Vertex {
    @builtin(position) clip: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) @interpolate(flat) index: u32,
    @location(3) @interpolate(flat) face: u32,
    @location(4) uv: vec2f,
    @location(5) tangent: vec4f,
}
@vertex
fn vertex(@location(0) pos: vec3f, @location(1) normal: vec3f,
          @location(2) face: u32, @builtin(instance_index) i: u32,
          @builtin(vertex_index) vertex_id: u32) -> Vertex {
    let p = objects[i].model * vec4f(pos, 1.);
    let n = objects[i].normal * vec4f(normal, 0.);
    var uv = vec2f(0.);
    var tangent = vec4f(0.);
    let stream = objects[i].keys.z;
    if stream != 0u {
        let stride = atlas[stream];
        let addr = stream + 1u + stride * vertex_id;
        uv = pair(addr);
        if stride == 6u {
            let t = read_tangent(addr + 2u);
            let m = objects[i].model;
            let basis = mat3x3f(m[0].xyz, m[1].xyz, m[2].xyz);
            tangent = vec4f(basis * t.xyz, t.w * sign(determinant(basis)));
        }
    }
    return Vertex(globals.vp * p, p.xyz, n.xyz, i, face, uv, tangent);
}

fn surface_normal(n: vec3f, v: Vertex, dx: vec3f, dy: vec3f, du: vec2f, dv: vec2f,
                  map: u32, scale: f32) -> vec3f {
    var t = v.tangent.xyz;
    var b = cross(n,t) * sign(v.tangent.w);
    if atlas[objects[v.index].keys.z] == 2u {
        // Solve the tangent basis using the same UV gradients as the triangle,
        // preserving mirrored islands and falling back for degenerate UVs.
        let s = sign(du.x * dv.y - du.y * dv.x);
        t = (dx * dv.y - dy * du.y) * s;
        b = (dy * du.x - dx * dv.x) * s;
    }
    t -= n * dot(n,t);
    if dot(t,t) == 0. { return n; }
    t = normalize(t);
    let axis = cross(n,t);
    let side = select(-1., 1., dot(axis,b) >= 0.);
    let local = sample_map(map,v.uv,false) * 2. - vec3f(1.);
    let world = (t * local.x + axis * side * local.y) * scale + n * local.z;
    if dot(world,world) == 0. { return n; }
    return normalize(world);
}

struct Fragment {
    @location(0) color: vec4f,
    @location(1) linear: vec4f,
    @location(2) keys: vec2u,
}
override ALPHA:bool=false;
@fragment
fn fragment(v: Vertex) -> Fragment {
    let obj = objects[v.index];
    let view = normalize(globals.eye.xyz - v.world * globals.eye.w);
    let dx = dpdx(v.world);
    let dy = dpdy(v.world);
    let du = dpdx(v.uv);
    let dv = dpdy(v.uv);
    var geom = normalize(cross(dx,dy));
    if dot(geom,view) < 0. { geom = -geom; }
    var n = normalize(v.normal);
    if dot(n,geom) < 0. { n = -n; }
    if dot(v.normal,v.normal) == 0. || dot(n,view) <= 0. { n = geom; }
    var m = obj.material;
    var transmission = bitcast<f32>(obj.keys.w);
    var texture_alpha=1.;
    let maps = obj.keys.y;
    if maps != 0u {
        let base=sample_rgba(atlas[maps],v.uv,true);
        let albedo=base.rgb;
        texture_alpha=base.a;
        let mr = sample_map(atlas[maps+1u], v.uv, false);
        let emission = sample_map(atlas[maps+2u], v.uv, true);
        m.albedo *= vec4f(albedo, mr.b);
        m.emission *= vec4f(emission, mr.g);
        transmission *= sample_map(atlas[maps+3u], v.uv, false).r;
        let normal_map = atlas[maps+4u];
        if normal_map != 0u {
            n = surface_normal(n, v, dx, dy, du, dv, normal_map, bitcast<f32>(atlas[maps+5u]));
        }
    }
    if ALPHA {
        let opacity=coverage(obj.normal[3].xy,texture_alpha);
        if opacity<=0. {discard;}
        let rgb=shade(m,n,view,transmission,v.world);
        return Fragment(vec4f(0.),vec4f(rgb,opacity),vec2u(obj.keys.x,v.face));
    }
    let rgb = shade(m,n,view,transmission,v.world);
    return Fragment(vec4f(grade(rgb),1.), vec4f(rgb,1.), vec2u(obj.keys.x, v.face));
}

// Fixed-function blending produces premultiplied scene-linear color.
// Convert to straight RGB and apply exposure and tone mapping just once.
@group(0) @binding(4) var layers:texture_2d<f32>;
@vertex fn fullscreen(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    let uv=vec2f(f32((i<<1u)&2u),f32(i&2u));
    return vec4f(uv*2.-vec2f(1.),0.,1.);
}
struct Display { @location(0) color:vec4f, @location(1) linear:vec4f }
@fragment fn composite(@builtin(position) p:vec4f)->Display {
    let value=textureLoad(layers,vec2i(p.xy),0);
    if value.a==0. {return Display(vec4f(0.),vec4f(0.));}
    let rgb=value.rgb/value.a;
    return Display(vec4f(grade(rgb),value.a),vec4f(rgb,value.a));
}

@group(0) @binding(9) var<storage,read> atlas: array<u32>;
@group(0) @binding(10) var<storage,read> dome: array<u32>;

fn panorama(d:vec3f)->vec3f {
    let p = globals.panorama;
    if p.w == 0. { return vec3f(0.); }
    var angle = 0.;
    if d.x != 0. || d.z != 0. { angle = atan2(d.x,d.z); }
    let x = u32(fract(0.5+(p.z-angle)/TURN)*p.x) % u32(p.x);
    let y = min(u32(atan2(length(d.xz),d.y)*INV_PI*p.y),u32(p.y)-1u);
    let rgbe = dome[y*u32(p.x)+x];
    return unpack4x8unorm(rgbe).rgb * (p.w * exp2(f32(rgbe>>24u)-128.));
}

fn ambient_map(m: Material, n: vec3f, v: vec3f, f0: vec3f) -> vec3f {
    let mirror = panorama(reflect(-v,n));
    let mean = globals.mean.rgb;
    let edge = schlick_edge(dot(n,v));
    let f = mix(f0,vec3f(1.),edge*(1.-m.emission.w));
    let diff = m.albedo.rgb*(vec3f(1.)-f)*(1.-m.albedo.w);
    let color = diff*mean + f*mix(mirror,mean,slope(m.emission.w));
    return mix(color,mix(mirror,mean,slope(m.surface.z)),coat_weight(m,edge));
}

fn pair(offset:u32)->vec2f {
    return bitcast<vec2f>(vec2u(atlas[offset],atlas[offset+1u]));
}
fn read_tangent(offset:u32)->vec4f { return vec4f(pair(offset),pair(offset+2u)); }

fn coordinate(t:f32,mode:u32)->f32 {
    if mode==1u { return 1.-abs(2.*fract(0.5*t)-1.); }
    return select(fract(t),saturate(t),mode==2u);
}

fn index(i:i32,size:u32,mode:u32)->u32 {
    if mode==0u { return u32(i+i32(size))%size; }
    return u32(clamp(i,0,i32(size)-1));
}

fn texel(i:u32,srgb:bool)->vec3f {
    let rgb=unpack4x8unorm(atlas[i]).rgb;
    if !srgb { return rgb; }
    return select(pow((rgb+vec3f(0.055))/1.055,vec3f(2.4)),rgb/12.92,rgb<=vec3f(0.04045));
}

// Each map has its own affine transform, wrap modes and filter. Interpolate
// after sRGB decoding. Scalar maps and tangent normals are already linear.
fn sample_map(offset:u32, uv:vec2f, srgb:bool)->vec3f {
    if offset==0u { return vec3f(1.); }
    let base=atlas[offset];
    let w=atlas[offset+1u];
    let h=atlas[offset+2u];
    let flags=atlas[offset+3u];
    let u=flags & 3u;
    let v=(flags >> 2u) & 3u;
    let p=pair(offset+4u)*uv.x + pair(offset+6u)*uv.y + pair(offset+8u);
    let q=vec2f(coordinate(p.x,u),coordinate(p.y,v))*vec2f(f32(w),f32(h))-vec2f(0.5);
    let a=vec2i(floor(q));
    let t=fract(q);
    let x0=index(a.x,w,u);
    let x1=index(a.x+1,w,u);
    let y0=base+w*index(a.y,h,v);
    let y1=base+w*index(a.y+1,h,v);
    if (flags & 16u)!=0u {
        return texel(select(y0,y1,t.y>=0.5)+select(x0,x1,t.x>=0.5),srgb);
    }
    return mix(mix(texel(y0+x0,srgb),texel(y0+x1,srgb),t.x),
               mix(texel(y1+x0,srgb),texel(y1+x1,srgb),t.x),t.y);
}

fn mapped_normal(tri:Triangle, obj:Object, weights:vec3f, uv:vec2f, n:vec3f)->vec3f {
    let a=tri.attributes;
    var t:vec3f;
    var b:vec3f;
    if obj.keys.w!=0u {
        let tangent=read_tangent(a+6u)*weights.x + read_tangent(a+10u)*weights.y + read_tangent(a+14u)*weights.z;
        t=tangent.xyz;
        b=cross(n,t)*sign(tangent.w);
    } else {
        let ab=pair(a+2u)-pair(a);
        let ac=pair(a+4u)-pair(a);
        let s=sign(ab.x*ac.y-ac.x*ab.y);
        t=(tri.e*ac.y-tri.f*ab.y)*s;
        b=(tri.f*ab.x-tri.e*ac.x)*s;
    }
    t -= n*dot(t,n);
    if dot(t,t)==0. {return n;}
    t=normalize(t);
    let axis=cross(n,t);
    let normal=sample_map(obj.keys.y,uv,false)*2.-vec3f(1.);
    let side=select(-1.,1.,dot(axis,b)>=0.);
    let world=(t*normal.x + axis*side*normal.y)*bitcast<f32>(obj.keys.z)+n*normal.z;
    if dot(world,world)==0. {return n;}
    return normalize(world);
}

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

fn texel(i:u32,srgb:bool)->vec4f {
    let value=unpack4x8unorm(atlas[i]);
    if !srgb { return value; }
    let rgb=value.rgb;
    return vec4f(select(pow((rgb+vec3f(0.055))/1.055,vec3f(2.4)),rgb/12.92,rgb<=vec3f(0.04045)),value.a);
}

// Each map has its own affine transform, wrap modes and filter. Interpolate
// after sRGB decoding. Scalar maps and tangent normals are already linear.
fn sample_rgba(offset:u32, uv:vec2f, srgb:bool)->vec4f {
    if offset==0u { return vec4f(1.); }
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

fn sample_map(offset:u32, uv:vec2f, srgb:bool)->vec3f {
    return sample_rgba(offset,uv,srgb).rgb;
}

// KHR_materials_iridescence. Missing maps sample as one, selecting the
// uniform factor and upper endpoint. Each data map has its own transform.
fn sample_film_maps(params:vec4f, maps:vec2u, uv:vec2f)->vec3f {
    if params.x<=0. || params.y<=1. { return vec3f(0.); }
    let strength = params.x * sample_map(maps.x,uv,false).r;
    let g = sample_map(maps.y,uv,false).g;
    return vec3f(strength, params.y, params.z*(1.-g)+params.w*g);
}

fn sample_film(offset:u32, uv:vec2f)->vec3f {
    if offset==0u { return vec3f(0.); }
    let maps = vec2u(atlas[offset+4u],atlas[offset+5u]);
    return sample_film_maps(read_tangent(offset),maps,uv);
}

// Encoded by gpu::coverage. Alpha is linear even in an sRGB texture.
fn coverage(params:vec2f, alpha:f32)->f32 {
    let a=params.x*alpha;
    return select(a,select(0.,1.,a>=params.y),params.y>=0.);
}

// Endpoints in units of 2^-23 match the discrete random-number source.
// Row weights include solid angle. Columns are conditional on the row.
@group(0) @binding(11) var cdf: texture_2d<u32>;
const TICKETS=8388608.;

fn endpoint(i:u32)->u32 {
    let width=textureDimensions(cdf).x;
    return textureLoad(cdf,vec2i(i32(i%width),i32(i/width)),0).x;
}

fn select_bin(start:u32,count:u32)->u32 {
    let ticket=u32(random()*TICKETS);
    var lo=0u;
    var hi=count;
    while lo<hi {
        let mid=(lo+hi)/2u;
        if endpoint(start+mid)<=ticket {lo=mid+1u;}
        else {hi=mid;}
    }
    return min(lo,count-1u);
}

fn mass(start:u32,bin:u32)->f32 {
    var lower=0u;
    if bin!=0u {lower=endpoint(start+bin-1u);}
    return f32(endpoint(start+bin)-lower)/TICKETS;
}

// Half the cosine span of the row. The product form avoids cancellation
// in the first and last rows of a high resolution environment.
fn latitude_span(y:u32,h:u32)->f32 {
    let step_angle=0.5*TURN/f32(h);
    let row=min(y,h-1u-y);
    return sin((f32(row)+0.5)*step_angle)*sin(0.5*step_angle);
}

fn light_pdf(cell:vec2u)->f32 {
    let size=vec2u(globals.panorama.xy);
    let solid_angle=2.*latitude_span(cell.y,size.y)*TURN/f32(size.x);
    return mass(0u,cell.y)*mass(size.y+cell.y*size.x,cell.x)/solid_angle;
}

// Sample uniformly in longitude and cos(theta) within the selected texel.
fn sample_direction(cell:vec2u)->vec3f {
    let p=globals.panorama;
    let h=u32(p.y);
    let row=min(cell.y,h-1u-cell.y);
    let latitude=sin(f32(row)*0.25*TURN/p.y);
    let t=saturate(latitude*latitude+random()*latitude_span(cell.y,h));
    let cos_theta=select(1.-2.*t,2.*t-1.,cell.y>row);
    let radius=2.*sqrt(t*(1.-t));
    let angle=p.z+TURN*(0.5-(f32(cell.x)+random())/p.x);
    return vec3f(radius*sin(angle),cos_theta,radius*cos(angle));
}

fn dome_direct(origin:vec3f,geo:vec3f,m:Material,b:Lobe)->vec3f {
    if globals.sampling.x==0u {return vec3f(0.);}
    let size=vec2u(globals.panorama.xy);
    let y=select_bin(0u,size.y);
    let x=select_bin(size.y+y*size.x,size.x);
    let cell=vec2u(x,y);
    let dir=sample_direction(cell);
    let local=transpose(b.basis)*dir;
    if local.z<=0. || dot(dir,geo)<=0. {return vec3f(0.);}
    let radiance=dome_value(cell);
    if peak(radiance)<=0. {return vec3f(0.);}
    if intersect(Ray(origin,dir),0.,FAR,true).index!=MISS {return vec3f(0.);}
    let e=evaluate(m,b,local);
    let pdf=light_pdf(cell);
    return e.value*radiance*(local.z*mis(pdf,e.pdf)/pdf);
}

// Only the HDR image competes with the direct dome sample. Ambient fill
// and procedural studio lights remain independent. A zero continuation
// density denotes a delta, a transmission, or a volume-scattering event.
fn dome_escape(d:vec3f,pdf:f32)->vec3f {
    let p=globals.panorama;
    if p.w==0. {return vec3f(0.);}
    var angle=0.;
    if d.x!=0. || d.z!=0. {angle=atan2(d.x,d.z);}
    let x=u32(fract(0.5+(p.z-angle)/TURN)*p.x)%u32(p.x);
    let y=min(u32(atan2(length(d.xz),d.y)*INV_PI*p.y),u32(p.y)-1u);
    let cell=vec2u(x,y);
    let color=dome_value(cell);
    if globals.sampling.x==0u || pdf<=0. {return color;}
    return color*mis(pdf,light_pdf(cell));
}

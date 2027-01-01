// World-space DDA through the voxel lattice. Each cursor advances one
// plane crossing at a time, including tied edges and corners.
struct GridCursor {
    crossing:vec3f, stride:vec3f, cell:vec3i, size:vec3i, step:vec3i,
    start:f32, end:f32, base:u32,
}

fn grid_begin(i:u32,ray:Ray,near:f32,far:f32)->GridCursor {
    let a=4u+16u*i;
    let lo=read_tangent(a).xyz;
    let hi=read_tangent(a+4u).xyz;
    let size=vec3i(i32(atlas[a+8u]),i32(atlas[a+9u]),i32(atlas[a+10u]));
    var w=GridCursor();
    w.start=FAR;
    let still=abs(ray.d)<vec3f(1e-25);
    if any(still & ((ray.o<lo) | (ray.o>=hi))) {return w;}
    let inv=1./select(ray.d,vec3f(1.),still);
    let t0=(lo-ray.o)*inv;
    let t1=(hi-ray.o)*inv;
    let entry=select(min(t0,t1),vec3f(-FAR),still);
    let exit=select(max(t0,t1),vec3f(FAR),still);
    let first=max(near,peak(entry));
    let last=min(far,-peak(-exit));
    if first>=last {return w;}
    let spacing=(hi-lo)/vec3f(size);
    let at=(ray.o+first*ray.d-lo)/spacing;
    let positive=ray.d>=vec3f(0.);
    let cell=clamp(select(ceil(at)-1.,floor(at),positive),vec3f(0.),vec3f(size-1));
    let edge=cell+select(vec3f(0.),vec3f(1.),positive);
    w.cell=vec3i(cell);
    w.size=size;
    w.step=select(vec3i(-1),vec3i(1),positive);
    w.start=first;
    w.end=last;
    w.base=a;
    w.stride=spacing*abs(inv);
    w.crossing=select(first+max((edge-at)*spacing*inv,vec3f(0.)),vec3f(FAR),still);
    return w;
}

fn grid_index(w:GridCursor)->u32 {
    let index=w.cell.x+w.size.x*(w.cell.y+w.size.y*w.cell.z);
    return atlas[w.base+7u]+u32(index)*atlas[w.base+11u];
}

fn grid_stop(w:GridCursor)->f32 {
    return min(w.end,-peak(-w.crossing));
}

fn grid_advance(cursor:GridCursor,t:f32)->GridCursor {
    var w=cursor;
    let crossed=w.crossing<=vec3f(t);
    w.cell+=select(vec3i(0),w.step,crossed);
    w.crossing+=select(vec3f(0.),w.stride,crossed);
    if t>=w.end || any(w.cell<vec3i(0)) || any(w.cell>=w.size) {
        w.start=FAR;
    } else {
        w.start=t;
    }
    return w;
}

// For visibility, optical depths add independently across grids. A
// sampled free flight already accounts for scattering up to a card hit.
fn grid_shadow(ray:Ray,far:f32,scatter:bool)->vec3f {
    var tau=vec3f(0.);
    for (var i=0u;i<atlas[1u];i++) {
        var w=grid_begin(i,ray,0.,far);
        if w.start==FAR {continue;}
        let medium=read_tangent(w.base+12u);
        let lane=atlas[w.base+11u]-1u;
        var density=0.;
        for (var j=0u;j<atlas[2u] && w.start<FAR;j++) {
            let stop=grid_stop(w);
            density+=bitcast<f32>(atlas[grid_index(w)+lane])*(stop-w.start);
            w=grid_advance(w,stop);
        }
        tau+=density*(medium.xyz+select(0.,medium.w,scatter));
    }
    return exp(-tau);
}

struct GridLeg {
    trans:vec3f, emission:vec3f, distance:f32, phase:f32, depth:f32,
}
const BALLISTIC=0u;
const FORCED=1u;
const COMBINED=2u;

// Integral of exp(-sigma*x) over this interval. Avoid cancellation when
// a nearly clear medium emits light, including sigma = 0 exactly.
fn grid_integral(sigma:vec3f,dt:f32)->vec3f {
    let d=sigma*dt;
    let small=dt*(1.-0.5*d+d*d*(1./6.));
    return select((1.-exp(-d))/max(sigma,vec3f(1e-35)),small,d<vec3f(0.002));
}

// Merge all active plane crossings before integrating a source. Treating
// each volume separately would fail to attenuate one grid's emission by
// the other grids occupying the same segment.
fn grid_march(ray:Ray,near:f32,far:f32,solid:vec3f,mode:u32,limit:f32,choice:f32)->GridLeg {
    var walks:array<GridCursor,GRID_CAPACITY>;
    let count=atlas[1u];
    var t=FAR;
    for (var i=0u;i<count;i++) {
        walks[i]=grid_begin(i,ray,near,far);
        t=min(t,walks[i].start);
    }
    var result=GridLeg(vec3f(1.),vec3f(0.),FAR,0.,0.);
    var depth=vec3f(0.);
    var tau=limit;
    for (var j=0u;j<atlas[2u] && t<FAR;j++) {
        var stop=FAR;
        var coeff=vec4f(0.);
        var source=vec3f(0.);
        var rates:array<f32,GRID_CAPACITY>;
        for (var i=0u;i<count;i++) {
            let w=walks[i];
            if w.start>t {
                stop=min(stop,w.start);
                continue;
            }
            stop=min(stop,grid_stop(w));
            let a=grid_index(w);
            var density=bitcast<f32>(atlas[a]);
            if atlas[w.base+11u]==4u {
                let voxel=read_tangent(a);
                source+=voxel.xyz;
                density=voxel.w;
            }
            let c=read_tangent(w.base+12u)*density;
            coeff+=c;
            rates[i]=c.w;
        }
        if stop==FAR {break;}
        var dt=max(stop-t,0.);
        if mode!=BALLISTIC && tau<coeff.w*dt {
            dt=tau/coeff.w;
            result.distance=t+dt;
            // Choose one phase proportional to local scattering. Both
            // light sampling and continuation condition on this choice.
            var mark=choice*coeff.w;
            for (var i=0u;i<count;i++) {
                if rates[i]>0. {
                    result.phase=bitcast<f32>(atlas[walks[i].base+3u]);
                    if mark<rates[i] {break;}
                    mark-=rates[i];
                }
            }
        }
        var attenuation=coeff.xyz;
        if mode==BALLISTIC {
            result.depth+=coeff.w*dt;
            attenuation+=vec3f(coeff.w);
        }
        if mode!=FORCED && peak(source)>0. {
            result.emission+=exp(-(depth+t*solid))*source*grid_integral(attenuation+solid,dt);
        }
        depth+=attenuation*dt;
        if result.distance<FAR {break;}
        tau=max(0.,tau-coeff.w*dt);
        for (var i=0u;i<count;i++) {
            if walks[i].start<=t && grid_stop(walks[i])<=stop {
                walks[i]=grid_advance(walks[i],stop);
            }
        }
        t=stop;
    }
    result.trans=exp(-depth);
    return result;
}

// The two camera estimators share one integration kernel. The first
// computes straight-through radiance exactly, including emission. The
// second samples a collision conditional on scattering before the hit.
var<private> grid_probability:f32;
var<private> grid_forced:bool;
var<private> grid_alpha:f32;
var<private> grid_terminal:bool;
var<private> grid_g:f32;

fn grid_leg(ray:Ray,far:f32,solid:vec3f,primary_leg:bool,inside:bool)->GridLeg {
    var near=0.;
    var mode=COMBINED;
    var tau=FAR;
    var choice=0.;
    if primary_leg {
        near=globals.right.w/dot(ray.d,globals.forward.xyz);
        if !inside {mode=select(BALLISTIC,FORCED,grid_forced);}
    }
    if mode!=BALLISTIC && atlas[3u]!=0u {
        let u=random();
        choice=random();
        if mode==FORCED {
            let x=u*grid_probability;
            let sample=select(-log(1.-x),x*(1.+0.5*x),x<0.001);
            tau=min(sample,grid_camera_depth*0.99999988);
        } else {
            tau=-log(u);
        }
    }
    var leg=grid_march(ray,near,far,solid,mode,tau,choice);
    if mode==BALLISTIC {
        let x=leg.depth;
        grid_camera_depth=x;
        grid_probability=select(1.-exp(-x),x*(1.-0.5*x),x<0.001);
        grid_alpha=saturate(dot(vec3f(1.)-leg.trans,vec3f(0.2126,0.7152,0.0722)));
    }
    if mode==FORCED {
        leg.trans*=grid_probability;
        if leg.distance==FAR {leg.trans=vec3f(0.);}
    }
    return leg;
}
var<private> grid_camera_depth:f32;

// Volume interactions use the same source proposals as a surface, without
// a surface cosine. The conditional phase density is the competing PDF.
fn grid_transfer(s:Surface,l:vec3f,t:f32,pdf:f32,skip:u32)->vec3f {
    let shadow=Ray(s.origin,l);
    if trace_except(shadow,0.,t,true,skip).index!=MISS {return vec3f(0.);}
    let density=phase_density(s.geo,l,grid_g);
    let value=density*grid_shadow(shadow,t,true)*exp(-s.extinction*t);
    if pdf==0. {return value;}
    return value*(mis(pdf,density)/pdf);
}

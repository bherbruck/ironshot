// Circular dielectric fibre scattering, using the same four path families
// as hair::FiberBsdf. A hit prepares its kernel once. Direct samples and
// the continuation then evaluate the same projected solid-angle density.
struct FiberKernel {
    frame: mat3x3f, // tangent, projected view, tangent cross view
    sine: vec4f,
    cosine: vec4f,
    azimuth: vec4f,
    variance: vec4f,
    mass: vec4f,
    probability: vec4f,
    energy: array<vec3f,4>,
    scale: f32,
    span: f32,
    object: u32,
    strand: u32,
    tube_entry: bool,
    geometric: vec3f,
    bias: f32,
}
var<private> fiber: FiberKernel;
// Tube transmission starts visibility at the exit. Convert finite-light
// densities at the original scattering point to match the light proposal.
var<private> fiber_travel: f32;

fn fiber_vec(offset:u32)->vec3f {
    return vec3f(pair(offset),bitcast<f32>(atlas[offset+2u]));
}

// Each vertex's original index locates its section even if the accelerator
// sorted the triangles or swapped winding under a mirrored transform.
fn fiber_row(base:u32,vertex:u32)->u32 {
    let columns=atlas[base+6u];
    let sides=atlas[base+7u];
    return base+24u+(vertex/columns)*(4u+3u*max(1u,sides));
}

// Normalize at the actual polygon silhouette. A radius approximation
// would change the highlight as a low-sided tube rotates about its axis.
fn fiber_offset(a:u32,ids:vec3u,rows:vec3u,w:vec3f,side:vec3f,sides:u32)->f32 {
    if sides==0u {
        var across=vec3f(0.);
        var width=0.;
        for (var k=0u;k<3u;k++) {
            across+=w[k]*fiber_vec(rows[k]+4u);
            width+=w[k]*(2.*bitcast<f32>(atlas[a+2u*k])-1.);
        }
        return select(width,-width,dot(across,side)<0.);
    }
    var previous=0u;
    var lo=0.;
    var hi=0.;
    var h=0.;
    for (var k=0u;k<3u;k++) {
        let row=rows[k]+4u;
        if row!=previous {
            previous=row;
            lo=FAR;
            hi=-FAR;
            for (var j=0u;j<sides;j++) {
                let x=dot(fiber_vec(row+3u*j),side);
                lo=min(lo,x);
                hi=max(hi,x);
            }
        }
        if hi>lo {
            // The duplicated U=1 vertex is the U=0 point on a tube.
            let column=(ids[k]%(sides+1u))%sides;
            let x=dot(fiber_vec(row+3u*column),side);
            h+=w[k]*(2.*((x-lo)/(hi-lo))-1.);
        }
    }
    return h;
}

fn fiber_complement(x:f32)->f32 {
    return sqrt(max(0.,1.-x*x));
}

fn fiber_prepare(tri:Triangle,hit:Hit,view:vec3f,geo:vec3f,bias:f32,entering:bool) {
    let base=objects[tri.object].keys.z;
    let a=tri.attributes;
    let ids=vec3u(atlas[a+6u],atlas[a+7u],atlas[a+8u]);
    let rows=vec3u(fiber_row(base,ids.x),fiber_row(base,ids.y),fiber_row(base,ids.z));
    let w=vec3f(1.-hit.uv.x-hit.uv.y,hit.uv);
    let sides=atlas[base+7u];
    let t0=fiber_vec(rows.x);
    let axis=t0*w.x+fiber_vec(rows.y)*w.y+fiber_vec(rows.z)*w.z;
    var tangent=t0;
    if dot(axis,axis)>0. {tangent=normalize(axis);}
    var side=cross(tangent,view);
    if dot(side,side)==0. {
        side=cross(tangent,select(vec3f(0.,1.,0.),vec3f(1.,0.,0.),abs(tangent.y)>0.9));
    }
    side=normalize(side);
    fiber.frame=mat3x3f(tangent,cross(side,tangent),side);
    fiber.geometric=geo;
    fiber.bias=bias;
    fiber.object=tri.object;
    fiber.strand=atlas[rows.x+3u];
    fiber.tube_entry=sides!=0u && entering;
    let h=clamp(fiber_offset(a,ids,rows,w,side,sides),-1.,1.);
    let optical=read_tangent(base);
    let sin_o=clamp(dot(tangent,view),-1.,1.);
    let cos_o=fiber_complement(sin_o);
    let cos_t=fiber_complement(sin_o/optical.w);
    let sin_gamma=h*cos_o/(optical.w*cos_t);
    let gamma_t=asin(clamp(sin_gamma,-1.,1.));
    let gamma_o=asin(h);

    // Fresnel reflection, one transit, a single internal reflection,
    // then the geometric series of all remaining internal paths.
    let f=boundary(cos_o*fiber_complement(h),1./optical.w);
    let transmittance=exp(-optical.rgb*(fiber_complement(sin_gamma)/cos_t));
    let through=transmittance*((1.-f)*(1.-f));
    let gain=transmittance*f;
    let internal=through*gain;
    fiber.energy[0]=vec3f(f);
    fiber.energy[1]=through;
    fiber.energy[2]=internal;
    fiber.energy[3]=internal*gain/max(vec3f(1.)-gain,vec3f(1.1920929e-7));
    var importance=vec4f(0.);
    for (var k=0u;k<4u;k++) {
        importance[k]=dot(fiber.energy[k],vec3f(0.2126,0.7152,0.0722));
    }
    fiber.probability=importance/dot(importance,vec4f(1.));
    fiber.scale=bitcast<f32>(atlas[base+4u]);
    fiber.span=bitcast<f32>(atlas[base+5u]);
    fiber.variance=read_tangent(base+8u);
    fiber.mass=read_tangent(base+12u);
    let shift_s=read_tangent(base+16u);
    let shift_c=read_tangent(base+20u);
    fiber.sine=sin_o*shift_c-cos_o*shift_s;
    fiber.cosine=abs(cos_o*shift_c+sin_o*shift_s);
    fiber.azimuth=vec4f(2.*gamma_o)+vec4f(0.,1.,2.,3.)*(0.5*TURN-2.*gamma_t);
}

// I0(x) exp(-x). The asymptotic form avoids overflow for sharp lobes.
fn fiber_bessel(x:f32)->f32 {
    if x>=8. {
        let t=1./(8.*x);
        let poly=1.+t*(1.+t*(4.5+t*(37.5+t*459.375)));
        return poly/sqrt(TURN*x);
    }
    let q=0.25*x*x;
    var term=1.;
    var sum=1.;
    for (var i=1u;i<=16u;i++) {
        term*=q/f32(i*i);
        sum+=term;
        if term<sum*1e-7 {break;}
    }
    return sum*exp(-x);
}

fn fiber_evaluate(direction:vec3f)->Evaluation {
    let local=transpose(fiber.frame)*direction;
    let sine=clamp(local.x,-1.,1.);
    let cosine=fiber_complement(sine);
    var phi=0.;
    if local.y!=0. || local.z!=0. {phi=atan2(local.z,local.y);}
    var result=Evaluation();
    for (var k=0u;k<4u;k++) {
        if fiber.probability[k]<=0. {continue;}
        var azimuth=1./TURN;
        if k!=3u {
            let angle=phi-fiber.azimuth[k];
            let delta=angle-TURN*round(angle/TURN);
            let e=exp(-abs(delta)/fiber.scale);
            azimuth=e/(fiber.scale*fiber.span*(1.+e)*(1.+e));
        }
        let v=fiber.variance[k];
        let x=cosine*fiber.cosine[k]/v;
        let chord=vec2f(sine+fiber.sine[k],cosine-fiber.cosine[k]);
        let polar=exp(-0.5*dot(chord,chord)/v)*fiber_bessel(x)/(v*fiber.mass[k]);
        let density=polar*azimuth;
        result.value+=fiber.energy[k]*density;
        result.pdf+=fiber.probability[k]*density;
    }
    return result;
}

fn fiber_scatter()->Scatter {
    var choice=random();
    var k=0u;
    for (var j=0u;j<4u;j++) {
        if fiber.probability[j]>0. {
            k=j;
            if choice<fiber.probability[j] {break;}
            choice-=fiber.probability[j];
        }
    }
    // Marginalize a spherical exponential by discarding its azimuth.
    // Keep 1-cos(theta) separate so a narrow lobe retains its radial width.
    let loss=clamp(-fiber.variance[k]*log(1.-random()*fiber.mass[k]),0.,2.);
    let radial=sqrt(loss*(2.-loss));
    let sine=clamp((loss-1.)*fiber.sine[k]+radial*cos(TURN*random())*fiber.cosine[k],-1.,1.);
    let u=random();
    var phi=TURN*u;
    if k!=3u {
        let x=clamp((2.*u-1.)*fiber.span,-0.99999988,0.99999988);
        phi=fiber.azimuth[k]+fiber.scale*log((1.+x)/(1.-x));
    }
    let d=normalize(fiber.frame*vec3f(sine,vec2f(cos(phi),sin(phi))*fiber_complement(sine)));
    let event=fiber_evaluate(d);
    if !(event.pdf>0.) {return Scatter();}
    // @capture if aov_indirect==0u {aov_family=select(2u,4u,dot(d,fiber.geometric)<0.);}
    return Scatter(d,event.value/event.pdf,event.pdf);
}

fn fiber_spawn(p:vec3f,d:vec3f)->Ray {
    let offset=fiber.geometric*fiber.bias;
    if dot(d,fiber.geometric)>=0. {return Ray(p+offset,d);}
    var ray=Ray(p-offset,d);
    if !fiber.tube_entry {return ray;}
    // Internal transits are already integrated. Step through the opposite
    // wall only when it is the first hit and belongs to this exact guide.
    // A neighbouring fibre or embedded blocker must remain visible.
    if ALPHA {center_test=true;}
    let wall=intersect(ray,0.,FAR,false);
    if ALPHA {center_test=false; ray_number--;}
    if wall.index==MISS {return ray;}
    let tri=triangles[wall.index];
    if tri.object!=fiber.object {return ray;}
    let normal=cross(tri.e,tri.f);
    if dot(normal,d)<=0. {return ray;}
    let row=fiber_row(objects[tri.object].keys.z,atlas[tri.attributes+6u]);
    if atlas[row+3u]==fiber.strand {
        ray.o+=wall.t*d+fiber.bias*normalize(normal);
    }
    return ray;
}

fn fiber_transfer(s:Surface,l:vec3f,t:f32,pdf:f32,skip:u32)->vec3f {
    let ray=fiber_spawn(s.origin,l);
    let far=t-dot(ray.o-s.origin,l);
    if trace_except(ray,0.,far,true,skip).index!=MISS {return vec3f(0.);}
    // @capture if aov_indirect==0u {aov_family=select(2u,4u,dot(l,s.geo)<0.);}
    let e=fiber_evaluate(l);
    var value=e.value*exp(-s.extinction*t);
    // @grid value*=grid_shadow(ray,far,true);
    // The kernel is already measured per steradian. No additional cosine.
    if pdf==0. {return value;}
    return value*(mis(pdf,e.pdf)/pdf);
}

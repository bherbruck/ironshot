// One ticket distribution covers all emissive triangles. A sampled
// integer texture keeps the portable eight storage bindings available.
@group(0) @binding(13) var mesh_table: texture_2d<u32>;

fn mesh_cells()->u32 {return globals.sampling.x>>1u;}

fn mesh_entry(cell:u32)->vec2u {
    let width=textureDimensions(mesh_table).x;
    return textureLoad(mesh_table,vec2i(i32(cell%width),i32(cell/width)),0).xy;
}

// Probability of this square cell, transformed to inverse steradians.
// Emission is two-sided and its projected area uses the geometric normal.
fn mesh_pdf(tri:Triangle,cell:u32,d:vec3f,r2:f32)->f32 {
    let projected=0.5*abs(dot(cross(tri.e,tri.f),d));
    if projected<=0. {return 0.;}
    var lower=0u;
    if cell>0u {lower=mesh_entry(cell-1u).x;}
    let probability=f32(mesh_entry(cell).x-lower)/TICKETS;
    return probability*tri.nb.w*tri.nb.w*r2/projected;
}

fn mesh_emission(tri:Triangle,w:vec2f)->vec3f {
    let obj=objects[tri.object];
    let rgb=obj.material.emission.rgb;
    let a=tri.attributes;
    if a==0u || obj.maps.z==0u || peak(rgb)<=0. {return rgb;}
    let uv=pair(a)*(1.-w.x-w.y)+pair(a+2u)*w.x+pair(a+4u)*w.y;
    return rgb*sample_map(obj.maps.z,uv,true);
}

// Only the emitted term competes with mesh next-event estimation. Direct
// camera hits and ideal specular bounces keep full weight.
fn mesh_hit(tri:Triangle,hit:Hit,d:vec3f,pdf:f32)->vec3f {
    let rgb=mesh_emission(tri,hit.uv);
    if pdf<=0. || tri.nb.w==0. || mesh_cells()==0u {return rgb;}
    // Invert the piecewise affine square-to-triangle mapping below.
    let square=hit.uv+min(hit.uv.x,hit.uv.y);
    let side=u32(tri.nb.w);
    let ij=min(vec2u(square*tri.nb.w),vec2u(side-1u));
    let cell=u32(tri.na.w)+ij.x+ij.y*side;
    var pdf_distance=hit.t;
    // @fiber pdf_distance+=fiber_travel;
    return rgb*mis(pdf,mesh_pdf(tri,cell,d,pdf_distance*pdf_distance));
}

struct MeshPoint { position:vec3f, emission:vec3f, index:u32, cell:u32 }

fn sample_mesh(skip:u32)->MeshPoint {
    let ticket=u32(random()*TICKETS);
    var lo=0u;
    var hi=mesh_cells();
    while lo<hi {
        let mid=(lo+hi)/2u;
        if mesh_entry(mid).x<=ticket {lo=mid+1u;}
        else {hi=mid;}
    }
    let index=mesh_entry(lo).y;
    if index==skip {return MeshPoint();}
    let tri=triangles[index];
    let side=u32(tri.nb.w);
    let local=lo-u32(tri.na.w);
    let ij=vec2u(local%side,local/side);
    let square=(vec2f(ij)+vec2f(random(),random()))/tri.nb.w;
    let w=square-0.5*min(square.x,square.y);
    // Direct samples integrate the emitter's coverage analytically.
    // Continuation hits have already passed the stochastic coverage test.
    var rgb=mesh_emission(tri,w);
    if ALPHA {rgb*=surface_coverage(tri,w);}
    let point=tri.p+tri.e*w.x+tri.f*w.y;
    return MeshPoint(point,rgb,index,lo);
}

fn mesh_direct(s:Surface,m:Material,b:Lobe)->vec3f {
    let lamp=sample_mesh(s.triangle);
    if peak(lamp.emission)<=0. {return vec3f(0.);}
    let opposite=s.through && dot(s.geo,lamp.position-s.origin)<0.;
    let delta=lamp.position-select(s.origin,s.other,opposite);
    let r2=dot(delta,delta);
    if r2<=1e-20 {return vec3f(0.);}
    let t=sqrt(r2);
    let dir=delta/t;
    let pdf=mesh_pdf(triangles[lamp.index],lamp.cell,dir,r2);
    if pdf<=0. {return vec3f(0.);}
    let value=lamp.emission*light_transfer(s,m,b,dir,t,pdf,lamp.index);
    // @capture aov_light(aov_mesh(triangles[lamp.index].object),value);
    return value;
}

// A volume vertex has no surface cosine. The phase density is both its
// angular response and the competing proposal for a path that hits a lamp.
fn mesh_in_scatter(origin:vec3f,forward:vec3f,g:f32,extinction:vec3f)->vec3f {
    let lamp=sample_mesh(MISS);
    if peak(lamp.emission)<=0. {return vec3f(0.);}
    let delta=lamp.position-origin;
    let r2=dot(delta,delta);
    if r2<=1e-20 {return vec3f(0.);}
    let t=sqrt(r2);
    let dir=delta/t;
    let pdf=mesh_pdf(triangles[lamp.index],lamp.cell,dir,r2);
    if pdf<=0. || trace_except(Ray(origin,dir),0.,t,true,lamp.index).index!=MISS {
        return vec3f(0.);
    }
    let p=phase_density(forward,dir,g);
    let value=lamp.emission*exp(-extinction*t)*(p*mis(pdf,p)/pdf);
    // @capture aov_light(aov_mesh(triangles[lamp.index].object),value);
    return value;
}

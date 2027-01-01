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
// camera hits, ideal specular bounces and volume events keep full weight.
fn mesh_hit(tri:Triangle,hit:Hit,d:vec3f,pdf:f32)->vec3f {
    let rgb=mesh_emission(tri,hit.uv);
    if pdf<=0. || tri.nb.w==0. || mesh_cells()==0u {return rgb;}
    // Invert the piecewise affine square-to-triangle mapping below.
    let square=hit.uv+min(hit.uv.x,hit.uv.y);
    let side=u32(tri.nb.w);
    let ij=min(vec2u(square*tri.nb.w),vec2u(side-1u));
    let cell=u32(tri.na.w)+ij.x+ij.y*side;
    return rgb*mis(pdf,mesh_pdf(tri,cell,d,hit.t*hit.t));
}

fn mesh_direct(s:Surface,m:Material,b:Lobe)->vec3f {
    let ticket=u32(random()*TICKETS);
    var lo=0u;
    var hi=mesh_cells();
    while lo<hi {
        let mid=(lo+hi)/2u;
        if mesh_entry(mid).x<=ticket {lo=mid+1u;}
        else {hi=mid;}
    }
    let index=mesh_entry(lo).y;
    if index==s.triangle {return vec3f(0.);}
    let tri=triangles[index];
    let side=u32(tri.nb.w);
    let local=lo-u32(tri.na.w);
    let ij=vec2u(local%side,local/side);
    let square=(vec2f(ij)+vec2f(random(),random()))/tri.nb.w;
    let w=square-0.5*min(square.x,square.y);
    let rgb=mesh_emission(tri,w);
    if peak(rgb)<=0. {return vec3f(0.);}
    let point=tri.p+tri.e*w.x+tri.f*w.y;
    let opposite=s.through && dot(s.geo,point-s.origin)<0.;
    let delta=point-select(s.origin,s.other,opposite);
    let r2=dot(delta,delta);
    if r2<=1e-20 {return vec3f(0.);}
    let t=sqrt(r2);
    let dir=delta/t;
    let pdf=mesh_pdf(tri,lo,dir,r2);
    if pdf<=0. {return vec3f(0.);}
    return rgb*light_transfer(s,m,b,dir,t,pdf,index);
}

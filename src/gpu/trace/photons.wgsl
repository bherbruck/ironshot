// A forward path uses the CPU emitter's Sobol block, sample and dimension
// layout. Null surfaces leave both its medium stack and BSDF stream intact.
fn photon_hit(ray:Ray, depth:u32)->Hit {
    if !ALPHA {return intersect(ray,0.,FAR,false);}
    // Traverse positive-coverage layers front to back. One variate chooses
    // the whole continuation, independent of BVH candidate ordering.
    let key=scramble(depth^0xac1d07a5u);
    let stream=scramble(pixel_seed^(key*0x85ebca6bu));
    let threshold=draw(stream,select(96u,87u-depth,depth<=5u));
    var remaining=1.;
    var near=0.;
    var hit=Hit(FAR,MISS,vec2f(0.));
    center_test=true;
    loop {
        hit=intersect(ray,near,FAR,false);
        if hit.index==MISS {break;}
        remaining*=1.-surface_coverage(triangles[hit.index],hit.uv);
        if threshold>=remaining {break;}
        // Advance one representable distance, keeping the original origin
        // for absorption and treating a shared edge as a single layer.
        near=bitcast<f32>(max(0x00800000u,bitcast<u32>(abs(hit.t))+1u));
    }
    center_test=false;
    return hit;
}

// One wavelength per photon, sampled from the equal mixture of the three
// triangular sensor bands. Return both the RGB importance weight and the
// Cauchy offset for all subsequent boundaries.
fn photon_spectrum()->vec4f {
    let v=3.*draw(scramble(pixel_seed^0xb92dbf53u),77u);
    let x=2.*clamp(fract(v),1e-6,1.-1e-6)-1.;
    let nm=625.-80.*min(2.,floor(v))+80.*sign(x)*(1.-sqrt(1.-abs(x)));
    let response=max(vec3f(0.),1.-abs(vec3f(625.,545.,465.)-nm)/80.);
    let um=0.001*nm;
    return vec4f(response*(3./(response.x+response.y+response.z)),
                 1./(um*um)-1./(0.5876*0.5876));
}

// Match Material::basis on the CPU so the same disk sample gives the
// same roughness perturbation even when no explicit tangent is present.
fn photon_basis(m:Material,n:vec3f)->mat3x3f {
    let tangent=m.axis.xyz;
    let cross_axis=cross(n,tangent);
    if m.axis.w!=0. && dot(cross_axis,cross_axis)>dot(tangent,tangent)*1e-12 {
        let y=normalize(cross_axis);
        return mat3x3f(cross(y,n),y,n);
    }
    let s=select(1.,-1.,(bitcast<u32>(n.z)&0x80000000u)!=0u);
    let a=-1./(s+n.z);
    let b=n.x*n.y*a;
    let x=vec3f(1.+s*n.x*n.x*a,s*b,-s*n.x);
    let y=vec3f(b,s+n.y*n.y*a,-n.y);
    return mat3x3f(x,y,n);
}

fn trace_photon(index:u32, start:vec4u, direction:vec4u, energy:vec4u, max_interfaces:u32) {
    pixel_seed=scramble(index/1024u+(globals.counts.w^0x62e249c1u)*0x9e3779b9u);
    path_index=index%1024u;
    ray_number=0u;
    var ray=Ray(bitcast<vec3f>(start.xyz),bitcast<vec3f>(direction.xyz));
    var flux=bitcast<vec3f>(energy.xyz);
    // Emission can reject a candidate. Empty slots preserve launch indices.
    if peak(flux)<=0. {return;}
    var media:array<u32,32>;
    var thickness:array<f32,32>;
    var count=0u;
    var dispersed=false;
    var delta=0.;

    for (var depth=0u;depth<=max_interfaces;depth++) {
        let hit=photon_hit(ray,depth);
        if hit.index==MISS {return;}
        let tri=triangles[hit.index];
        let incoming=-ray.d;
        let p=ray.o+hit.t*ray.d;
        let outside=normalize(cross(tri.e,tri.f));
        let entering=dot(outside,incoming)>=0.;
        let geo=select(-outside,outside,entering);
        if depth==0u {
            if tri.object!=start.w || !entering {return;}
            if direction.w!=MISS {
                let light=lights[direction.w];
                let offset=light.direction.xyz-p;
                let r=length(offset);
                if r<=1e-10 {return;}
                // Photon density already supplies inverse-square falloff.
                let gain=punctual_gain(light,offset/r,r);
                flux*=light.radiance.rgb*gain*(r*r);
            }
        }

        // Only unscattered light contributes to the specular chain.
        var incident=1.;
        if count>0u {
            let medium=objects[media[count-1u]];
            incident=index_at(medium.material,delta);
            var absorption=medium.glass.rgb;
            if SCATTERING {absorption*=thickness[count-1u];}
            flux*=exp(-(absorption+medium.material.medium.y)*hit.t);
        }
        // A directional beam starts just before the mesh. Trace back
        // toward infinity to include clouds upstream of its launch plane.
        // @grid if depth==0u && energy.w!=0u {
        // @grid     flux*=grid_shadow(Ray(p,incoming),FAR,true);
        // @grid } else {
        // @grid     flux*=grid_shadow(ray,hit.t,true);
        // @grid }
        if peak(flux)<=0. || any((bitcast<vec3u>(flux)&vec3u(0x7f800000u))==vec3u(0x7f800000u)) {
            return;
        }

        let obj=objects[tri.object];
        var m=obj.material;
        var transmission=obj.glass.w;
        var density=1.;
        var uv=vec2f(0.);
        let w=vec3f(1.-hit.uv.x-hit.uv.y,hit.uv);
        let a=tri.attributes;
        if a!=0u {
            uv=pair(a)*w.x+pair(a+2u)*w.y+pair(a+4u)*w.z;
            let data=sample_map(obj.maps.y,uv,false);
            m.albedo.w*=data.z;
            m.emission.w*=data.y;
            let optics=optical_maps(obj.maps.w,uv);
            transmission*=optics.x;
            density=optics.y;
        }
        let glass=transmission*(1.-m.albedo.w);
        if glass==0. {
            // Deposit at the first diffuse receiver after exiting all
            // solids. The camera pass applies its BRDF during gathering.
            if depth>=2u && count==0u && m.albedo.w<1. {
                store_photon(index,tri.object,p,geo,incoming,flux);
            }
            return;
        }
        if depth==max_interfaces {return;}

        let ns=tri.na.xyz*w.x+tri.nb.xyz*w.y+tri.nc.xyz*w.z;
        var n=geo;
        if dot(ns,ns)>0. {
            let normal=normalize(select(ns,-ns,dot(ns,geo)<0.));
            if dot(normal,incoming)>0. {n=normal;}
        }
        if a!=0u && obj.keys.y!=0u {
            let mapped=mapped_normal(tri,obj,w,uv,n);
            n=select(geo,mapped,dot(mapped,geo)>0. && dot(mapped,incoming)>0.);
        }
        // @film base_film=vec3f(0.);
        // @film if obj.maps.w!=0u && m.medium.x>=0. {
        // @film     base_film=sample_film(atlas[obj.maps.w+2u],uv);
        // @film     film_roughness=m.emission.w;
        // @film }

        if DISPERSION && !dispersed && m.medium.w>0. {
            let band=photon_spectrum();
            flux*=band.rgb;
            delta=band.w;
            dispersed=true;
        }
        let ior=index_at(m,delta);
        var eta=incident/ior;
        if !entering {
            eta=select(ior,incident,count>0u);
            if count>1u {eta/=index_at(objects[media[count-2u]].material,delta);}
        }

        let basis=photon_basis(m,n);
        let view=transpose(basis)*incoming;
        if view.z<=0. {return;}
        // Match Material::slopes for polished glass. The CPU applies the
        // slope floor before stretching and a second one on the narrow axis.
        let alpha=slope(m.emission.w);
        let aspect=sqrt(1.-0.92*abs(m.axis.w));
        let stretch=vec2f(alpha/aspect,max(alpha*aspect,0.0004));
        let slopes=select(stretch,stretch.yx,m.axis.w<0.);
        let rough=m.emission.w>0. && eta!=1.;
        var h=vec3f(0.,0.,1.);
        dimension=6u+3u*depth;
        if rough {h=visible_normal(view,slopes,sample_disk());}
        let vh=saturate(dot(view,h));
        var probability=boundary(vh,eta);
        var reflectance=vec3f(probability);
        // @film if film_active(base_film) {
        // @film     let f=coated_boundary(vh,eta,probability);
        // @film     probability=f.w;
        // @film     reflectance=f.rgb;
        // @film }
        let transmitted=draw(pixel_seed,8u+3u*depth)>=probability;
        // Exterior reflections belong to the camera estimator. Keep
        // internal reflections, including total internal reflection.
        if !transmitted && count==0u {return;}
        var outgoing=reflect(-view,h);
        if transmitted {
            outgoing=refract(-view,h,eta);
            // Forward flux transport has no radiance-mode eta^2 factor.
            flux*=(1.-reflectance)/(1.-probability);
        } else {
            flux*=reflectance/probability;
        }
        let side=select(1.,-1.,transmitted);
        if side*outgoing.z<=0. {return;}
        let wi=normalize(basis*outgoing);
        if side*dot(wi,geo)<=0. {return;}
        if rough {flux*=masking(outgoing,slopes);}
        flux*=glass;

        if transmitted {
            if entering {
                if count>=32u {return;}
                media[count]=tri.object;
                if SCATTERING {thickness[count]=density;}
                count++;
            } else if count>0u {
                count--;
            }
        }
        // Eight f32 epsilons at the hit scale, plus the edge allowance
        // used by hardware queries for very large triangles.
        let bias=max((peak(abs(p))+hit.t)*9.5367431640625e-7,
                     peak(max(abs(tri.e),abs(tri.f)))*EDGE_BIAS);
        ray=Ray(p+geo*(side*bias),wi);
    }
}

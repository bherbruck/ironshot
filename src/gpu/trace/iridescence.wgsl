// One immutable sample per surface vertex. Explicit connections, BSDF
// continuations and their MIS densities all see the same filtered texels.
var<private> base_film:vec3f;
var<private> film_roughness:f32;

// The reflected RGB energy is not a scalar sampling probability. Sample
// one outcome for all bands using their mean, then reweight each channel.
// Exit rays see the reciprocal angle. Preserve total internal reflection.
fn coated_boundary(vh:f32, eta:f32, plain:f32)->vec4f {
    if plain>=1. {return vec4f(1.);}
    var cosine=vh;
    var index=1./eta;
    if eta>1. {
        cosine=sqrt(max(0.,1.-eta*eta*(1.-vh*vh)));
        index=eta;
    }
    let film=film_dielectric(base_film,cosine,vec3f(index),film_roughness);
    let rgb=mix(vec3f(plain),film,base_film.x);
    return vec4f(rgb,(rgb.r+rgb.g+rgb.b)/3.);
}

// Integer loads preserve both full-precision flux and the linked indices.
@group(0) @binding(15) var photon_table:texture_2d<u32>;
fn photon(i:u32)->vec4u {
    let width=textureDimensions(photon_table).x;
    return textureLoad(photon_table, vec2i(vec2u(i%width,i/width)), 0);
}

// The same world-space grid is used to deposit and reconstruct photons.
// A hash collision adds candidates, never widens the density kernel.
fn photon_cell(p:vec3f,radius:f32)->vec3i {
    return vec3i(floor(p/(2.*radius)));
}

fn photon_bucket(cell:vec3i, mask:u32)->u32 {
    let u=bitcast<vec3u>(cell);
    return scramble((u.x*73856093u) ^ (u.y*19349663u) ^ (u.z*83492791u)) & mask;
}

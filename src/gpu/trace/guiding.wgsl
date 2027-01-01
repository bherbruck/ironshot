// Frozen diffuse path guide. The 1024-wide R32Uint texture carries a
// four-word header, eight-word hash slots and 16x16 cumulative histograms.
// A missing proposal has zero strength and leaves the BSDF unchanged.
@group(0) @binding(14) var guide_table: texture_2d<u32>;

struct GuideProposal {
    basis: mat3x3f,
    start: u32,
    strength: f32,
}

fn guide_word(i: u32) -> u32 {
    return textureLoad(guide_table, vec2i(i32(i & 1023u), i32(i >> 10u)), 0).x;
}

// These axes define the bins during training. Match glam's
// any_orthonormal_pair, including its choice of sign for negative zero.
fn guide_basis(n: vec3f) -> mat3x3f {
    let s = select(1., -1., (bitcast<u32>(n.z) & 0x80000000u) != 0u);
    let a = -1. / (s + n.z);
    let b = n.x * n.y * a;
    let x = vec3f(1. + s * n.x * n.x * a, s * b, -s * n.x);
    let y = vec3f(b, s + n.y * n.y * a, -n.y);
    return mat3x3f(x, y, n);
}

fn guide_cell(q: vec3f) -> vec3u {
    // Rust rounds ties away from zero. WGSL round() uses ties to even.
    // Compare the fractional part directly to avoid rounding q + 0.5.
    // Saturate like Rust's f32 -> i32 cast, including coordinates above
    // the largest positive i32 that has an exact f32 representation.
    let bounded = clamp(q, vec3f(-2147483648.), vec3f(2147483520.));
    let whole = trunc(bounded);
    let adjust = select(vec3f(0.), sign(bounded), abs(bounded - whole) >= vec3f(0.5));
    let v = vec3i(whole + adjust);
    return select(bitcast<vec3u>(v), vec3u(0x7fffffffu), q >= vec3f(2147483648.));
}

fn guide_lookup(p: vec3f, n: vec3f) -> GuideProposal {
    let width = bitcast<f32>(guide_word(0u));
    if width <= 0. { return GuideProposal(); }
    let cell = guide_cell(p / width);
    // Prefer X over Y over Z on ties, as in Vec3::max_position().
    let size = abs(n);
    var axis = select(0u, 1u, size.y > size.x);
    if size.z > max(size.x, size.y) { axis = 2u; }
    let side = 2u * axis + select(0u, 1u, n[axis] < 0.);
    let hash = (cell.x * 73856093u) ^ (cell.y * 19349663u)
             ^ (cell.z * 83492791u) ^ (side * 2654435761u);
    let mask = guide_word(1u);
    let probes = guide_word(2u);
    for (var i = 0u; i < probes; i++) {
        let slot = 4u + 8u * ((hash + i) & mask);
        let start = guide_word(slot + 4u);
        if start == 0u { break; }
        let key = vec3u(guide_word(slot), guide_word(slot + 1u), guide_word(slot + 2u));
        if all(key == cell) && guide_word(slot + 3u) == side {
            return GuideProposal(guide_basis(n), start, bitcast<f32>(guide_word(slot + 5u)));
        }
    }
    return GuideProposal();
}

fn guide_sample(g: GuideProposal, choice: f32, jitter: vec2f) -> vec3f {
    if g.strength == 0. { return vec3f(0.); }
    // Find the first endpoint strictly above choice. The last endpoint
    // is always one, so eight decisions suffice even with empty bins.
    var lo = 0u;
    var hi = 255u;
    while lo < hi {
        let mid = (lo + hi) >> 1u;
        if bitcast<f32>(guide_word(g.start + mid)) <= choice { lo = mid + 1u; }
        else { hi = mid; }
    }
    // Uniform tangent projection and angle about it give equal solid angle.
    let uv = (vec2f(f32(lo & 15u), f32(lo >> 4u)) + jitter) / 16.;
    let x = 2. * uv.x - 1.;
    let angle = (0.5 * TURN) * (uv.y - 0.5);
    let radial = g.basis[1] * sin(angle) + g.basis[2] * cos(angle);
    return g.basis[0] * x + radial * sqrt(max(0., 1. - x * x));
}

fn guide_pdf(g: GuideProposal, wi: vec3f, bsdf_pdf: f32) -> f32 {
    if g.strength == 0. { return bsdf_pdf; }
    let local = transpose(g.basis) * wi;
    var angle = 0.;
    if local.y != 0. || local.z != 0. { angle = atan2(local.y, local.z); }
    let uv = vec2f(0.5 * (local.x + 1.), angle / (0.5 * TURN) + 0.5);
    let bin = vec2u(clamp(uv * 16., vec2f(0.), vec2f(15.)));
    let i = bin.x + 16u * bin.y;
    var lower = 0.;
    if i != 0u { lower = bitcast<f32>(guide_word(g.start + i - 1u)); }
    let probability = bitcast<f32>(guide_word(g.start + i)) - lower;
    return (1. - g.strength) * bsdf_pdf + g.strength * (probability * (256. / TURN));
}

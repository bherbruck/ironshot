
// Matches shading.rs, shading/studio.rs and shading/grade.rs. RGB stays
// scene-linear through shade() and display-linear at the attachment.

const INV_PI = 0.31830988618;
const TURN = 6.28318530718;

fn dielectric(ior: f32) -> f32 {
    let r = (ior - 1.0) / (ior + 1.0);
    return r * r;
}

fn slope(roughness: f32) -> f32 {
    return max(roughness * roughness, 0.001);
}

// Dielectric Fresnel reflectance for relative IOR = incident / transmitted.
fn boundary(cos_in:f32,eta:f32)->f32 {
    if eta==1. {return 0.;}
    let sin2=eta*eta*(1.-cos_in*cos_in);
    if sin2>=1. {return 1.;}
    let cos_out=sqrt(1.-sin2);
    let s=(eta*cos_in-cos_out)/(eta*cos_in+cos_out);
    let p=(cos_in-eta*cos_out)/(cos_in+eta*cos_out);
    return 0.5*(s*s+p*p);
}

fn schlick_edge(cosine: f32) -> f32 {
    let x = 1.0 - saturate(cosine);
    return x * x * x * x * x;
}

fn coat_weight(m: Material, edge: f32) -> f32 {
    return m.surface.y * mix(dielectric(m.surface.w), 1.0, edge);
}

fn projected_length(cosine: f32, a2: f32) -> f32 {
    let c2 = cosine * cosine;
    return sqrt(c2 + a2 * (1.0 - c2));
}

// Height-correlated Smith G2 divided by both projected cosines and four.
fn joint_visibility(nv: f32, nl: f32, v: f32, l: f32) -> f32 {
    return 0.5 / max(nl * v + nv * l, 1e-30);
}

fn gloss(nh: f32, nv: f32, nl: f32, alpha: f32) -> f32 {
    let h2 = nh * nh;
    let a2 = alpha * alpha;
    let k = alpha / ((1.0 - h2) + h2 * a2);
    let v = projected_length(nv, a2);
    let l = projected_length(nl, a2);
    return INV_PI * (k * k) * joint_visibility(nv, nl, v, l);
}

// Match shading::Iridescence and trace::ThinFilm. Each polarization
// converges to the incoherent multiple-reflection sum for broad films.
fn film_airy(a: f32, b: vec3f, phase: vec3f, coherence: vec3f) -> vec3f {
    let oscillation = (2. * a * b) * phase;
    let ab = a * b;
    let product = ab * ab;
    let t = (1. - a * a) * b;
    let mean = vec3f(a * a) + t * t / max(vec3f(1e-8), vec3f(1.) - product);
    let exact = (vec3f(a * a) + b * b + oscillation)
              / max(vec3f(1e-8), vec3f(1.) + product + oscillation);
    return mix(mean, exact, coherence);
}

fn film_active(layer: vec3f) -> bool {
    return layer.x > 0. && layer.y > 1. && layer.z > 0.;
}

// Unmixed reflectance. The substrate index can vary across RGB for metals.
fn film_dielectric(layer: vec3f, cosine: f32, substrate: vec3f, roughness: f32) -> vec3f {
    let mu = clamp(cosine, 1e-5, 1.);
    let nc = min(substrate, vec3f(1e6));
    let nf = min(layer.y, 1e6);
    let thickness = min(layer.z, 1e6);
    let sin2 = 1. - mu * mu;
    let mc = sqrt(max(vec3f(1e-10), vec3f(1.) - vec3f(sin2) / (nc * nc)));
    let rs = (vec3f(mu) - nc * mc) / (vec3f(mu) + nc * mc);
    let rp = (nc * mu - mc) / (nc * mu + mc);
    let plain = select(0.5 * (rs * rs + rp * rp), vec3f(0.), nc == vec3f(1.));
    if thickness == 0. || nf == 1. { return plain; }
    let mf = sqrt(max(1e-10, 1. - sin2 / (nf * nf)));
    let spread = roughness * roughness * (1. - mf);
    let variance = thickness * thickness * (0.0016 + spread * spread);
    let wave = vec3f(TURN * nf * mf) / vec3f(610., 550., 460.);
    // At 256 radians even the narrowest band has coherence below 2e-23.
    // Bound the trigonometric argument for unusually thick imported films.
    let phase = cos(min((2. * thickness) * wave, vec3f(256.)));
    let coherence = exp((-2. * variance) * wave * wave);
    let s = film_airy((mu - nf * mf) / (mu + nf * mf),
        (vec3f(nf * mf) - nc * mc) / (vec3f(nf * mf) + nc * mc), phase, coherence);
    let p = film_airy((nf * mu - mf) / (nf * mu + mf),
        (nc * mf - nf * mc) / (nc * mf + nf * mc), phase, coherence);
    return select(saturate((s + p) * 0.5), plain, nc == vec3f(nf));
}

struct FilmResponse { fresnel: vec3f, diffuse: vec3f }

fn film_response(m: Material, layer: vec3f, cosine: f32, fresnel: vec3f,
                 diffuse: vec3f, scale: f32) -> FilmResponse {
    if !film_active(layer) { return FilmResponse(fresnel, diffuse); }
    var coated = vec3f(0.);
    if m.albedo.w < 1. {
        coated = film_dielectric(layer, cosine, vec3f(m.surface.x), m.emission.w);
    }
    let transmitted = m.albedo.rgb * (vec3f(1.) - coated) * ((1. - m.albedo.w) * scale);
    if m.albedo.w > 0. {
        let r = min(sqrt(m.albedo.rgb), vec3f(0.999999));
        let index_rgb = (vec3f(1.) + r) / (vec3f(1.) - r);
        coated = mix(coated, film_dielectric(layer, cosine, index_rgb, m.emission.w), m.albedo.w);
    }
    return FilmResponse(mix(fresnel, coated, layer.x), mix(diffuse, transmitted, layer.x));
}

// See shading/energy.rs. Columns 0..64 sample directional albedo,
// and column 65 contains its hemispherical average at this roughness.
fn energy_row(start: u32, column: u32, t: f32) -> vec2f {
    let i = start + column;
    let e = mix(bitcast<f32>(atlas[i]), bitcast<f32>(atlas[i + 1u]), t);
    return vec2f(e, bitcast<f32>(atlas[start + 65u]));
}

fn metal_gain(m: Material, nv: f32, r: f32) -> vec3f {
    if m.albedo.w == 0. || r == 0. { return vec3f(1.); }
    let mu = saturate(nv);
    let xy = 64. * vec2f(sqrt(mu / (mu + r*r*(1.-mu))), r);
    let cell = min(vec2u(xy), vec2u(63u));
    let t = xy - vec2f(cell);
    let row = atlas[0] + 66u * cell.y;
    let e = mix(energy_row(row,cell.x,t.x),energy_row(row+66u,cell.x,t.x),t.y);
    let f = mix(min(m.albedo.rgb,vec3f(1.)), vec3f(1.), 1./21.);
    let multiple = f * e.y / (vec3f(1.) - f * (1.-e.y));
    return vec3f(1.) + multiple * (1./e.x - 1.);
}

fn brdf(m: Material, n: vec3f, v: vec3f, l: vec3f, gain: vec3f,
        transmission: f32, layer: vec3f) -> vec3f {
    let nv = dot(n, v);
    let nl = dot(n, l);
    if nv <= 0.0 || nl <= 0.0 {
        return vec3f(0.0);
    }
    let h = normalize(v + l);
    let nh = saturate(dot(n, h));
    let vh = saturate(dot(v,h));
    let reflection = boundary(vh, 1. / m.surface.x);
    let metal = mix(m.albedo.rgb, vec3f(1.), schlick_edge(vh)) * gain;
    let f = mix(vec3f(reflection), metal, m.albedo.w);
    let diffuse = (1.0 - reflection) * m.albedo.rgb * ((1.0 - m.albedo.w) * INV_PI);
    let response = film_response(m, layer, dot(v, h), f, diffuse, INV_PI);
    let base = response.diffuse * (1. - transmission) + response.fresnel * gloss(nh, nv, nl, slope(m.emission.w));
    if m.surface.y <= 0.0 {
        return base;
    }
    let coat = gloss(nh, nv, nl, slope(m.surface.z));
    return mix(base, vec3f(coat), m.surface.y * boundary(vh, 1. / m.surface.w));
}

// Widen softbox edges with material slope and compensate for peak brightness.
fn panel(a: f32, x: f32, center: f32, radius: f32, feather: f32) -> f32 {
    let width = sqrt(radius * radius + a * a);
    let fade = feather + a;
    let t = saturate((width + fade - abs(x - center)) / (2.0 * fade));
    return t * t * (3.0 - 2.0 * t) * radius / width;
}

fn angular(a: f32, az: f32, center: f32, radius: f32, feather: f32) -> f32 {
    let d = abs(az - center);
    return panel(a, min(d, TURN - d), 0.0, radius, feather);
}

fn studio_room(az: f32, el: f32, a: f32) -> vec3f {
    let silver = vec3f(0.82, 0.91, 1.0);
    let silk = vec3f(1.0, 0.88, 0.71);
    let ribs = 0.5 + 0.5 * cos(36.0 * az) / (1.0 + 1300.0 * a * a);
    let room = 0.028 + 0.13 * panel(a, el, 0.14, 0.33, 0.22) * (0.25 + 0.75 * ribs);
    var light = room * silver;
    if sin(el) > 0.08 {
        let x = sin(az) / tan(el);
        let z = cos(az) / tan(el);
        let grid = 1.0 - 0.77 * panel(a, abs(sin(5.5 * z)), 0.0, 0.055, 0.048);
        light += silk * (2.1 + 1.6 * grid) * panel(a, x, -0.28, 0.78, 0.12) * panel(a, z, 0.0, 1.2, 0.22);
        light += 8.0 * silver * panel(a, x, 1.05, 0.065, 0.026) * panel(a, z, 0.0, 1.6, 0.15);
        light += 0.38 * silver * panel(a, x, -1.6, 0.28, 0.26) * panel(a, z, 0.0, 2.0, 0.22);
    }
    let tall = panel(a, el, 0.21, 0.66, 0.13);
    let scrim = angular(a, az, -0.91, 0.38, 0.09) * (0.32 + 0.68 * angular(a, az, -0.70, 0.23, 0.19));
    let flags = 1.0 - 0.91 * angular(a, az, -1.086, 0.020, 0.009) - 0.76 * angular(a, az, -0.644, 0.009, 0.006);
    light += silver * 3.3 * scrim * tall * flags;
    let strip = 1.51 + 0.32 * el * el;
    light += silk
        * tall
        * (5.1 * angular(a, az, strip, 0.051, 0.025) + 1.8 * angular(a, az, strip + 0.106, 0.012, 0.010));
    light += silver * 6.8 * angular(a, az, -2.14, 0.078, 0.018) * panel(a, el, 0.23, 0.79, 0.12);
    light += silk * 0.88 * angular(a, az, 2.54, 0.32, 0.14) * panel(a, el, 0.11, 0.49, 0.14);
    light +=
        silver * (0.25 + 1.55 * panel(a, el, 0.22, 0.023, 0.012)) * angular(a, az, 0.39, 0.22, 0.036) * tall;
    // Curved traveling reflection of an overhead ribbon in the polished shoulder.
    light += 4.4
        * silk
        * panel(a, el, 0.54 + 0.16 * cos(az * 2.0), 0.035, 0.027)
        * angular(a, az, 0.24, 1.47, 0.31);

    return light;
}

fn studio_reflection(m: Material, n: vec3f, v: vec3f, f0: vec3f, layer: vec3f) -> vec3f {
    let d = reflect(-v, n);
    var angle = 0.0;
    if d.x != 0.0 || d.z != 0.0 {
        angle = atan2(d.x, d.z);
    }
    let az = (fract((angle - globals.studio.y) / TURN + 0.5) - 0.5) * TURN;
    let el = asin(clamp(d.y, -1.0, 1.0));
    let edge = schlick_edge(dot(n, v));
    let f = mix(f0, vec3f(1.0), edge * (1.0 - m.emission.w));
    let diffuse = m.albedo.rgb * (1.0 - dielectric(m.surface.x)) * (1.0 - edge * (1.0 - m.emission.w)) * (1.0 - m.albedo.w) * 0.48;
    let response = film_response(m, layer, dot(n, v), f, diffuse, 0.48);
    var color = response.diffuse + response.fresnel * studio_room(az, el, slope(m.emission.w));
    if m.surface.y > 0.0 {
        let coat = studio_room(az, el, slope(m.surface.z));
        color = mix(color, coat, coat_weight(m, edge));
    }
    return color * globals.studio.x;
}

// Inverse-square attenuation with a finite quartic cutoff and squared
// angular ramp. The direction here runs from the surface to the light.
fn punctual_gain(light: Light, l: vec3f, r: f32) -> f32 {
    var gain = 1. / (r * r);
    if light.radiance.w > 0. {
        if r >= light.radiance.w { return 0.; }
        let x = r / light.radiance.w;
        gain *= 1. - (x*x)*(x*x);
    }
    if light.v.x > 0. {
        let t = clamp((-dot(light.u.xyz, l) - light.u.w) / light.v.x, 0., 1.);
        gain *= t*t;
    }
    return gain;
}

// Concentric square-to-disk mapping. Keep the radial coordinate separate
// so that the same azimuth can be used with either radial distribution.
fn card_disk(uv: vec2f) -> vec3f {
    let p = 2. * uv - 1.;
    if all(p == vec2f(0.)) { return vec3f(1., 0., 0.); }
    var r: f32;
    var angle: f32;
    if abs(p.x) > abs(p.y) {
        r = p.x;
        angle = (TURN / 8.) * (p.y / p.x);
    } else {
        r = p.y;
        angle = TURN / 4. - (TURN / 8.) * (p.x / p.y);
    }
    return vec3f(sign(r) * vec2f(cos(angle), sin(angle)), abs(r));
}

fn card_fraction(light: Light) -> f32 {
    return select(1., TURN / 8., light.direction.w == 2.);
}

// Coordinates in the dual basis account for skewed diameters.
fn card_contains(light: Light, area: vec3f, offset: vec3f) -> bool {
    let limit = 0.5 * dot(area, area);
    let coords = vec2f(dot(cross(offset, light.v.xyz), area),
                       dot(cross(light.u.xyz, offset), area));
    if light.direction.w == 2. {
        let disk = coords / limit;
        // Match the CPU's eight-ulp tolerance at the rim.
        return dot(disk,disk) <= 1.0000009536743164;
    }
    return all(abs(coords) <= vec2f(limit));
}

// Preview always uses per-receiver selection. The tracer can omit the
// disk proposal when no visible surface can have a small footprint.
override ADAPTIVE_CARDS: bool = true;

// A narrow beam illuminates the receiver from a disk on the emitter's
// plane. Return its normal and signed height when the disk is smaller
// than the card. Otherwise draw from the full aperture.
fn card_footprint(light: Light, area: vec3f, offset: vec3f) -> vec4f {
    if !ADAPTIVE_CARDS || light.u.w <= 0. { return vec4f(0.); }
    let size = length(area);
    let n = area / size;
    let h = dot(offset, n);
    let radius = abs(h) / light.u.w;
    if (TURN / 2.) * radius * radius < size * card_fraction(light) {
        return vec4f(n, h);
    }
    return vec4f(0.);
}

// Return (density per steradian, radiance gain). Normalizing radius by
// the footprint radius cancels the squared distance in the Jacobian.
fn beam_density(light: Light, cosine: f32, s: f32) -> vec2f {
    let weight = max(0., 1. - s);
    let amplitude = min(3. * light.u.w * light.u.w, 3.4028234e38);
    let pdf = (amplitude * INV_PI) * weight / (cosine * cosine * cosine);
    return vec2f(pdf, light.v.w * weight);
}

fn card_density(light: Light, area: vec3f, dir: vec3f, r2: f32) -> vec2f {
    let facing = dot(area, -dir);
    let projected = select(facing, abs(facing), light.radiance.w > 0.);
    if projected <= 0. { return vec2f(0.); }
    var gain = 1.;
    if light.u.w > 0. {
        let normal = normalize(area);
        let tangent = length(cross(normal, dir)) / abs(dot(normal, dir));
        gain = light.v.w * max(0., 1. - light.u.w * tangent);
    }
    return vec2f(r2 / (projected * card_fraction(light)), gain);
}

struct CardSample { dir: vec3f, distance: f32, pdf: f32, gain: f32 }

fn sample_card(light: Light, origin: vec3f, uv: vec2f) -> CardSample {
    let area = cross(light.u.xyz, light.v.xyz);
    let offset = origin - light.direction.xyz;
    let plane = card_footprint(light, area, offset);
    if any(plane.xyz != vec3f(0.)) {
        if plane.w == 0. || (plane.w < 0. && light.radiance.w == 0.) { return CardSample(); }
        let disk = card_disk(uv);
        // Invert F(s) = 3s² - 2s³. Use the expansion at the origin to
        // avoid cancellation and stay inside the zero-density outer rim.
        let x = min(disk.z * disk.z, 0.99999994);
        var s = sqrt(x / 3.) + x / 9.;
        if x >= 0.0001 { s = min(0.99999994, 0.5 - sin(asin(1. - 2. * x) / 3.)); }
        let axis = normalize(light.u.xyz);
        let radial = axis * disk.x + cross(plane.xyz, axis) * disk.y;
        let radius = abs(plane.w) / light.u.w;
        let point = (offset - plane.xyz * plane.w) + radial * (radius * s);
        if !card_contains(light, area, point) { return CardSample(); }
        // Construct the direction locally. A subpixel footprint may be
        // smaller than the precision of either world-space endpoint.
        let slope = s / light.u.w;
        let c = inverseSqrt(1. + slope * slope);
        let dir = (-sign(plane.w) * plane.xyz + radial * slope) * c;
        let density = beam_density(light, c, s);
        return CardSample(dir, abs(plane.w) / c, density.x, density.y);
    }

    var p = uv - 0.5;
    if light.direction.w == 2. {
        let disk = card_disk(uv);
        p = disk.xy * (0.5 * disk.z);
    }
    let point = light.direction.xyz + light.u.xyz * p.x + light.v.xyz * p.y;
    let delta = point - origin;
    let r2 = dot(delta, delta);
    if r2 <= 1e-20 { return CardSample(); }
    let r = sqrt(r2);
    let dir = delta / r;
    let density = card_density(light, area, dir, r2);
    return CardSample(dir, r, density.x, density.y);
}

fn shade(m: Material, n: vec3f, v: vec3f, transmission: f32, position: vec3f, layer: vec3f) -> vec3f {
    let f = dielectric(m.surface.x);
    let f0 = mix(vec3f(f), m.albedo.rgb, m.albedo.w);
    let weight = transmission * (1.0 - m.albedo.w);
    var indirect = globals.ambient.rgb * m.albedo.rgb;
    // Match Lighting::terminal for a thin pane against the viewport background.
    if weight > 0.0 {
        let reflection = boundary(saturate(dot(n,v)), 1. / m.surface.x);
        var backdrop = mix(globals.background.rgb, globals.ambient.rgb, reflection);
        if film_active(layer) {
            let coated = film_dielectric(layer, dot(n, v), vec3f(m.surface.x), m.emission.w);
            backdrop = mix(backdrop, mix(globals.background.rgb, globals.ambient.rgb, coated), layer.x);
        }
        indirect = mix(indirect, backdrop, weight);
    }
    if globals.studio.x > 0.0 {
        var reflected = studio_reflection(m, n, v, f0, layer);
        if weight > 0.0 {
            var pane = m;
            pane.albedo = vec4f(0.);
            reflected = mix(reflected, studio_reflection(pane,n,v,vec3f(f),layer), weight);
        }
        indirect += reflected;
    }
    var rgb = m.emission.rgb + indirect;
    let gain = metal_gain(m, dot(n,v), m.emission.w);
    for (var i = 0u; i < globals.counts.x; i++) {
        let light = lights[i];
        if light.direction.w > 0. {
            // Same two-point quadrature on each axis as Lighting::shade_at.
            for (var j = 0u; j < 4u; j++) {
                let uv = select(vec2f(0.21132487), vec2f(0.7886751), (vec2u(j) & vec2u(2u, 1u)) != vec2u(0u));
                let card = sample_card(light, position, uv);
                if card.pdf <= 0. || card.gain <= 0. { continue; }
                let cosine = dot(n, card.dir);
                if cosine <= 0. { continue; }
                let radiance = light.radiance.rgb * card.gain;
                rgb += brdf(m,n,v,card.dir,gain,transmission,layer) * radiance * (0.25 * cosine / card.pdf);
            }
            continue;
        }
        var l = light.direction.xyz;
        var intensity = light.radiance.rgb;
        if light.direction.w < 0. {
            let delta = l - position;
            let r = length(delta);
            if r <= 1e-10 { continue; }
            l = delta / r;
            intensity *= punctual_gain(light, l, r);
        }
        let cosine = dot(n, l);
        if cosine > 0.0 {
            rgb += brdf(m, n, v, l, gain, transmission, layer) * intensity * cosine;
        }
    }
    return rgb;
}

// Bloodshot's AgX fit and OCIO-inspired AgX Base transform. Matrix
// constructors take columns, as in glam::Mat3::from_cols.
fn agx(rgb: vec3f) -> vec3f {
    let inset = mat3x3f(
        vec3f(0.84247906, 0.04232824, 0.04237565),
        vec3f(0.0784336, 0.87846864, 0.0784336),
        vec3f(0.07922375, 0.07916613, 0.879143)
    );
    let outset = mat3x3f(
        vec3f(1.196879, -0.05289685, -0.05297164),
        vec3f(-0.09802088, 1.151903, -0.09804345),
        vec3f(-0.09902974, -0.09896118, 1.151074)
    );
    let x = saturate((log2(max(inset * rgb, vec3f(1e-7))) + vec3f(12.47393)) / 16.5);
    let top = (15.5 * x - vec3f(40.14)) * x + vec3f(31.96);
    let mid = (top * x - vec3f(6.868)) * x + vec3f(0.4298);
    let mapped = (mid * x + vec3f(0.1191)) * x - vec3f(0.00232);
    return pow(saturate(outset * mapped), vec3f(2.2));
}

fn low_channel(rgb: vec3f) -> f32 {
    return min(rgb.r, min(rgb.g, rgb.b));
}

fn channel_range(rgb: vec3f) -> f32 {
    return max(rgb.r, max(rgb.g, rgb.b)) - low_channel(rgb);
}

fn agx_ocio(rgb: vec3f) -> vec3f {
    let inset = mat3x3f(
        vec3f(0.544813, 0.14041553, 0.088811904),
        vec3f(0.37379614, 0.75414324, 0.1788851),
        vec3f(0.081390865, 0.10544121, 0.732303)
    );
    let outset = mat3x3f(
        vec3f(1.964894, -0.29930907, -0.16435644),
        vec3f(-0.85600793, 1.3263919, -0.2382074),
        vec3f(-0.10888612, -0.027082814, 1.4025638)
    );
    let c = inset * rgb;
    let x = (log2(max(c, vec3f(1e-10))) + vec3f(12.473931)) / 16.5;
    let delta = clamp(x, vec3f(-10.0), vec3f(10.0)) - vec3f(10.0 / 16.5);
    let scale = select(vec3f(0.7151983), vec3f(-0.5656756), delta < vec3f(0.0));
    let t = 2.4 * delta / scale;
    let curve = t / pow(vec3f(1.0) + t * sqrt(t), vec3f(2.0 / 3.0));
    var mapped = pow(max(scale * curve + vec3f(0.4894371), vec3f(0.0)), vec3f(2.4));

    // Restore hue, preserving the extrema of the mapped triplet.
    let pre = channel_range(c);
    let post = channel_range(mapped);
    if pre > 0.0 && post > 1e-12 {
        let hue = (c - vec3f(low_channel(c))) / pre;
        mapped = mix(hue * post + vec3f(low_channel(mapped)), mapped, 0.4);
    }
    var result = outset * mapped;
    let low = low_channel(result);
    if low < 0.0 {
        let weights = vec3f(0.21035114, 0.6497978, 0.1398511);
        let luma = dot(weights, result);
        let goal = luma + (luma - low) * (1.0 - pow(saturate(luma), 0.08));
        result -= vec3f(low);
        let lifted = dot(weights, result);
        let adjusted = lifted * (2.0 - pow(saturate(lifted), 0.08));
        if adjusted > goal {
            result *= goal / max(adjusted, 1e-12);
        }
    }
    return saturate(result);
}

fn grade(linear: vec3f) -> vec3f {
    let rgb = max(linear * globals.ambient.w, vec3f(0.0));
    if globals.studio.z == 2.0 {
        return saturate(rgb);
    }
    if globals.studio.z == 1.0 {
        return agx_ocio(rgb);
    }
    return agx(rgb);
}

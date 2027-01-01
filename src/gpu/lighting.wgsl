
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

fn schlick_edge(cosine: f32) -> f32 {
    let x = 1.0 - saturate(cosine);
    return x * x * x * x * x;
}

fn coat_weight(m: Material, edge: f32) -> f32 {
    return m.surface.y * mix(dielectric(m.surface.w), 1.0, edge);
}

fn smith(cosine: f32, a2: f32) -> f32 {
    let c2 = cosine * cosine;
    return 1.0 / (cosine + sqrt(c2 + a2 * (1.0 - c2)));
}

fn gloss(nh: f32, nv: f32, nl: f32, alpha: f32) -> f32 {
    let h2 = nh * nh;
    let a2 = alpha * alpha;
    let k = alpha / ((1.0 - h2) + h2 * a2);
    return INV_PI * (k * k) * smith(nv, a2) * smith(nl, a2);
}

fn brdf(m: Material, n: vec3f, v: vec3f, l: vec3f, f0: vec3f) -> vec3f {
    let nv = dot(n, v);
    let nl = dot(n, l);
    if nv <= 0.0 || nl <= 0.0 {
        return vec3f(0.0);
    }
    let h = normalize(v + l);
    let nh = saturate(dot(n, h));
    let edge = schlick_edge(dot(v, h));
    let f = mix(f0, vec3f(1.0), edge);
    let diffuse = (1.0 - dielectric(m.surface.x)) * (1.0 - edge) * m.albedo.rgb * ((1.0 - m.albedo.w) * INV_PI);
    let base = diffuse + f * gloss(nh, nv, nl, slope(m.emission.w));
    if m.surface.y <= 0.0 {
        return base;
    }
    let coat = gloss(nh, nv, nl, slope(m.surface.z));
    return mix(base, vec3f(coat), coat_weight(m, edge));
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

fn studio_reflection(m: Material, n: vec3f, v: vec3f, f0: vec3f) -> vec3f {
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
    var color = diffuse + f * studio_room(az, el, slope(m.emission.w));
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

fn shade(m: Material, n: vec3f, v: vec3f, transmission: f32, position: vec3f) -> vec3f {
    let f = dielectric(m.surface.x);
    let f0 = mix(vec3f(f), m.albedo.rgb, m.albedo.w);
    let weight = transmission * (1.0 - m.albedo.w);
    var indirect = globals.ambient.rgb * m.albedo.rgb;
    // Match Lighting::terminal for a thin pane against the viewport background.
    if weight > 0.0 {
        let reflection = mix(f, 1.0, schlick_edge(dot(n,v)));
        let backdrop = mix(globals.background.rgb, globals.ambient.rgb, reflection);
        indirect = mix(indirect, backdrop, weight);
    }
    if globals.studio.x > 0.0 {
        var reflected = studio_reflection(m, n, v, f0);
        if weight > 0.0 {
            var pane = m;
            pane.albedo = vec4f(0.);
            reflected = mix(reflected, studio_reflection(pane,n,v,vec3f(f)), weight);
        }
        indirect += reflected;
    }
    var diffuse = m;
    diffuse.albedo = vec4f(m.albedo.rgb * (1.0 - transmission), m.albedo.w);
    var rgb = m.emission.rgb + indirect;
    for (var i = 0u; i < globals.counts.x; i++) {
        let light = lights[i];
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
            rgb += brdf(diffuse, n, v, l, f0) * intensity * cosine;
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

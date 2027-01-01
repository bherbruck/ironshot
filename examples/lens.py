"""Generate the self-contained annular lens study using only Python's standard library.

Run python examples/lens.py. Camera and clip index 0 are authored for
144 frames at 24 frames per second. For example, from the repository root:

    ironshot examples/lens.glb --clip 0 --gltf-camera 0 --frames 144 --at 0 --trace 32 --bounces 8 --caustics 262144 --denoise -o lens.png

The light pool is produced by refraction through a two-zone glass lens.
Its exit face combines a radial profile (asphere) with a fivefold
perturbation (lathe). The receiver is a plain matte surface. Animated
rotation changes the caustic without any baked light maps.
"""

import itertools
import json
import struct
from math import atan2, cos, hypot, pi, sin, sqrt, tau
from pathlib import Path


def unit(a):
    size = hypot(*a)
    return [v / size for v in a]


def rotation(axis, angle):
    return [*(v * sin(angle / 2) for v in unit(axis)), cos(angle / 2)]


def compose(a, b):
    x, y, z, w = a
    i, j, k, s = b
    return [
        x * s + w * i + y * k - z * j,
        y * s + w * j + z * i - x * k,
        z * s + w * k + x * j - y * i,
        w * s - x * i - y * j - z * k,
    ]


def aim(direction):
    """Rotation taking a camera's +Z to the specified back vector."""
    x, y, z = direction
    return compose(rotation(Y, atan2(x, z)), rotation(X, -atan2(y, hypot(x, z))))


X, Y, Z = [1, 0, 0], [0, 1, 0], [0, 0, 1]
SUN = "KHR_lights_punctual"
GLASS = "KHR_materials_transmission"
IOR = "KHR_materials_ior"
VOLUME = "KHR_materials_volume"
EMISSION = "KHR_materials_emissive_strength"
animation = {"name": "Sweep · Six seconds", "channels": [], "samplers": []}
lighting = {"ambient": [0.12, 0.15, 0.21], "background": [0.021, 0.028, 0.046]}
scene = {"nodes": [], "name": "Annular projection", "extras": {"ironshot": lighting}}
doc = {
    "asset": {"version": "2.0", "generator": "Ironshot · lens.py"},
    "extensionsUsed": [SUN, GLASS, IOR, VOLUME, EMISSION],
    "extensions": {SUN: {"lights": []}},
    "scene": 0,
    "scenes": [scene],
    "nodes": [],
    "meshes": [],
    "materials": [],
    "cameras": [],
    "animations": [animation],
    "bufferViews": [],
    "accessors": [],
}
binary = bytearray()


def push(collection, value):
    collection.append(value)
    return len(collection) - 1


def accessor(rows, *, target=None):
    indices = target == 34963
    count = len(rows)
    width = 1 if indices else len(rows[0])
    if indices:
        data = struct.pack(f"<{count}H", *rows)
    else:
        data = struct.pack(f"<{count * width}f", *(x for row in rows for x in row))
    layout = {"buffer": 0, "byteOffset": len(binary), "byteLength": len(data)}
    if target is not None:
        layout["target"] = target
    view = push(doc["bufferViews"], layout)
    binary.extend(data)
    binary.extend(b"\0" * (-len(data) % 4))
    acc = {
        "bufferView": view,
        "count": count,
        "componentType": 5123 if indices else 5126,
        "type": ["", "SCALAR", "VEC2", "VEC3", "VEC4"][width],
    }
    if not indices:
        acc.update(min=list(map(min, zip(*rows))), max=list(map(max, zip(*rows))))
    return push(doc["accessors"], acc)


def node(name, parent=None, **properties):
    idx = push(doc["nodes"], dict(name=name, **properties))
    if parent is None:
        scene["nodes"].append(idx)
    else:
        doc["nodes"][parent].setdefault("children", []).append(idx)
    return idx


def material(name, rgb, metal, roughness, **options):
    return push(
        doc["materials"],
        dict(
            name=name,
            pbrMetallicRoughness={
                "baseColorFactor": [*rgb, 1],
                "metallicFactor": metal,
                "roughnessFactor": roughness,
            },
            **options,
        ),
    )


def surface(name, mat, positions, normals, faces, parent=None, **options):
    prim = {
        "material": mat,
        "indices": accessor(faces, target=34963),
        "attributes": {
            "POSITION": accessor(positions, target=34962),
            "NORMAL": accessor(normals, target=34962),
        },
    }
    mesh = push(doc["meshes"], {"name": name, "primitives": [prim]})
    return node(name, parent, mesh=mesh, **options)


def lathe(name, mat, profile, parent=None, n=128, **options):
    """Counterclockwise (radius, height) profile with optional analytical normals."""
    vertices, normals, indices = [], [], []

    def ring(point, normal):
        radius, y = point[:2]
        radial, up = point[2:4] or normal
        start = len(vertices)
        for i in range(n):
            c, s = cos(tau * i / n), sin(tau * i / n)
            if len(point) == 5:
                # A petal correction, proportional to r² cos(5θ).
                a = point[4] * radius
                angle = 5 * tau * i / n
                u = a * 2 * cos(angle)
                v = -a * 5 * sin(angle)
                vertices.append([radius * c, y + u * radius * 0.5, radius * s])
                normals.append(
                    unit((radial * c - up * (u * c - v * s), up, radial * s - up * (u * s + v * c)))
                )
            else:
                vertices.append([radius * c, y, radius * s])
                normals.append([radial * c, up, radial * s])
        return start

    prev = None
    for a, b in itertools.pairwise(profile):
        normal = unit([b[1] - a[1], a[0] - b[0]])
        first = prev if prev is not None and len(a) >= 4 else ring(a, normal)
        prev = ring(b, normal)
        for i in range(n):
            j = (i + 1) % n
            if a[0]:
                indices.extend([first + i, prev + i, first + j])
            if b[0]:
                indices.extend([first + j, prev + i, prev + j])
    return surface(name, mat, vertices, normals, indices, parent, **options)


def collar(name, mat, inside, outside, lo, hi, parent=None, bevel=0.008, n=None, **options):
    a, b, w = inside, outside, bevel
    n = n or (112 if outside > 0.5 else 48)
    profile = [(a, lo), (b - w, lo), (b, lo + w), (b, hi - w), (b - w, hi), (a, hi)]
    if a:
        profile.append((a, lo))
    return lathe(name, mat, profile, parent, n, **options)


def scale_marks(name, mat, r, y, count, depth, parent=None):
    vertices, normals, indices = [], [], []
    for i in range(count):
        a = tau * i / count
        width = (0.005 if i % 5 else 0.009) / r
        length = depth if i % 5 == 0 else depth * 0.5
        start = len(vertices)
        for d, t in ((0, -width), (0, width), (length, width), (length, -width)):
            vertices.append([(r + d) * cos(a + t), y, (r + d) * sin(a + t)])
            normals.append(Y)
        indices.extend(start + j for j in (0, 1, 2, 0, 2, 3))
    return surface(name, mat, vertices, normals, indices, parent)


def light(name, direction, intensity, color):
    kind = push(
        doc["extensions"][SUN]["lights"],
        {"type": "directional", "color": color, "intensity": intensity, "name": name},
    )
    return node(name, rotation=aim(direction), extensions={SUN: {"light": kind}})


def animate(target, path, keys):
    sampler = push(animation["samplers"], {"input": times, "output": accessor(keys)})
    animation["channels"].append({"sampler": sampler, "target": {"node": target, "path": path}})


# Dimensions are in common scene units. A fixed directional beam passes
# through a flat entrance window. Both rear zones focus it into rings.
tilt = 0.955
distance = 2.88
index = 1.52
axis = (-sin(tilt), cos(tilt), 0)
origin = (-1.05, distance * cos(tilt), 0)
target = origin[0] + distance * sin(tilt)


def asphere():
    # For exit surface y=f(r), refraction conserves tangential momentum.
    # q is the inward slope of a ray aimed at radius rho at y=-distance.
    # n f' = (q + f') / sqrt(1 + q^2). Integrate from the optical axis.
    profile = []
    y = -0.115

    def slope(r, y):
        rho = 0.145 if r < 0.275 else 0.515
        q = (r - rho) / (distance + y)
        return q / (index * sqrt(1 + q * q) - 1)

    for i in range(49):
        r = i / 48
        m = slope(r, y)
        profile.append((r, y, *unit((m, -1)), 0.038))
        y += slope(r + 1 / 96, y + m / 96) / 48
    profile.extend([(1, 0.155), (0.987, 0.168), (0, 0.168)])
    return profile


# Finishes in linear light.
black = material("Black anodized aluminum", (0.073, 0.092, 0.128), 0.8, 0.28)
rubber = material("Grip", (0.015, 0.019, 0.027), 0.16, 0.42)
silver = material("Satin titanium", (0.57, 0.66, 0.78), 0.93, 0.24)
brass = material("Copper alloy", (0.93, 0.32, 0.064), 0.88, 0.22)
paint = material("Ceramic marking", (0.8, 0.85, 0.86), 0.05, 0.42)
bed = material(
    "Graphite table", (0.004, 0.006, 0.012), 0.055, 0.68, extensions={IOR: {"ior": 1.085}}
)
receiver = material(
    "Ceramic receiver", (0.155, 0.19, 0.21), 0, 0.83, extensions={IOR: {"ior": 1.07}}
)
glass = material(
    "Aqua crown glass",
    (0.94, 0.995, 1),
    0,
    0,
    extensions={
        GLASS: {"transmissionFactor": 1},
        IOR: {"ior": index},
        VOLUME: {
            "thicknessFactor": 0.32,
            "attenuationDistance": 0.3,
            "attenuationColor": [0.003, 0.695, 1],
        },
    },
)


def bench():
    # A receiver disk, fine scale divisions and edge trim.
    collar("Work surface", bed, 0, 20, -0.35, -0.08, n=96)
    table = node("Target", translation=[target, 0, 0], scale=[1.58, 1, 1])
    collar("Target support", black, 0, 1.145, -0.08, -0.005, table)
    collar("Reference", receiver, 0, 1.05, -0.02, 0, table)
    collar("Registration", brass, 1.05, 1.061, -0.015, 0.0008, table, 0.002)
    scale_marks("Graduations", silver, 1.07, -0.0048, 120, 0.053, table)
    # The support sits outside the illuminated aperture and carries
    # the lens on a bearing at the end of the horizontal slide.
    h = origin[1]
    pillar = node("Column", translation=[-2.09, 0, -1.36])
    collar("Foot", black, 0, 0.48, -0.08, 0.045, pillar, 0.024)
    collar("Shim", brass, 0.17, 0.355, 0.045, 0.072, pillar)
    collar("Base", black, 0, 0.294, 0.072, 0.21, pillar, 0.018)
    collar("Slide", silver, 0, 0.142, 0.21, h + 0.06, pillar)
    collar("Clamp", black, 0, 0.205, 0.235, 0.69, pillar, 0.012)
    collar("Bushing", brass, 0, 0.188, 0.69, 0.74, pillar)
    collar("Stop", black, 0, 0.17, 0.74, 0.78, pillar)
    collar("Lock", black, 0, 0.179, h - 0.32, h + 0.16, pillar, 0.016)
    collar("Sleeve", silver, 0, 0.162, h + 0.16, h + 0.19, pillar)
    collar("Cap", black, 0, 0.15, h + 0.19, h + 0.24, pillar, 0.012)
    collar(
        "X slide",
        black,
        0,
        0.123,
        0.1,
        1.02,
        pillar,
        translation=[0, h, 0],
        rotation=rotation(Z, -pi / 2),
    )
    collar(
        "Trim",
        brass,
        0,
        0.138,
        0.19,
        0.234,
        pillar,
        translation=[0, h, 0],
        rotation=rotation(Z, -pi / 2),
    )
    for x in (0, 1.04):
        pivot = node("Pivot", pillar, translation=[x, h, 0], rotation=rotation(X, pi / 2))
        collar("Pivot seat", black, 0, 0.18, -0.172, 0.176, pivot, 0.012)
        if x:
            continue
        collar("Pivot washer", brass, 0, 0.14, 0.176, 0.206, pivot, 0.006)
        collar("Socket", silver, 0, 0.104, 0.206, 0.245, pivot, 0.007)
        collar("Hex", rubber, 0, 0.057, 0.245, 0.247, pivot, 0.0005, n=6)
    for i in range(4):
        a = tau * (i + 0.33) / 4
        bolt = node("Bolt", pillar, translation=[0.418 * cos(a), 0.045, 0.418 * sin(a)])
        collar("Seat", silver, 0, 0.037, 0, 0.012, bolt, 0.003, n=32)
        collar("Socket", rubber, 0, 0.022, 0.012, 0.014, bolt, 0.0006, n=6)


def flutes(parent):
    """Cut a repeating V groove across the anodized focusing sleeve."""
    vertices, normals, indices = [], [], []
    count = 108
    for i in range(count):
        for j in range(2):
            a, b = (tau * (i + t / 2) / count for t in (j, j + 1))
            radii = [1.108, 1.129] if j == 0 else [1.129, 1.108]
            (x, z), (u, v) = [(r * cos(t), r * sin(t)) for t, r in zip((a, b), radii)]
            start = len(vertices)
            vertices.extend([(x, -0.106, z), (x, 0.074, z), (u, 0.074, v), (u, -0.106, v)])
            normals.extend([unit((v - z, 0, x - u))] * 4)
            indices.extend(start + n for n in (0, 1, 2, 0, 2, 3))
    surface("Fluted sleeve", black, vertices, normals, indices, parent)


def instrument():
    pivot = node("Goniometer", translation=origin, rotation=rotation(Z, tilt))
    collar("Trunnion", silver, 0, 0.116, -1.52, -1.116, pivot, rotation=rotation(X, pi / 2))
    head = node("Optical cell", pivot)
    lathe("Dual zone axicon", glass, asphere(), head, n=160)
    lathe(
        "Barrel",
        black,
        [
            (0.974, -0.21),
            (1.075, -0.21),
            (1.095, -0.19),
            (1.095, 0.193),
            (1.084, 0.208),
            (0.983, 0.208),
            (0.974, 0.199),
            (0.974, 0.17),
            (1.001, 0.17),
            (1.001, -0.185),
            (0.974, -0.185),
            (0.974, -0.21),
        ],
        head,
    )
    collar("Retaining ring", brass, 0.98, 1.029, 0.208, 0.229, head, 0.006)
    collar("Black seal", rubber, 0.972, 0.986, 0.176, 0.208, head, 0.003)
    collar("Front chamfer", silver, 1.079, 1.109, 0.149, 0.19, head, 0.006)
    collar("Rear chamfer", brass, 1.08, 1.108, -0.195, -0.15, head, 0.006)
    collar("Grip band", rubber, 1.08, 1.113, -0.12, 0.092, head, 0.011)
    flutes(head)
    collar("Barrel edge", brass, 1.095, 1.122, 0.098, 0.124, head, 0.005)
    scale_marks("Angle scale", paint, 1.04, 0.2085, 144, 0.039, head)
    return pivot, head


def reflector(name, direction, offset, w, h, power, tint, roll=0):
    mat = material(
        name,
        (0.03, 0.03, 0.03),
        0,
        0.2,
        emissiveFactor=tint,
        extensions={EMISSION: {"emissiveStrength": power}},
    )
    center = [o + v * offset for o, v in zip(origin, unit(direction))]
    surface(
        name,
        mat,
        [(-w, -h, 0), (w, -h, 0), (w, h, 0), (-w, h, 0)],
        [Z] * 4,
        [0, 1, 2, 0, 2, 3],
        translation=center,
        rotation=compose(aim([-a for a in direction]), rotation(Z, roll)),
    )


def cards():
    reflector("Strip A", (-0.59, 0.39, -0.82), 6.0, 0.085, 1.75, 3.5, [0.6, 0.81, 1], 1.08)
    reflector("Strip B", (-0.58, 0.35, -0.82), 6.0, 0.024, 1.75, 4.8, [0.62, 0.87, 1], 1.08)
    reflector("Edge", (0.95, 0.35, 1), 6, 0.25, 1.6, 15, [1, 0.8, 0.65], -0.9)
    reflector("Skylight", (0.15, 1, 0.2), 4, 2, 0.35, 3.6, [0.7, 0.82, 1])


def rig(pivot, head):
    phase = [tau * i / 144 for i in range(145)]
    light("Sun", axis, 10.5, [1, 0.98, 0.94])
    light("Cobalt rim", (0.8, 0.4, -1), 0.96, [0.4, 0.71, 1])
    light("Warm fill", (-0.34, 0.2, 1), 0.65, [1, 0.68, 0.35])
    lens = push(
        doc["cameras"],
        {
            "name": "Projection",
            "type": "perspective",
            "perspective": {"yfov": 0.428, "znear": 0.1, "zfar": 60, "aspectRatio": 16 / 9},
        },
    )
    eyes = [(-3.8 + 0.56 * sin(a), 5.1 + 0.22 * sin(2 * a), 7.12 + 0.25 * sin(a)) for a in phase]
    looks = [aim((x - 0.09, y - 0.966, z)) for x, y, z in eyes]
    camera = node("Projection", camera=lens, translation=eyes[0], rotation=looks[0])
    animate(camera, "translation", eyes)
    animate(camera, "rotation", looks)
    animate(pivot, "rotation", [rotation(Z, tilt + 0.065 * sin(a)) for a in phase])
    animate(head, "rotation", [rotation(Y, a) for a in phase])


def save(path):
    doc["buffers"] = [{"byteLength": len(binary)}]
    meta = json.dumps(doc, separators=(",", ":"), ensure_ascii=False).encode()
    meta += b" " * (-len(meta) % 4)
    path.write_bytes(
        struct.pack("<4sIII4s", b"glTF", 2, 28 + len(meta) + len(binary), len(meta), b"JSON")
        + meta
        + struct.pack("<I4s", len(binary), b"BIN\0")
        + binary
    )


if __name__ == "__main__":
    times = accessor([(i / 24,) for i in range(145)])
    bench()
    rig(*instrument())
    cards()
    save(Path(__file__).with_name("lens.glb"))

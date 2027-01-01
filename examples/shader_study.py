"""Generate a six-second, 24 fps rotary control study in Blender 4.2.

blender -b -t 6 --python examples/shader_study.py -- --output study.blend --preview study.png
blender -b study.blend --python scripts/export_shader.py -- --output study.glb --material Patina --size 512

Pass --animate to both commands to export a looping enamel cycle.
The dial face has a planar UV map with its own texture space. All other surfaces
use constant materials. The studio uses area lights for the Blender still.
"""
import argparse
import sys
from itertools import accumulate
from math import cos, dist, radians, sin, tau
from pathlib import Path

import bpy
from mathutils import Vector


def alloy(name, color, metal, rough):
    material = bpy.data.materials.new(name)
    material.diffuse_color = (*color, 1)
    material.use_nodes = True
    shader = material.node_tree.nodes.get("Principled BSDF")
    shader.inputs["Base Color"].default_value = material.diffuse_color
    shader.inputs["Metallic"].default_value = metal
    shader.inputs["Roughness"].default_value = rough
    return material


def animate_enamel(mapping, stops):
    """Orbit the noise volume while cycling through six mineral palettes."""
    # Pigments run from dark inclusions to pale highlights. The narrow
    # fifth stop supplies the contrasting flecks of metal.
    turquoise = [tuple(stop.color[:3]) for stop in stops]
    lapis = [
        (0.003, 0.007, 0.035), (0.009, 0.042, 0.214), (0.021, 0.118, 0.418),
        (0.058, 0.213, 0.516), (0.88, 0.56, 0.135), (0.17, 0.44, 0.68), (0.38, 0.66, 0.79),
    ]
    amethyst = [
        (0.018, 0.005, 0.032), (0.113, 0.023, 0.193), (0.263, 0.07, 0.352),
        (0.33, 0.108, 0.41), (0.89, 0.52, 0.41), (0.463, 0.24, 0.54), (0.71, 0.57, 0.8),
    ]
    garnet = [
        (0.025, 0.002, 0.007), (0.202, 0.009, 0.031), (0.428, 0.036, 0.049),
        (0.52, 0.067, 0.05), (0.92, 0.61, 0.19), (0.66, 0.19, 0.10), (0.92, 0.39, 0.23),
    ]
    amber = [
        (0.044, 0.009, 0.002), (0.28, 0.07, 0.008), (0.59, 0.244, 0.016),
        (0.68, 0.33, 0.039), (1.0, 0.86, 0.48), (0.72, 0.43, 0.088), (0.9, 0.68, 0.23),
    ]
    jade = [
        (0.003, 0.015, 0.011), (0.014, 0.121, 0.047), (0.081, 0.298, 0.084),
        (0.117, 0.34, 0.089), (0.84, 0.61, 0.14), (0.241, 0.444, 0.122), (0.57, 0.68, 0.29),
    ]
    palettes = [turquoise, lapis, amethyst, garnet, amber, jade, turquoise]
    location = mapping.inputs["Location"]
    for i, palette in enumerate(palettes):
        frame = i * 24
        angle = (i % 6) * tau / 6
        location.default_value = (0.13 * sin(angle), 0.32 * (1 - cos(angle)), 0.18 * sin(angle))
        location.keyframe_insert(data_path="default_value", frame=frame)
        for stop, pigment in zip(stops, palette, strict=True):
            stop.color = (*pigment, 1)
            stop.keyframe_insert(data_path="color", frame=frame)

    # Match both position and velocity through the seam. Cycles modifiers
    # make Blender compute Bézier handles from the adjacent loop as well.
    action = mapping.id_data.animation_data.action
    action.name = "Mineral cycle"
    for curve in action.fcurves:
        curve.modifiers.new("CYCLES")
        for point in curve.keyframe_points:
            point.interpolation = "BEZIER"
            point.handle_left_type = point.handle_right_type = "AUTO_CLAMPED"


def patina(animate=False):
    material = alloy("Patina", (0.025, 0.24, 0.26), 0.58, 0.39)
    graph = material.node_tree
    shader = graph.nodes.get("Principled BSDF")
    shader.location = (480, 220)
    graph.nodes.get("Material Output").location = (800, 220)

    def node(kind, x, y):
        item = graph.nodes.new("ShaderNode" + kind)
        item.location = (x, y)
        return item

    uv = node("TexCoord", -750, 200)
    mapping = node("Mapping", -520, 200)
    mapping.vector_type = "POINT"
    mapping.inputs["Scale"].default_value = (0.78, 2.85, 1)
    noise = node("TexNoise", -290, 200)
    noise.noise_dimensions = "3D"
    noise.noise_type = "FBM"
    noise.normalize = True
    noise.inputs["Scale"].default_value = 9
    noise.inputs["Detail"].default_value = 4
    noise.inputs["Roughness"].default_value = 0.57
    ramp = node("ValToRGB", -30, 340)
    ramp.color_ramp.interpolation = "LINEAR"
    stops = ramp.color_ramp.elements
    stops[0].position = 0.31
    stops[0].color = (0.003, 0.018, 0.033, 1)
    stops[1].position = 0.68
    stops[1].color = (0.18, 0.51, 0.39, 1)
    stops.new(0.49).color = (0.008, 0.105, 0.128, 1)
    stops.new(0.56).color = (0.021, 0.20, 0.19, 1)

    stops.new(0.617).color = (0.025, 0.23, 0.20, 1)
    stops.new(0.626).color = (0.71, 0.38, 0.12, 1)
    stops.new(0.638).color = (0.038, 0.33, 0.29, 1)

    spread = node("Math", -30, 10)
    spread.operation = "MULTIPLY"
    spread.inputs[1].default_value = 0.4
    offset = node("Math", 170, 10)
    offset.operation = "ADD"
    offset.inputs[1].default_value = 0.19
    link = graph.links.new
    link(uv.outputs["UV"], mapping.inputs["Vector"])
    link(mapping.outputs["Vector"], noise.inputs["Vector"])
    link(noise.outputs["Fac"], ramp.inputs["Fac"])
    link(ramp.outputs["Color"], shader.inputs["Base Color"])
    link(noise.outputs["Fac"], spread.inputs[0])
    link(spread.outputs[0], offset.inputs[0])
    link(offset.outputs[0], shader.inputs["Roughness"])
    if animate:
        animate_enamel(mapping, stops)
    return material


def add(name, data, parent=None):
    obj = bpy.data.objects.new(name, data)
    bpy.context.scene.collection.objects.link(obj)
    obj.parent = parent
    return obj


def part(parent, name, surface, vertices, faces, uv=None):
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(vertices, [], faces)
    mesh.materials.append(surface)
    tex = mesh.uv_layers.new(name="UVMap")
    if uv is None:
        # Flat index markings.
        uv = [(vertices[i][0] / 5 + 0.5, vertices[i][1] / 5 + 0.5)
              for face in faces for i in face]
    for loop, coord in zip(mesh.loops, uv, strict=True):
        tex.data[loop.index].uv = coord
    mesh.update()
    return add(name, mesh, parent)


def lathe(parent, name, surface, profile, segments=128, flutes=0):
    """Walk from bottom to top on the outside, then down on the inside."""
    # UV seams at the angular origin and the inner edge of the underside.
    lengths = [dist(a, b) for a, b in zip(profile, profile[1:] + profile[:1])]
    arc = list(accumulate(lengths, initial=0))
    vertices, faces, uv = [], [], []
    for j, (radius, height) in enumerate(profile):
        v0, v1 = arc[j] / arc[-1], arc[j + 1] / arc[-1]
        for i in range(segments):
            r = radius - (flutes if i % 2 and j in (1, 2) else 0)
            a = tau * i / segments
            vertices.append((r * cos(a), r * sin(a), height))
            k = j * segments
            m = ((j + 1) % len(profile)) * segments
            n = (i + 1) % segments
            faces.append((k + i, k + n, m + n, m + i))
            u0, u1 = i / segments, (i + 1) / segments
            uv.extend([(u0, v0), (u1, v0), (u1, v1), (u0, v1)])
    obj = part(parent, name, surface, vertices, faces, uv)
    if not flutes:
        for poly in obj.data.polygons:
            poly.use_smooth = True
        obj.data.set_sharp_from_angle(angle=radians(24))
    return obj


def disk(parent, surface):
    # A convex face with a slight crown. Projecting from above keeps the
    # noise continuous across the rotation axis and the full circumference.
    vertices = [(0, 0, 1.255)]
    faces = []
    radius = 1.385
    rings = [(0.46, 1.252), (0.96, 1.238), (1.345, 1.219), (radius, 1.204)]
    for j, (r, z) in enumerate(rings):
        for i in range(128):
            a = tau * i / 128
            vertices.append((r * cos(a), r * sin(a), z))
            k = j * 128 + 1
            n = (i + 1) % 128
            if j == 0:
                faces.append((0, k + i, k + n))
            else:
                faces.append((k + i - 128, k + i, k + n, k + n - 128))
    rim = len(vertices) - 128
    # The exposed face occupies the full inscribed circle. Pack the skirt
    # and underside into unused corners to keep every UV triangle usable.
    top = [(x / (2 * radius) + 0.5, y / (2 * radius) + 0.5) for x, y, _ in vertices]
    uv = [top[i] for face in faces for i in face]
    vertices.extend((x, y, 1.14) for x, y, _ in vertices[rim:])
    for i in range(128):
        a, b = rim + i, rim + (i + 1) % 128
        faces.append((a + 128, b + 128, b, a))
        u0, u1 = i * 0.25 / 128, (i + 1) * 0.25 / 128
        uv.extend([(u0, 0), (u1, 0), (u1, 0.025), (u0, 0.025)])
    faces.append(tuple(reversed(range(rim + 128, rim + 256))))
    uv.extend((0.94 + x * 0.04, 0.94 - y * 0.04) for x, y, _ in reversed(vertices[rim + 128:]))
    obj = part(parent, "Dial", surface, vertices, faces, uv)
    for poly in obj.data.polygons:
        poly.use_smooth = True
    obj.data.set_sharp_from_angle(angle=radians(36))

def index_marks(parent, color):
    # Major graduations are twice as long as the intervening marks.
    vertices, faces = [], []
    for i in range(60):
        major = i % 5 == 0
        tip = 1.959 if major else 2.126
        half = 0.029 if major else 0.011
        a = i * tau / 60
        k = len(vertices)
        for x, y in [(-half, tip), (half, tip), (half, 2.266), (-half, 2.266)]:
            vertices.append((x * cos(a) - y * sin(a), y * cos(a) + x * sin(a), 0.563))
        faces.append((k, k + 1, k + 2, k + 3))
    part(parent, "Minute track", color, vertices, faces)


def build_dial(parent, animate=False):
    carbon = alloy("Graphite", (0.032, 0.045, 0.058), 0.64, 0.32)
    rubber = alloy("Seal", (0.008, 0.011, 0.016), 0.05, 0.53)
    brass = alloy("Rose brass", (0.92, 0.461, 0.234), 0.90, 0.24)
    steel = alloy("Titanium", (0.41, 0.49, 0.54), 0.88, 0.23)
    ivory = alloy("Ivory", (0.96, 0.907, 0.78), 0.05, 0.29)
    orange = alloy("Vermilion", (1, 0.131, 0.012), 0.10, 0.32)

    def ring(name, material, profile, **kwargs):
        return lathe(parent, name, material, profile, **kwargs)

    ring("Back", rubber, [(2.25, 0), (2.32, 0.07), (2.32, 0.2), (0.1, 0.2), (0.1, 0)])
    ring("Base", carbon, [(2.385, 0.1), (2.445, 0.16), (2.445, 0.4),
                          (2.395, 0.45), (0.07, 0.45), (0.07, 0.1)])
    ring("Incision", rubber, [(2.447, 0.352), (2.447, 0.366), (2.42, 0.366), (2.42, 0.352)])
    ring("Gasket", brass, [(2.448, 0.207), (2.448, 0.249), (2.42, 0.249), (2.42, 0.207)])
    ring("Bezel", steel, [(2.382, 0.45), (2.382, 0.49), (2.312, 0.56),
                          (2.302, 0.56), (2.302, 0.45)])
    ring("Scale", carbon, [(2.303, 0.45), (2.303, 0.56), (1.929, 0.56),
                           (1.9, 0.531), (1.9, 0.45)])
    index_marks(parent, ivory)
    ring("Clearance", rubber, [(1.9, 0.45), (1.9, 0.474), (0.03, 0.474), (0.03, 0.45)])
    ring("Grip", brass, [(1.775, 0.513), (1.845, 0.583), (1.845, 1.012),
                         (1.775, 1.082), (1.56, 1.082), (1.56, 0.513)],
         segments=256, flutes=0.055)
    ring("Collar", carbon, [(1.759, 1.082), (1.759, 1.114), (1.692, 1.181),
                            (1.468, 1.181), (1.434, 1.147), (1.434, 1.082)])
    ring("Chamfer", steel, [(1.728, 1.146), (1.69, 1.184), (1.675, 1.184), (1.675, 1.146)])
    ring("Inlay seat", brass, [(1.434, 1.082), (1.434, 1.17), (1.398, 1.206),
                               (1.377, 1.206), (1.377, 1.082)])
    ring("Spindle", rubber, [(1.596, 0.451), (1.596, 1.13), (0.025, 1.13), (0.025, 0.451)])
    disk(parent, patina(animate))

    # A flush dark medallion and three diagonal inlaid bars at the spindle.
    ring("Medallion", carbon, [(0.407, 1.238), (0.407, 1.257), (0.381, 1.276),
                               (0.001, 1.276), (0.001, 1.238)], segments=80)
    ring("Ferrule", brass, [(0.426, 1.246), (0.426, 1.258), (0.412, 1.264),
                            (0.398, 1.264), (0.398, 1.246)], segments=80)
    collection = []
    for x, lower, upper in [(-0.13, -0.1, 0.145), (0, -0.185, 0.185), (0.13, -0.145, 0.1)]:
        for y, dx in [(lower, -0.034), (lower, 0.034), (upper, 0.034), (upper, -0.034)]:
            collection.append((x + dx + 0.55 * y, y, 1.278))
    seal = part(parent, "Studio mark", ivory, collection,
                [(i, i + 1, i + 2, i + 3) for i in range(0, 12, 4)])
    seal.rotation_euler.z = radians(120)
    # A tapered radial pointer and its white inlay sit on the outer shoulder.
    part(parent, "Pointer", orange,
         [(-0.090, 1.473, 1.186), (0.090, 1.473, 1.186), (0, 1.67, 1.186)], [(0, 1, 2)])
    part(parent, "Sight", ivory,
         [(-0.026, 1.476, 1.187), (0.026, 1.476, 1.187), (0, 1.602, 1.187)], [(0, 1, 2)])


def studio(scene):
    target = Vector((0, 0, 0.13))

    def place(name, data, location):
        obj = add(name, data)
        obj.location = location
        obj.rotation_euler = (target - obj.location).to_track_quat("-Z", "Y").to_euler()
        return obj

    scene.camera = place("Hero", bpy.data.cameras.new("Hero"), (0, -10.2, 10.75))
    scene.camera.data.lens = 61
    scene.camera.data.clip_start = 0.1
    scene.camera.data.clip_end = 100
    for name, location, power, w, h, rgb in [
        ("Softbox", (-4, -3, 6), 650, 4.5, 3.2, (1, 0.92, 0.83)),
        ("Edge", (3, 3, 4), 450, 0.9, 5, (0.68, 0.85, 1)),
        ("Strip", (4, -3, 1.1), 200, 1.8, 4, (1, 0.80, 0.64)),
    ]:
        lamp = bpy.data.lights.new(name, "AREA")
        lamp.energy, lamp.color, lamp.shape = power, rgb, "RECTANGLE"
        lamp.size, lamp.size_y = w, h
        place(name, lamp, location)
    scene.world = bpy.data.worlds.new("Slate")
    scene.world.color = (0.012, 0.016, 0.026)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--preview", type=Path)
    parser.add_argument("--animate", action="store_true",
                        help="animate the noise coordinates and six enamel palettes")
    args = parser.parse_args(sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else [])
    if args.output.suffix.lower() != ".blend":
        parser.error("--output should end in .blend")
    if args.preview and args.preview.suffix.lower() != ".png":
        parser.error("--preview should end in .png")
    if not bpy.app.background:
        parser.error("run this generator in a fresh Blender background process with -b")
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    # The exported clip includes a duplicate seam key at t = 6 s.
    scene.frame_start, scene.frame_end = 0, 144
    scene.render.fps = 24
    root = add("Controller", None)
    build_dial(root, animate=args.animate)
    for frame, angle in [(0, -120), (144, -480)]:
        root.rotation_euler.z = radians(angle)
        root.keyframe_insert(data_path="rotation_euler", index=2, frame=frame)
    action = root.animation_data.action
    action.name = "Turntable"
    for curve in action.fcurves:
        for key in curve.keyframe_points:
            key.interpolation = "LINEAR"
    scene.frame_set(0)
    studio(scene)
    scene.render.engine = "CYCLES"
    scene.cycles.samples = 12
    scene.cycles.use_denoising = True
    scene.render.resolution_x, scene.render.resolution_y = 960, 540
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "PNG"
    bpy.context.preferences.filepaths.save_version = 0
    bpy.ops.wm.save_as_mainfile(filepath=str(args.output.resolve()), compress=True)
    if args.preview:
        scene.render.filepath = str(args.preview.resolve())
        bpy.ops.render.render(write_still=True)


if __name__ == "__main__":
    main()

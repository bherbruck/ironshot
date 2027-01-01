"""Private Blender worker for Ironshot. Only the Rust host writes the job files."""
import json
import math
import sys
from pathlib import Path

import bpy
from mathutils import Matrix, Vector

ROOT = Path(__file__).resolve().parent


def attach(data, name):
    obj = bpy.data.objects.new(name, data)
    bpy.context.scene.collection.objects.link(obj)
    return obj


def device(scene, use_gpu):
    scene.cycles.device = "CPU"
    if not use_gpu:
        return "CPU"
    prefs = bpy.context.preferences.addons["cycles"].preferences
    for backend in ("OPTIX", "METAL", "HIP", "ONEAPI", "CUDA"):
        try:
            prefs.compute_device_type = backend
            devices = prefs.get_devices_for_type(backend)
        except (TypeError, ValueError):
            continue
        active = []
        for dev in devices:
            dev.use = dev.type == backend
            if dev.use:
                active.append(dev.name)
        if active:
            scene.cycles.device = "GPU"
            return backend + " " + ", ".join(active)
    raise RuntimeError("Cycles found no compatible compute device. Omit --gpu for CPU.")


def camera(scene, job):
    index = job.get("animated_camera")
    if index is None:
        data = bpy.data.cameras.new("Ironshot lens")
        obj = attach(data, "Camera")
        f = Vector(job["forward"]).normalized()
        r = f.cross(Vector(job["up"])).normalized()
        obj.matrix_world = Matrix((r, r.cross(f), -f)).transposed().to_4x4()
        obj.location = job["eye"]
    else:
        obj = next(o for o in scene.objects if o.type == "CAMERA" and o.get("ironshot_camera") == index)
        data = obj.data
    data.clip_start = job["near"]
    data.clip_end = job["far"]
    data.sensor_fit = "VERTICAL"
    if job["ortho"]:
        data.type = "ORTHO"
        data.ortho_scale = job["extent"]
    else:
        data.lens = data.sensor_height / job["extent"]
        if job["radius"] > 0:
            data.dof.use_dof = True
            data.dof.focus_distance = job["focus"]
            data.dof.aperture_fstop = data.lens * 0.001 / (2 * job["radius"])
    scene.camera = obj


def lighting(scene, j):
    world = bpy.data.worlds.new("Ironshot environment")
    scene.world = world
    world.use_nodes = True
    tree = world.node_tree
    node, link = tree.nodes.new, tree.links.new
    mix = node("ShaderNodeMixRGB")
    mix.inputs[1].default_value = (*j["ambient"], 1)
    mix.inputs[2].default_value = (*j["background"], 1)
    link(node("ShaderNodeLightPath").outputs["Is Camera Ray"], mix.inputs[0])
    if j["dome"]:
        env = node("ShaderNodeTexEnvironment")
        env.image = bpy.data.images.load(str(ROOT / "world.exr"))
        link(env.outputs[0], mix.inputs[1])
    link(mix.outputs[0], tree.nodes.get("Background").inputs[0])
    for direction, rgb in j["suns"]:
        sun = bpy.data.lights.new("Sun", type="SUN")
        sun.angle = 0
        sun.energy = max(rgb) or 1
        sun.color = [v / sun.energy for v in rgb]
        attach(sun, "Sun").rotation_euler = Vector(direction).to_track_quat("Z", "Y").to_euler()
    for lamp in j["punctual"]:
        cone = lamp["cone"]
        kind = "SPOT" if cone else "POINT"
        light = bpy.data.lights.new(kind.title(), type=kind)
        obj = attach(light, kind.title())
        obj.location = lamp["position"]
        light.shadow_soft_size = 0
        power = max(lamp["intensity"]) or 1
        light.color = [x / power for x in lamp["intensity"]]
        light.energy = 4 * math.pi * power
        if lamp["range"] is not None:
            light.use_custom_distance = True
            light.cutoff_distance = lamp["range"]
        if cone:
            direction, inner, outer = cone
            obj.rotation_euler = Vector(direction).to_track_quat("-Z", "Y").to_euler()
            light.spot_size = 2 * outer
            light.spot_blend = 1 - math.cos(outer) / max(math.cos(inner), 1e-8)
    for panel in j["areas"]:
        area_light(panel)
    if j["shadow_caustics"]:
        # MNEE is a property of native lamps, including both faces of a
        # two-sided area light. Mesh emitters have no corresponding switch.
        for obj in scene.objects:
            if obj.type == "LIGHT":
                obj.data.cycles.is_caustics_light = True


def area_light(panel):
    u, v = Vector(panel["u"]), Vector(panel["v"])
    normal = u.cross(v)
    area = normal.length
    if panel["ellipse"]:
        # An orthogonal change of basis on the unit disk preserves the entire
        # ellipse, even when the two input diameters aren't perpendicular.
        theta = 0.5 * math.atan2(2 * u.dot(v), u.length_squared - v.length_squared)
        u = math.cos(theta) * u + math.sin(theta) * v
        area *= math.pi / 4
    elif abs(u.dot(v)) > 1e-6 * u.length * v.length:
        # Cycles AREA lamps cannot shear. Keep all four vertices in this case.
        sheared_card(panel, u, v)
        return

    light = bpy.data.lights.new("Softbox", type="AREA")
    light.shape = "ELLIPSE" if panel["ellipse"] else "RECTANGLE"
    light.size = u.length
    light.size_y = normal.length / u.length
    light.spread = panel["spread"]
    if hasattr(light, "normalize"):
        light.normalize = True
    # Cycles normalizes the angular lobe. Its power is total flux per face.
    power = max(panel["rgb"])
    light.energy = math.pi * area * power
    light.color = [x / (power or 1) for x in panel["rgb"]]
    x = u.normalized()
    z = -normal.normalized()  # A Blender area light emits along local -Z.
    for axis in (z, -z) if panel["two_sided"] else (z,):
        obj = attach(light, "Softbox")
        obj.matrix_world = Matrix((x, axis.cross(x), axis)).transposed().to_4x4()
        obj.location = panel["center"]
        obj.visible_camera = False


def sheared_card(panel, u, v):
    center = Vector(panel["center"])
    corners = [center + (a * u + b * v) / 2 for a, b in ((-1, -1), (1, -1), (1, 1), (-1, 1))]
    mesh = bpy.data.meshes.new("Light card")
    mesh.from_pydata(corners, [], [(0, 1, 2, 3)])
    obj = attach(mesh, "Softbox")
    obj.visible_camera = obj.visible_shadow = False
    mat = bpy.data.materials.new("Emitter")
    mesh.materials.append(mat)
    mat.use_nodes = True
    tree = mat.node_tree
    node, link = tree.nodes.new, tree.links.new
    emission = node("ShaderNodeEmission")
    emission.inputs[0].default_value = (*panel["rgb"], 1)
    geometry = node("ShaderNodeNewGeometry")
    if panel["spread"] < math.pi:
        gain = spread_gain(tree, geometry, *panel["profile"])
        link(gain, emission.inputs["Strength"])
    surface = emission.outputs[0]
    if not panel["two_sided"]:
        mix = node("ShaderNodeMixShader")
        link(geometry.outputs["Backfacing"], mix.inputs[0])
        link(surface, mix.inputs[1])
        link(node("ShaderNodeBsdfTransparent").outputs[0], mix.inputs[2])
        surface = mix.outputs[0]
    link(surface, tree.nodes.get("Material Output").inputs[0])


def spread_gain(tree, geometry, cotangent, peak):
    # Reproduce Cycles' normalized tangent falloff on a mesh emitter.
    def math_node(operation, *args):
        node = tree.nodes.new("ShaderNodeMath")
        node.operation = operation
        for arg, socket in zip(args, node.inputs):
            if isinstance(arg, (int, float)):
                socket.default_value = arg
            else:
                tree.links.new(arg, socket)
        return node.outputs[0]

    def directions(operation):
        node = tree.nodes.new("ShaderNodeVectorMath")
        node.operation = operation
        tree.links.new(geometry.outputs["Incoming"], node.inputs[0])
        tree.links.new(geometry.outputs["Normal"], node.inputs[1])
        return node.outputs

    # The cross product resolves narrow cones where the cosine rounds to one.
    sine = tree.nodes.new("ShaderNodeVectorMath")
    sine.operation = "LENGTH"
    tree.links.new(directions("CROSS_PRODUCT")["Vector"], sine.inputs[0])
    cosine = math_node("ABSOLUTE", directions("DOT_PRODUCT")["Value"])
    tangent = math_node("DIVIDE", sine.outputs["Value"], math_node("MAXIMUM", cosine, 1e-12))
    falloff = math_node("SUBTRACT", 1.0, math_node("MULTIPLY", tangent, cotangent))
    return math_node("MULTIPLY", math_node("MAXIMUM", falloff, 0.0), peak)


def surfaces(j):
    for obj in list(bpy.context.scene.objects):
        if obj.type != "MESH" or not obj.active_material:
            continue
        key = str(obj.get("ironshot_id", obj.name.split()[-1]))
        m = j["materials"].get(key)
        if not m:
            continue
        if j["shadow_caustics"]:
            # Use the original material factor, since a transmission map can
            # connect a texture to the Principled socket and hide its value.
            obj.cycles.is_caustics_caster = m["caustics_caster"]
            obj.cycles.is_caustics_receiver = not m["caustics_caster"]
        slot = obj.material_slots[0]
        mat = slot.material.copy()
        slot.link = "OBJECT"
        slot.material = mat
        tree = mat.node_tree
        shader = next(n for n in tree.nodes if n.type == "BSDF_PRINCIPLED")
        for name, value in (
            ("Coat Weight", m["coat"]), ("Coat Roughness", m["coat_roughness"]),
            ("Coat IOR", m["coat_ior"]), ("Subsurface Weight", m["subsurface"]),
            ("Anisotropic IOR Level", abs(m["anisotropy"])),
            ("Anisotropic Rotation", 0.25 if m["anisotropy"] < 0 else 0),
        ):
            if name in shader.inputs:
                shader.inputs[name].default_value = value
        node, link = tree.nodes.new, tree.links.new
        volume = None
        density = max(m["absorption"])
        if density > 0:
            absorb = node("ShaderNodeVolumeAbsorption")
            absorb.inputs["Density"].default_value = density
            absorb.inputs["Color"].default_value = tuple(1 - x / density for x in m["absorption"]) + (1,)
            volume = absorb.outputs[0]
        if m["scatter"] > 0:
            scatter = node("ShaderNodeVolumeScatter")
            scatter.inputs["Color"].default_value = (1, 1, 1, 1)
            scatter.inputs["Density"].default_value = m["scatter"]
            scatter.inputs["Anisotropy"].default_value = m["phase"]
            if volume:
                add = node("ShaderNodeAddShader")
                link(volume, add.inputs[0])
                link(scatter.outputs[0], add.inputs[1])
                volume = add.outputs[0]
            else:
                volume = scatter.outputs[0]
        if volume:
            out = next(n for n in tree.nodes if n.type == "OUTPUT_MATERIAL")
            link(volume, out.inputs["Volume"])


def run(j):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    print("IRONSHOT_DEVICE", device(scene, j["gpu"]), flush=True)
    scene.cycles.samples = j["samples"]
    scene.cycles.seed = j["seed"]
    scene.cycles.use_adaptive_sampling = j["adaptive"]
    scene.cycles.use_denoising = j["denoise"]
    scene.cycles.denoiser = "OPENIMAGEDENOISE"
    for attr in ("max_bounces", "diffuse_bounces", "glossy_bounces", "transmission_bounces", "volume_bounces"):
        setattr(scene.cycles, attr, j["bounces"])
    scene.render.resolution_x, scene.render.resolution_y = j["size"]
    scene.render.resolution_percentage = 100
    scene.render.film_transparent = j["transparent"]
    scene.render.image_settings.file_format = "OPEN_EXR"
    scene.render.image_settings.color_depth = "32"
    scene.render.image_settings.color_mode = "RGBA"
    if "frames" in j:
        scene.render.fps = j["fps"]
        scene.frame_start = 0
        scene.frame_end = j["frames"] - 1
    result = bpy.ops.import_scene.gltf(filepath=str(ROOT / "model.glb"))
    if "FINISHED" not in result or not scene.objects:
        raise RuntimeError("Blender failed to load the exported scene")
    if "frames" in j:
        scene.frame_set(0)
    # Rebuild lights below in renderer units, without duplicate glTF lamps.
    for obj in list(scene.objects):
        if obj.type == "LIGHT":
            bpy.data.objects.remove(obj, do_unlink=True)
    surfaces(j)
    camera(scene, j)
    lighting(scene, j)
    if j["save"]:
        scene.view_settings.exposure = j["exposure"]
        scene.render.filepath = "//frame.exr"
        bpy.ops.file.pack_all()
        bpy.ops.wm.save_as_mainfile(filepath=str(ROOT / "scene.blend"), compress=True)
    else:
        scene.render.filepath = str(ROOT / "frame.exr")
        if "FINISHED" not in bpy.ops.render.render(write_still=True):
            raise RuntimeError("Cycles did not complete the frame")


for request in sys.stdin:
    if request.strip() == "render":
        run(json.loads((ROOT / "job.json").read_text(encoding="utf-8")))
        print("\nIRONSHOT_DONE", flush=True)

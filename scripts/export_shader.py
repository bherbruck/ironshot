r"""Export a scene GLB with editable Ironshot shader graphs and standard glTF fallbacks.

blender -b --disable-autoexec scene.blend --python-exit-code 1 \
  --python scripts/export_shader.py -- --output scene.glb --material Paint \
  --size 512 --graph paint.json --animate --substeps 2

Use only trusted Blender files. Run on a local copy with textures available.
The scene is never saved. Active actions are sampled over the scene frame range.
By default node parameters use the current frame. With --animate, sample
evaluated numeric sockets and ramp stops on every frame from scene start
through scene end. Use --substeps N to sample shader curves every 1/N frame.
Both shader and geometry time are relative to scene start. Shader keys
interpolate linearly between those samples. Link or mode changes
cannot be animated. Connect the first mesh UV layer to
procedural textures. Only links reaching the active Principled shader are
traversed. Use --material to leave other materials as standard glTF.
"""

import argparse
import base64
import json
import shutil
import struct
import sys
import tempfile
from pathlib import Path

import bpy


def require(condition, message):
    if not condition:
        raise ValueError(message)


def active_output(tree, kind):
    outputs = [n for n in tree.nodes if n.type == kind and n.is_active_output]
    if kind == "OUTPUT_MATERIAL":
        outputs = [n for n in outputs if n.target in {"ALL", "CYCLES"}]
        outputs.sort(key=lambda n: n.target != "CYCLES")
    require(outputs, f"{tree.name} has no active {kind}")
    return outputs[0]


def matching(sockets, port):
    for socket in sockets:
        if socket.identifier == port.identifier:
            return socket
    raise ValueError(f"Missing group socket {port.name}")


def source(port, context):
    """Follow reroutes and group boundaries, retaining the group instance."""
    for _ in range(128):
        if not port.is_output:
            links = [link for link in port.links if not link.is_muted]
            if not links:
                return port, context
            require(len(links) == 1 and links[0].is_valid, f"Invalid link to {port.name}")
            port = links[0].from_socket
        node = port.node
        require(not node.mute, f"Unmute or bypass {node.name} before export")
        if node.type == "REROUTE":
            port = node.inputs[0]
        elif node.type == "GROUP":
            require(node.node_tree, f"Missing group {node.name}")
            context += (node,)
            port = matching(active_output(node.node_tree, "GROUP_OUTPUT").inputs, port)
        elif node.type == "GROUP_INPUT" and context:
            port = matching(context[-1].inputs, port)
            context = context[:-1]
        else:
            return port, context
    raise ValueError("Excessively nested groups or cyclic link")


def constant(port, animate=False):
    require(hasattr(port, "default_value"), f"Missing value for {port.node.name}.{port.name}")
    if port.type == "RGBA" and (animate or port.default_value[3] != 1):
        return list(port.default_value)
    if port.type in {"RGBA", "VECTOR"}:
        return list(port.default_value[:3])
    return float(port.default_value)


def image_fields(node):
    image = node.image
    require(image and image.source == "FILE" and not image.is_dirty,
            "Save or pack a single PNG or JPEG before export")
    require(node.projection == "FLAT" and node.interpolation in {"Linear", "Closest"},
            "Use Flat image projection with Linear or Closest interpolation")
    space = image.colorspace_settings.name
    require(space in {"sRGB", "Non-Color", "Linear", "Linear Rec.709"},
            f"Unsupported color space {space!r}")
    if image.packed_file:
        require(image.packed_file.size <= 36 << 20, "Packed image exceeds 36 MiB")
        data = image.packed_file.data
    else:
        path = Path(bpy.path.abspath(image.filepath, library=image.library))
        require(path.is_file(), f"Missing texture {path}")
        require(path.stat().st_size <= 36 << 20, "Image exceeds 36 MiB")
        data = path.read_bytes()
    require(data.startswith((b"\x89PNG\r\n\x1a\n", b"\xff\xd8\xff")),
            "Use an original PNG or JPEG image")
    return dict(data=base64.b64encode(data).decode("ascii"),
                space="SRGB" if space == "sRGB" else "LINEAR",
                extension=node.extension, interpolation=node.interpolation)


class Graph:
    """Translate reachable sockets to a topologically ordered, shared DAG."""

    def __init__(self, material, size, images=None):
        self.material = material
        self.size = size
        self.nodes = []
        self.cache = {}
        self.visiting = set()
        self.uv = None
        self.uv_names = set()
        self.image_pixels = 0
        # Share embedded PNG/JPEG data between evaluated animation frames.
        self.images = images
        self.animate = images is not None

    def emit(self, op, **fields):
        require(len(self.nodes) < 512, "Shader exceeds 512 nodes")
        self.nodes.append(dict(op=op, **fields))
        return {"node": len(self.nodes) - 1}

    def coords(self, name=""):
        if name not in self.uv_names:
            for obj in bpy.context.scene.objects:
                if obj.type != "MESH" or not any(
                    slot.material == self.material.original for slot in obj.material_slots
                ):
                    continue
                layers = obj.data.uv_layers
                if name:
                    require(layers and layers[0].name == name,
                            f"{obj.name} needs {name!r} as its first UV layer")
                elif layers:
                    require(layers[0].active_render,
                            f"{obj.name} needs its first UV layer active for rendering")
            self.uv_names.add(name)
        if self.uv is None:
            self.uv = self.emit("uv")
        return self.uv

    def read(self, port, context):
        upstream, context = source(port, context)
        if not upstream.is_output:
            result = constant(upstream, self.animate)
        else:
            key = context, upstream
            if key not in self.cache:
                require(key not in self.visiting, f"Cycle at {upstream.node.name}")
                require(len(self.visiting) < 128, "Shader exceeds 128 nested links")
                self.visiting.add(key)
                try:
                    self.cache[key] = self.translate(upstream, context)
                except ValueError as exc:
                    raise ValueError(f"{upstream.node.name}.{upstream.name} → {exc}") from exc
                self.visiting.remove(key)
            result = self.cache[key]
            if upstream.node.type in {"NORMAL_MAP", "BUMP"}:
                require(port.node.type == "BSDF_PRINCIPLED" and port.identifier == "Normal",
                        f"{upstream.node.name} must connect directly to Principled Normal")
        if port.type == "VALUE":
            if upstream.type == "RGBA":
                return self.emit("luminance", color=result)
            if upstream.type == "VECTOR":
                return self.emit("vector", operation="DOT_PRODUCT", a=result, b=[1 / 3] * 3)
        return result

    def translate(self, out, context):
        node = out.node
        kind = node.type
        inputs = node.inputs

        def get(key):
            return self.read(inputs[key], context)

        def fields(**slots):
            return {key: get(slot) for key, slot in slots.items() if inputs[slot].enabled}

        if kind in {"VALUE", "RGB"}:
            return constant(out, self.animate)
        if kind in {"TEX_COORD", "UVMAP"}:
            require(out.name == "UV" and not node.from_instancer, "Use active mesh UVs")
            return self.coords(getattr(node, "uv_map", ""))
        if kind == "MATH":
            return self.emit("math", operation=node.operation, clamp=node.use_clamp,
                             **fields(a=0, b=1, c=2))
        if kind == "VECT_MATH":
            return self.emit("vector", operation=node.operation, **fields(a=0, b=1, c=2, scale=3))
        if kind == "MAPPING":
            return self.emit("mapping", kind=node.vector_type,
                             **fields(vector=0, location=1, rotation=2, scale=3))
        if kind == "MAP_RANGE":
            require(node.data_type == "FLOAT", "Map Range requires Float mode")
            return self.emit("map_range", kind=node.interpolation_type, clamp=node.clamp,
                             **fields(value=0, from_min=1, from_max=2, to_min=3, to_max=4, steps=5))
        if kind in {"TEX_NOISE", "TEX_IMAGE", "TEX_CHECKER", "TEX_GRADIENT"}:
            require(inputs[0].is_linked or kind == "TEX_IMAGE", "Connect UV to Vector")
            vector = get(0) if inputs[0].is_linked else self.coords()
            if kind == "TEX_CHECKER":
                return self.emit("checker", vector=vector, mask=out.name == "Fac",
                                 **fields(a=1, b=2, scale=3))
            if kind == "TEX_GRADIENT":
                return self.emit("gradient", vector=vector, kind=node.gradient_type)
            # Both outputs share the same sampled texture.
            key = context, node
            if key not in self.cache:
                if kind == "TEX_IMAGE":
                    image = node.image
                    require(image, "Choose an image")
                    key_image = (image.original, node.projection, node.interpolation, node.extension,
                                 image.colorspace_settings.name)
                    if self.images is None:
                        data = image_fields(node)
                    else:
                        if key_image not in self.images:
                            self.images[key_image] = image_fields(node)
                        data = self.images[key_image]
                    texture = self.emit("image", vector=vector, **data)
                    width, height = node.image.size
                    self.image_pixels += width * height
                    require(width and height and self.image_pixels <= 4_194_304,
                            "Embedded images must load and fit within 4,194,304 pixels")
                else:
                    require(node.noise_dimensions == "3D" and node.noise_type == "FBM",
                            "Use 3D fBM noise")
                    texture = self.emit("noise", vector=vector, normalize=node.normalize,
                                        **fields(scale="Scale", detail="Detail", roughness="Roughness",
                                                 lacunarity="Lacunarity", distortion="Distortion"))
                self.cache[key] = texture
            texture = self.cache[key]
            if out.name == "Color":
                return texture
            return self.emit("separate", value=texture, channel=3 if kind == "TEX_IMAGE" else 0)
        if kind == "VALTORGB":
            key = context, node
            if key not in self.cache:
                ramp = node.color_ramp
                self.cache[key] = self.emit(
                    "ramp", factor=get(0), interpolation=ramp.interpolation,
                    mode=ramp.color_mode, hue=ramp.hue_interpolation,
                    stops=[[stop.position, *stop.color] for stop in ramp.elements])
            color = self.cache[key]
            return color if out.name == "Color" else self.emit("separate", value=color, channel=3)
        if kind == "MIX_RGB":
            require(not node.use_alpha, "Disable use of B alpha as a second mix factor")
            return self.emit("mix", mode=node.blend_type, factor=get(0), a=get(1), b=get(2),
                             clamp=node.use_clamp, clamp_factor=True)
        if kind == "MIX":
            require(node.data_type in {"FLOAT", "VECTOR", "RGBA"}, "Unsupported Mix type")
            require(node.data_type != "VECTOR" or node.factor_mode == "UNIFORM",
                    "Use a uniform vector mix factor")
            factor, a, b = [self.read(port, context) for port in inputs if port.enabled]
            color = node.data_type == "RGBA"
            return self.emit("mix", mode=node.blend_type if color else "MIX", factor=factor,
                             a=a, b=b, clamp=color and node.clamp_result,
                             clamp_factor=node.clamp_factor)
        if kind == "RGBTOBW":
            return self.emit("luminance", color=get(0))
        if kind == "HUE_SAT":
            return self.emit("hue", hue=get(0), saturation=get(1), value=get(2),
                             factor=get(3), color=get(4))
        if kind in {"COMBINE_COLOR", "COMBRGB", "COMBXYZ"}:
            require(getattr(node, "mode", "RGB") == "RGB", "Use RGB mode")
            return self.emit("combine", x=get(0), y=get(1), z=get(2))
        if kind in {"SEPARATE_COLOR", "SEPRGB", "SEPXYZ"}:
            require(getattr(node, "mode", "RGB") == "RGB", "Use RGB mode")
            return self.emit("separate", value=get(0), channel=list(node.outputs).index(out))
        if kind == "BUMP":
            require(not inputs["Normal"].is_linked, "Stacked bump normals are unsupported")
            return self.emit("bump", height=get("Height"), strength=get("Strength"),
                             distance=get("Distance"), invert=node.invert)
        if kind == "NORMAL_MAP":
            require(node.space == "TANGENT", "Use tangent-space normals")
            if node.uv_map:
                self.coords(node.uv_map)
            return self.emit("normal_map", color=get("Color"), strength=get("Strength"))
        raise ValueError(f"Unsupported node {node.bl_idname}")

    def build(self):
        output = active_output(self.material.node_tree, "OUTPUT_MATERIAL")
        for port in output.inputs:
            require(port.name == "Surface" or not port.is_linked,
                    f"Unsupported output connection {port.name}")
        shader, context = source(output.inputs["Surface"], ())
        require(shader.node.type == "BSDF_PRINCIPLED",
                "Connect a single Principled BSDF to Material Output")
        channels = {
            "Base Color": "base_color", "Metallic": "metallic", "Roughness": "roughness",
            "Alpha": "alpha", "Emission Color": "emission", "Emission Strength": "emission_strength",
            "Transmission Weight": "transmission", "Normal": "normal",
        }
        factors = {
            "IOR": "ior", "Coat Weight": "coat", "Coat IOR": "coat_ior",
            "Coat Roughness": "coat_roughness", "Anisotropic": "anisotropy",
            "Anisotropic Rotation": "anisotropy_rotation",
        }
        outputs = {}
        for port in shader.node.inputs:
            name = port.identifier
            if name == "Normal":
                if not port.is_linked:
                    continue
                terminal, _ = source(port, context)
                require(terminal.node.type in {"BUMP", "NORMAL_MAP"},
                        "Use a terminal Bump or Normal Map for the Principled normal")
            if name in channels:
                outputs[channels[name]] = self.read(port, context)
            elif name in factors:
                value = self.read(port, context)
                require(isinstance(value, float), f"{name} requires a constant scalar")
                outputs[factors[name]] = value
            elif port.is_linked and port.enabled:
                raise ValueError(f"Unsupported Principled input {name}")
        size = self.size if self.nodes else 1
        return dict(version=1, size=[size, size], nodes=self.nodes, outputs=outputs)


def sections(graph):
    for i, node in enumerate(graph["nodes"]):
        yield f"nodes.{i}", node
    yield "outputs", graph["outputs"]


def shader_fields(graph):
    """Keep each color, vector or [position, r, g, b, a] stop atomic."""
    for prefix, record in sections(graph):
        for key, value in record.items():
            path = f"{prefix}.{key}"
            if key == "stops":
                for j, stop in enumerate(value):
                    yield f"{path}.{j}", stop
            else:
                yield path, value


class Tracks:
    def __init__(self, graph):
        self.initial = dict(shader_fields(graph))
        self.keys = {}
        self.count = 0
        self.previous = 0.0

    def sample(self, graph, seconds):
        current = dict(shader_fields(graph))
        require(current.keys() == self.initial.keys(), "Shader topology changed")
        for path, value in current.items():
            first = self.initial[path]
            if path not in self.keys and value == first:
                continue
            # Node links, channel indices, flags and enum settings stay static.
            require((type(first) is float and type(value) is float) or
                    (isinstance(first, list) and isinstance(value, list)
                     and len(first) == len(value)),
                    f"Only numeric shader inputs can change ({path})")
            if path not in self.keys:
                require(len(self.keys) < 4096, "Shader exceeds 4,096 tracks")
                self.keys[path] = [[0.0, first]]
                if self.previous:
                    self.keys[path].append([self.previous, first])
                self.count += len(self.keys[path])
            keys = self.keys[path]
            # Preserve both edges of a hold. Omit only identical interior keys.
            if len(keys) >= 2 and keys[-2][1] == keys[-1][1] == value:
                keys[-1][0] = seconds
            else:
                keys.append([seconds, value])
                self.count += 1
            require(self.count <= 262144, "Shader exceeds 262,144 animation keys")
        self.previous = seconds

    def attach(self, graph):
        # Sampling keeps RGBA width stable even if alpha crosses 1. Opaque
        # sockets can use the same compact RGB form as a static export.
        for prefix, record in sections(graph):
            for key, value in record.items():
                if isinstance(value, list) and len(value) == 4 and value[3] == 1:
                    samples = self.keys.get(f"{prefix}.{key}", [])
                    if all(color[3] == 1 for _, color in samples):
                        record[key] = value[:3]
                        for sample in samples:
                            sample[1] = sample[1][:3]
        if self.keys:
            graph["animation"] = {
                "clip": 0,
                "duration": self.previous,
                "tracks": [
                    {"path": path, "keys": keys, "interpolation": "LINEAR"}
                    for path, keys in self.keys.items()
                ],
            }


def animate_graphs(scene, materials, graphs, size, images, substeps):
    # Sample all materials at once. Re-evaluate the graph at each frame so
    # drivers, keyframe easing and nested group instances follow Blender.
    tracks = {name: Tracks(graph) for name, graph in graphs.items()}
    dt = scene.render.fps_base / scene.render.fps
    # The base graph already sampled frame_start. Integer ticks avoid
    # accumulated drift and land exactly on each whole frame, including the end.
    start = scene.frame_start
    for tick in range(1, (scene.frame_end - start) * substeps + 1):
        offset, phase = divmod(tick, substeps)
        scene.frame_set(start + offset, subframe=phase / substeps)
        depsgraph = bpy.context.evaluated_depsgraph_get()
        seconds = (tick / substeps) * dt
        for name, material in materials.items():
            try:
                current = Graph(material.evaluated_get(depsgraph), size, images).build()
                tracks[name].sample(current, seconds)
            except ValueError as exc:
                frame = start + tick / substeps
                raise ValueError(f"Material {name!r}, frame {frame:g} → {exc}") from exc
    for name, track in tracks.items():
        track.attach(graphs[name])


def add_graphs(doc, materials, size, animate=False, substeps=1):
    requested = set(materials)
    graphs = {}
    selected = {}
    images = {} if animate else None
    scene = bpy.context.scene
    if animate:
        scene.frame_set(scene.frame_start)
        depsgraph = bpy.context.evaluated_depsgraph_get()
    texels = 0
    cost = 0
    for record in doc.get("materials", []):
        name = record.get("name")
        if not name or (requested and name not in requested):
            continue
        matches = [m for m in bpy.data.materials if m.name == name]
        require(len(matches) == 1, f"Cannot identify a unique Blender material {name!r}")
        material = matches[0]
        if not material.use_nodes:
            require(not requested, f"{name!r} has no shader nodes")
            continue
        try:
            base = material.evaluated_get(depsgraph) if animate else material
            graph = Graph(base, size, images).build()
        except ValueError as exc:
            raise ValueError(f"Material {name!r} → {exc}") from exc
        pixels = graph["size"][0] ** 2
        texels += pixels
        cost += pixels * sum(48 if n["op"] == "noise" else 1 for n in graph["nodes"])
        require(texels <= 4_194_304 and cost <= 250_000_000,
                "Scene exceeds the shader bake budget. Reduce --size or select fewer materials")
        record.setdefault("extras", {})["ironshot_shader"] = graph
        graphs[name] = graph
        selected[name] = material
    missing = requested.difference(graphs)
    require(not missing, f"Material names absent from exported scene: {sorted(missing)}")
    require(graphs, "No exported node materials found")
    for mesh in doc.get("meshes", []):
        for primitive in mesh["primitives"]:
            if "material" not in primitive:
                continue
            name = doc["materials"][primitive["material"]].get("name")
            if name in graphs and any(
                n["op"] in {"uv", "normal_map"} for n in graphs[name]["nodes"]
            ):
                require("TEXCOORD_0" in primitive["attributes"],
                        f"Mesh {mesh.get('name')!r} needs UVs for material {name!r}")
    if animate:
        animate_graphs(scene, selected, graphs, size, images, substeps)
    return graphs


def export_scene(staged, animate):
    scene = bpy.context.scene
    fps_base = scene.render.fps_base
    try:
        if animate:
            # Blender 4.2's glTF exporter multiplies fps by fps_base. Export
            # geometry on a unit time base, then apply the original time base
            # once to the animation samplers and to the shader keys.
            scene.render.fps_base = 1.0
            scene.frame_set(scene.frame_start)
        result = bpy.ops.export_scene.gltf(
            filepath=str(staged), export_format="GLB", check_existing=False,
            use_active_scene=True, export_cameras=True, export_lights=True,
            export_normals=True, export_texcoords=True, export_materials="EXPORT",
            export_animations=True, export_frame_range=True, export_force_sampling=True,
            export_anim_slide_to_zero=False,
            # Blender 4.2's SCENE mode can fail in the camera/light pointer
            # sampler. Merge currently assigned actions into one timeline.
            export_animation_mode="ACTIVE_ACTIONS",
        )
        require("FINISHED" in result and staged.is_file(), "Blender glTF export failed")
    finally:
        if animate:
            scene.render.fps_base = fps_base


def align_times(document, source, scene):
    """Adjust only time accessors in Blender's private, staged GLB."""
    start = scene.frame_start
    fps, base = scene.render.fps, scene.render.fps_base
    inputs = {sampler["input"] for clip in document.get("animations", [])
              for sampler in clip["samplers"]}
    if not inputs or (start == 0 and base == 1):
        return
    offset = source.tell()
    _, kind = struct.unpack("<I4s", source.read(8))
    require(kind == b"BIN\x00", "Expected embedded animation data")
    for index in inputs:
        accessor = document["accessors"][index]
        view = document["bufferViews"][accessor["bufferView"]]
        require(accessor["type"] == "SCALAR" and accessor["componentType"] == 5126
                and view.get("byteStride", 4) == 4 and view["buffer"] == 0,
                "Expected packed glTF animation timestamps")
        address = offset + 8 + view.get("byteOffset", 0) + accessor.get("byteOffset", 0)
        source.seek(address)
        values = struct.Struct(f"<{accessor['count']}f")
        frames = [t * fps for t in values.unpack(source.read(values.size))]
        # Remove float32 noise at frame boundaries without moving fractional keys.
        frames = [round(t) if abs(t - round(t)) <= max(1, t) * 1e-7 else t for t in frames]
        times = [(frame - start) * base / fps for frame in frames]
        packed = values.pack(*times)
        times = values.unpack(packed)
        require(times[0] >= 0 and all(a < b for a, b in zip(times, times[1:])),
                "Cannot align animation timestamps to the scene frame range")
        accessor.update(min=[times[0]], max=[times[-1]])
        source.seek(address)
        source.write(packed)
    source.seek(offset)


def export(args):
    scene = bpy.context.scene
    frame, subframe = scene.frame_current, scene.frame_subframe
    try:
        write_glb(args)
    finally:
        if args.animate:
            scene.frame_set(frame, subframe=subframe)


def write_glb(args):
    output = args.output.resolve()
    require(output.suffix.lower() == ".glb", "--output requires a .glb file")
    require(not args.graph or args.graph.resolve().suffix.lower() == ".json",
            "--graph requires .json")
    require(1 <= args.size <= 2048, "--size must be between 1 and 2048")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as folder:
        staged = Path(folder) / "scene.glb"
        export_scene(staged, args.animate)
        # Keep Blender's fallback materials and stream binary chunks without
        # buffering a full CAD assembly in RAM.
        enriched = Path(folder) / "enriched.glb"
        header = struct.Struct("<4sIII4s")
        with staged.open("r+b") as source:
            magic, version, total, length, kind = header.unpack(source.read(header.size))
            require(magic == b"glTF" and version == 2 and total == staged.stat().st_size
                    and kind == b"JSON" and length <= total - header.size,
                    "Expected a GLB 2.0 document from Blender")
            document = json.loads(source.read(length))
            if args.animate:
                align_times(document, source, bpy.context.scene)
            graphs = add_graphs(document, args.material, args.size, args.animate, args.substeps)
            body = json.dumps(document, separators=(",", ":"), allow_nan=False).encode("utf8")
            body += b" " * (-len(body) % 4)
            total += len(body) - length
            require(total <= 0xffffffff, "Result exceeds the GLB size limit")
            with enriched.open("wb") as stream:
                stream.write(header.pack(magic, version, total, len(body), kind))
                stream.write(body)
                shutil.copyfileobj(source, stream)
        if args.graph:
            require(len(graphs) == 1, "Choose exactly one --material for --graph")
            graph = next(iter(graphs.values()))
            args.graph.parent.mkdir(parents=True, exist_ok=True)
            text = json.dumps(graph, indent=2, allow_nan=False)
            args.graph.write_text(text + "\n", encoding="utf8")
        enriched.replace(output)
    print(f"Exported {output} with shader graphs for {', '.join(graphs)}")
    if args.animate:
        count = sum(len(g.get("animation", {}).get("tracks", [])) for g in graphs.values())
        print(f"Animated shader tracks: {count}")


def main():
    parser = argparse.ArgumentParser(
        prog="export_shader.py", description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
    )
    parser.add_argument("--output", type=Path, required=True, help="destination GLB")
    parser.add_argument("--size", type=int, default=512, help="square bake size in Ironshot (1–2048)")
    parser.add_argument("--material", action="append", default=[], metavar="NAME",
                        help="exact material name, repeatable (default all node materials)")
    parser.add_argument("--graph", type=Path, help="also write one standalone shader JSON document")
    parser.add_argument("--animate", action="store_true",
                        help="sample shader inputs throughout the scene frame range")
    parser.add_argument("--substeps", type=int, choices=range(1, 17), metavar="N",
                        help="shader samples per frame with --animate (1–16, default 1)")
    args = parser.parse_args(sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else [])
    if args.substeps is not None and not args.animate:
        parser.error("--substeps requires --animate")
    if args.substeps is None:
        args.substeps = 1
    try:
        export(args)
    except (ValueError, RuntimeError, OSError, struct.error) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()

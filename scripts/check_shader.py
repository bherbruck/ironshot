"""Render scene-linear Cycles references for an Ironshot UV shader comparison.

From a local checkout, run with a trusted .blend file and available textures:

    blender -b study26.blend --disable-autoexec --python-exit-code 1 \
      -P scripts/check_shader.py -- --material Patina --output cycles26 --size 512

The default channels are color and roughness. To check animated inputs at a
specific Blender frame, append e.g. --frame 12.5 --channel color --channel
emission. Emission includes strength. Use a separate directory per frame.
Place iron-<channel>.exr in that directory before running to include mean
absolute, RMS and peak errors in comparison.json.
Both inputs should be linear RGB, with top row at v = 1 - 0.5 / size.
The source file is never saved. Only the selected material's copied output
is rerouted. Use a Principled BSDF driving the active Cycles surface directly.
"""

import argparse
import json
import math
import sys
from pathlib import Path

import bpy
import numpy as np

SCALARS = {
    "roughness": "Roughness",
    "metallic": "Metallic",
    "alpha": "Alpha",
    "transmission": "Transmission Weight",
}


def options():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--material", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--size", type=int, default=512)
    parser.add_argument("--frame", type=float, help="Absolute Blender frame, including subframes")
    parser.add_argument("--channel", action="append", choices=["color", "emission", *SCALARS],
                        help="Repeat for each output (default: color and roughness)")
    args = parser.parse_args(sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else [])
    if not 4 <= args.size <= 8192:
        parser.error("--size must be between 4 and 8192")
    if args.frame is not None and not -1048574 <= args.frame <= 1048574:
        parser.error("--frame outside Blender's supported frame range")
    args.channel = list(dict.fromkeys(args.channel or ["color", "roughness"]))
    args.output = args.output.resolve()
    args.output.mkdir(exist_ok=True, parents=True)
    return args


def upstream(socket):
    links = [link for link in socket.links if not link.is_muted]
    if not links:
        return None
    if len(links) != 1 or not links[0].is_valid:
        raise ValueError(f"Invalid connection to {socket.node.name}.{socket.name}")
    return links[0].from_socket


def material_setup(name):
    source = bpy.data.materials.get(name)
    if not source or not source.use_nodes:
        raise ValueError(f"Expected a node-based material named {name!r}")
    uv_name = "UVMap"
    for obj in bpy.context.scene.objects:
        if obj.type == "MESH" and any(slot.material == source for slot in obj.material_slots):
            uv_name = next((layer.name for layer in obj.data.uv_layers if layer.active_render), uv_name)
            break

    material = source.copy()
    tree = material.node_tree
    output = tree.get_output_node("CYCLES")
    if not output:
        raise ValueError("Missing active Cycles material output")
    flow = upstream(output.inputs["Surface"])
    while flow and flow.node.type == "REROUTE":
        flow = upstream(flow.node.inputs[0])
    if not flow or flow.node.type != "BSDF_PRINCIPLED" or flow.node.mute:
        raise ValueError("Connect one unmuted Principled BSDF to the active output")
    shader = flow.node
    for socket in output.inputs:
        for link in list(socket.links):
            tree.links.remove(link)
    emission = tree.nodes.new("ShaderNodeEmission")
    emission.inputs["Strength"].default_value = 1
    tree.links.new(emission.outputs[0], output.inputs["Surface"])
    return material, uv_name, shader, emission


def connect(tree, source, target):
    value = upstream(source)
    if value:
        tree.links.new(value, target)
    else:
        target.default_value = source.default_value


def route(tree, shader, emission, channel):
    target = emission.inputs["Color"]
    strength = emission.inputs["Strength"]
    for socket in (target, strength):
        for link in list(socket.links):
            tree.links.remove(link)
    strength.default_value = 1
    if channel == "emission":
        connect(tree, shader.inputs["Emission Color"], target)
        connect(tree, shader.inputs["Emission Strength"], strength)
    elif channel == "color":
        connect(tree, shader.inputs["Base Color"], target)
    else:
        # Keep the shader's scalar conversion even for a linked RGBA output.
        scalar = tree.nodes.new("ShaderNodeMath")
        scalar.operation = "ADD"
        scalar.use_clamp = True
        scalar.inputs[1].default_value = 0
        connect(tree, shader.inputs[SCALARS[channel]], scalar.inputs[0])
        tree.links.new(scalar.outputs[0], target)


def set_frame(scene, frame):
    # Blender may report a negative subframe but frame_set accepts [0, 1].
    whole = math.floor(frame)
    scene.frame_set(whole, subframe=frame - whole)


def test_scene(material, uv_name, size):
    original = bpy.context.scene
    scene = bpy.data.scenes.new("Shader comparison")
    set_frame(scene, original.frame_current + original.frame_subframe)
    scene.render.engine = "CYCLES"
    cycles = scene.cycles
    cycles.device = "CPU"
    cycles.samples = 1
    cycles.seed = 0
    cycles.use_animated_seed = False
    cycles.use_denoising = False
    cycles.use_adaptive_sampling = False
    cycles.max_bounces = 0
    cycles.pixel_filter_type = "GAUSSIAN"
    cycles.filter_width = 0.01
    render = scene.render
    render.resolution_x = render.resolution_y = size
    render.resolution_percentage = 100
    render.dither_intensity = 0
    render.use_compositing = False
    render.use_sequencer = False
    render.use_motion_blur = False
    render.image_settings.file_format = "OPEN_EXR"
    render.image_settings.color_mode = "RGB"
    render.image_settings.color_depth = "32"
    render.image_settings.exr_codec = "ZIP"
    scene.view_settings.view_transform = "Raw"

    data = bpy.data.cameras.new("UV camera")
    data.type = "ORTHO"
    data.ortho_scale = 1
    camera = bpy.data.objects.new(data.name, data)
    camera.location = (0, 0, 2)
    scene.collection.objects.link(camera)
    scene.camera = camera

    # Overscan keeps every ray inside the plane. The visible square covers
    # [0, 1] on both axes and its lower left is exactly UV (0, 0).
    mesh = bpy.data.meshes.new("UV reference")
    corners = [(-1, -1, 0), (1, -1, 0), (1, 1, 0), (-1, 1, 0)]
    mesh.from_pydata(corners, [], [(0, 1, 2, 3)])
    layer = mesh.uv_layers.new(name=uv_name)
    for loop in mesh.loops:
        x, y, _ = corners[loop.vertex_index]
        layer.data[loop.index].uv = x + 0.5, y + 0.5
    mesh.materials.append(material)
    scene.collection.objects.link(bpy.data.objects.new(mesh.name, mesh))
    return scene


def rgb(path, size):
    image = bpy.data.images.load(str(path), check_existing=False)
    try:
        image.colorspace_settings.name = "Non-Color"
        if tuple(image.size) != (size, size) or not image.is_float:
            raise ValueError(f"{path} must be a {size} x {size} float EXR")
        array = np.empty(len(image.pixels), dtype=np.float32)
        image.pixels.foreach_get(array)
        pixels = array.reshape(size, size, -1)[:, :, :3]
        if pixels.shape[2] != 3 or not np.isfinite(pixels).all():
            raise ValueError(f"Expected finite RGB pixels in {path}")
        return pixels
    finally:
        bpy.data.images.remove(image)


def compare(reference, candidate, size):
    delta = np.abs(rgb(reference, size) - rgb(candidate, size))
    return {
        "mean_abs": float(delta.mean(dtype=np.float64)),
        "rms": float(np.sqrt(np.square(delta, dtype=np.float64).mean())),
        "peak": float(delta.max()),
    }


def main():
    args = options()
    if args.frame is not None:
        # Evaluate animated defaults before copying the graph or its sockets.
        set_frame(bpy.context.scene, args.frame)
    material, uv_name, shader, emission = material_setup(args.material)
    scene = test_scene(material, uv_name, args.size)
    frame = scene.frame_current + scene.frame_subframe if scene.frame_subframe else scene.frame_current
    report = dict(blender=bpy.app.version_string, material=args.material, size=args.size,
                  frame=frame, samples=scene.cycles.samples)
    for channel in args.channel:
        route(material.node_tree, shader, emission, channel)
        path = args.output / f"cycles-{channel}.exr"
        scene.render.filepath = str(path)
        if "FINISHED" not in bpy.ops.render.render(scene=scene.name, write_still=True):
            raise RuntimeError(f"Could not render {path}")
        candidate = args.output / f"iron-{channel}.exr"
        report[channel] = compare(path, candidate, args.size) if candidate.exists() else None
    summary = json.dumps(report, indent=2, allow_nan=False)
    (args.output / "comparison.json").write_text(summary + "\n", encoding="utf-8")
    print(summary)


if __name__ == "__main__":
    main()

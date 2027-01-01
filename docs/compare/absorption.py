"""Isolate Beer absorption in the projection lens on Blender 4.2 OptiX.

Use only on the shadow.blend produced by the lens study, in a fresh
background Blender process. This modifies the scene in memory.
"""
from pathlib import Path
from tempfile import TemporaryDirectory

import bpy
import numpy as np


def isolate_sun(scene):
    for node in scene.world.node_tree.nodes:
        if node.type == "BACKGROUND":
            node.inputs["Strength"].default_value = 0
    for obj in scene.objects:
        if obj.type == "LIGHT":
            obj.hide_render = obj.name != "Sun"
        elif obj.type == "MESH":
            for node in obj.active_material.node_tree.nodes:
                if node.type == "BSDF_PRINCIPLED":
                    node.inputs["Emission Strength"].default_value = 0


def configure(scene):
    prefs = bpy.context.preferences.addons["cycles"].preferences
    prefs.compute_device_type = "OPTIX"
    devices = prefs.get_devices_for_type("OPTIX")
    if not any(dev.type == "OPTIX" for dev in devices):
        raise RuntimeError("The published absorption test requires an OptiX device")
    for device in devices:
        device.use = device.type == "OPTIX"
    scene.cycles.device = "GPU"
    scene.cycles.samples = 64
    scene.cycles.use_adaptive_sampling = False
    scene.cycles.use_denoising = False
    render = scene.render
    render.use_persistent_data = False
    render.resolution_percentage = 100
    render.resolution_x, render.resolution_y = 960, 540
    render.use_border = render.use_crop_to_border = True
    # Only the plate, x = [465, 730) and y = [295, 403) from the top.
    render.border_min_x, render.border_max_x = 465 / 960, 730 / 960
    render.border_min_y, render.border_max_y = 1 - 403 / 540, 1 - 295 / 540
    render.image_settings.file_format = "OPEN_EXR"
    render.image_settings.color_depth = "32"


def linear_crop(scene, path):
    scene.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)
    image = bpy.data.images.load(str(path), check_existing=False)
    try:
        width, height = image.size
        return np.array(image.pixels[:]).reshape(height, width, 4)[::-1, :, :3]
    finally:
        bpy.data.images.remove(image)


def main():
    if not bpy.app.background:
        raise RuntimeError("Run in a fresh background process with -b")
    scene = bpy.context.scene
    lens = scene.objects["Ironshot 36"]
    sun = scene.objects["Sun"]
    if not (lens.cycles.is_caustics_caster and sun.data.cycles.is_caustics_light):
        raise RuntimeError("Export the projection lens with --shadow-caustics")
    nodes = lens.active_material.node_tree.nodes
    output = next(n for n in nodes if n.type == "OUTPUT_MATERIAL" and n.is_active_output)
    density = output.inputs["Volume"].links[0].from_node.inputs["Density"]
    authored = density.default_value
    isolate_sun(scene)
    configure(scene)
    mask = None
    with TemporaryDirectory() as tmp:
        for enabled in (True, False):
            lens.cycles.is_caustics_caster = enabled
            sun.data.cycles.is_caustics_light = enabled
            for scale in (1, 0, 50):
                density.default_value = authored * scale
                rgb = linear_crop(scene, Path(tmp) / "crop.exr")
                if mask is None:
                    # Select once on the authored reference. Reuse the same
                    # pixels even when the render goes dark.
                    mask = rgb[:, :, 2] > 0.2
                    if not mask.any():
                        raise RuntimeError("No focused light found on the plate")
                print("ABSORPTION", enabled, scale, mask.sum(), rgb[mask].mean(axis=0))


if __name__ == "__main__":
    main()

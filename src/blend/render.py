"""Render a local Blender scene in place in memory. Only Rust names output files."""
import json
from pathlib import Path
import sys

import bpy


def device(scene, use_gpu):
    scene.cycles.device = "CPU"
    if not use_gpu:
        if hasattr(scene.cycles, "denoising_use_gpu"):
            scene.cycles.denoising_use_gpu = False
        if hasattr(scene.render, "compositor_device"):
            scene.render.compositor_device = "CPU"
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


def mute_file_outputs():
    # Compositors may write even when render.write_still is false. Cover
    # referenced scenes and nested groups, including linked libraries.
    trees = [getattr(s, "node_tree", None) for s in bpy.data.scenes]
    trees.extend(bpy.data.node_groups)
    for tree in trees:
        if tree and tree.bl_idname == "CompositorNodeTree":
            for node in tree.nodes:
                if node.bl_idname == "CompositorNodeOutputFile":
                    node.mute = True
                    if not node.mute:
                        raise RuntimeError("Cannot mute a compositor File Output node")


def configure(scene, job, output):
    render = scene.render
    render.engine = "CYCLES"
    render.filepath = str(output)
    render.use_multiview = False
    render.use_file_extension = False
    render.use_crop_to_border = False
    render.resolution_x, render.resolution_y = job["size"]
    render.resolution_percentage = 100
    fmt = "OPEN_EXR_MULTILAYER" if job["multilayer"] else "OPEN_EXR"
    render.image_settings.file_format = fmt if job["exr"] else "PNG"
    render.image_settings.color_mode = "RGBA"
    render.image_settings.color_depth = "32" if job["exr"] else "8"
    if job["transparent"]:
        render.film_transparent = True
    if job["exposure"] is not None:
        scene.view_settings.exposure = job["exposure"]
    cycles = scene.cycles
    if job["samples"] is not None:
        cycles.samples = job["samples"]
    if job["bounces"] is not None:
        for prop in ("max_bounces", "diffuse_bounces", "glossy_bounces",
                     "transmission_bounces", "volume_bounces"):
            setattr(cycles, prop, job["bounces"])
    if job["adaptive"]:
        cycles.use_adaptive_sampling = True
    if job["denoise"]:
        cycles.use_denoising = True
        cycles.denoiser = "OPENIMAGEDENOISE"


root = Path(__file__).parent
source = sys.argv[-1]
if "FINISHED" not in bpy.ops.wm.open_mainfile(filepath=source, load_ui=False, use_scripts=False):
    raise RuntimeError("Cannot open Blender scene")
scene = bpy.context.scene
render = scene.render
metadata = {
    "width": render.resolution_x * render.resolution_percentage // 100,
    "height": render.resolution_y * render.resolution_percentage // 100,
    "start": scene.frame_start,
    "end": scene.frame_end,
    "step": scene.frame_step,
    "fps": render.fps / render.fps_base,
}
(root / "scene.json").write_text(json.dumps(metadata), encoding="utf-8")
print("IRONSHOT_READY", flush=True)
# The host validates output dimensions, frame selection and media before
# requesting the first frame. Loading once retains animation caches.
job = None
for request in sys.stdin:
    if job is None:
        job = json.loads((root / "job.json").read_text(encoding="utf-8"))
        output = root / ("frame.exr" if job["exr"] else "frame.png")
        print("IRONSHOT_DEVICE", device(scene, job["gpu"]), flush=True)
    scene.frame_set(int(request))
    configure(scene, job, output)
    mute_file_outputs()
    if "FINISHED" not in bpy.ops.render.render(write_still=False):
        raise RuntimeError("Cycles did not complete the frame")
    if not job["bench"]:
        bpy.data.images["Render Result"].save_render(str(output), scene=scene)
    print("IRONSHOT_FRAME", flush=True)

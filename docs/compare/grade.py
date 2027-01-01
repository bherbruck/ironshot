"""Apply the same Blender display settings to each linear EXR in the study."""
from pathlib import Path
import bpy

scene = bpy.context.scene
directory = Path(bpy.data.filepath).parent
scene.render.image_settings.file_format = "PNG"
scene.render.image_settings.color_depth = "8"
scene.render.image_settings.color_mode = "RGBA"
scene.render.dither_intensity = 0.0
print("DISPLAY", scene.view_settings.view_transform, scene.view_settings.exposure)
for key in ["cpu", "gpu", "query", "off", "shadow", "scene"]:
    image = bpy.data.images.load(str(directory / f"{key}.exr"), check_existing=False)
    print("SOURCE", key, image.colorspace_settings.name)
    image.save_render(str(directory / f"lens-{key}.png"), scene=scene)
    bpy.data.images.remove(image)

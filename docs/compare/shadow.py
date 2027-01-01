"""Enable shadow caustics for a static Lens scene exported by Ironshot."""
import bpy
from pathlib import Path

scene = bpy.context.scene
for obj in scene.objects:
    if obj.type == "LIGHT":
        obj.data.cycles.is_caustics_light = True
    elif obj.type == "MESH":
        glass = any(
            node.type == "BSDF_PRINCIPLED" and node.inputs["Transmission Weight"].default_value > 0
            for node in obj.active_material.node_tree.nodes
        )
        obj.cycles.is_caustics_caster = glass
        obj.cycles.is_caustics_receiver = not glass
bpy.ops.wm.save_as_mainfile(filepath=str(Path(bpy.data.filepath).with_name("shadow.blend")), compress=True)

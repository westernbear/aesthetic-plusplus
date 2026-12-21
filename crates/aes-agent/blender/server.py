"""Runs bpy programs for aes_agent::BlenderBpy.

One JSON request per stdin line: {"program", "gltf", "sidecar"}. Each program runs in an
empty factory scene; its scene is written as GLB plus the sidecar JSON `import_gltf` reads.
One reply line per request, {"ok": true} or {"error", "line"}, on what was stdout; Blender's
own output, the programs' included, goes to stderr from here on.
"""

import json
import math
import os
import traceback

import bpy
from mathutils import Vector


# Blender's C output is block-buffered: a flush can end mid-line, and a reply written after it
# would join that line.
REPLIES = os.fdopen(os.dup(1), "w")
os.dup2(2, 1)


def reply(**fields):
    REPLIES.write(json.dumps(fields) + "\n")
    REPLIES.flush()


def y_up(v):
    """Blender's Z-up axes as glTF's Y-up ones, as the exporter turns them."""
    return [v[0], v[2], -v[1]]


def uniform_world(world):
    """The world's color and strength when it is one uniform color, else None."""
    if world is None:
        return {"color": [0.0, 0.0, 0.0], "strength": 1.0}
    if not world.use_nodes:
        return {"color": list(world.color), "strength": 1.0}
    nodes = world.node_tree.nodes
    backgrounds = [n for n in nodes if n.type == "BACKGROUND"]
    if len(nodes) != 2 or len(backgrounds) != 1:
        return None
    color, strength = backgrounds[0].inputs["Color"], backgrounds[0].inputs["Strength"]
    if color.is_linked or strength.is_linked:
        return None
    return {"color": list(color.default_value)[:3], "strength": strength.default_value}


def animated(block):
    return block is not None and block.animation_data is not None and block.animation_data.action is not None


def sidecar(scene):
    render, view = scene.render, scene.view_settings
    losses = []
    world = uniform_world(scene.world)
    if world is None:
        losses.append("world")
    plain = {"BSDF_PRINCIPLED", "OUTPUT_MATERIAL"}
    for material in bpy.data.materials:
        if material.users and material.use_nodes and any(n.type not in plain for n in material.node_tree.nodes):
            losses.append("materials")
            break
    if view.view_transform != "AgX" or not (view.look == "None" or "Punchy" in view.look) or view.use_curve_mapping:
        losses.append("grade")
    camera = scene.camera
    lens = camera.data
    if animated(lens) or lens.type != "PERSP" or lens.shift_x or lens.shift_y:
        losses.append("camera")
    lights = []
    for o in scene.objects:
        if o.type != "LIGHT" or not o.visible_get():
            continue
        light, m = o.data, o.matrix_world
        if animated(o) or animated(light) or (o.parent is not None and animated(o.parent)):
            losses.append("lights")
        if light.type == "AREA":
            size = [light.size, light.size_y if light.shape in ("RECTANGLE", "ELLIPSE") else light.size]
            size = [s * max(o.scale) for s in size]
        elif light.type in ("POINT", "SPOT"):
            size = [2.0 * light.shadow_soft_size] * 2
        else:
            size = [0.0, 0.0]
        lights.append({
            "name": o.name,
            "kind": light.type,
            "size": size,
            "angle": getattr(light, "angle", 0.0),
            "energy": light.energy,
            "color": list(light.color),
            "position": y_up(m.translation),
            "direction": y_up((m.to_3x3() @ Vector((0.0, 0.0, -1.0))).normalized()),
        })
    dof = lens.dof
    return {
        "blender": bpy.app.version_string,
        "fps": render.fps / render.fps_base,
        "frame_start": scene.frame_start,
        "frame_end": scene.frame_end,
        "resolution": [
            max(1, round(render.resolution_x * render.resolution_percentage / 100)),
            max(1, round(render.resolution_y * render.resolution_percentage / 100)),
        ],
        "shutter": render.motion_blur_shutter if render.use_motion_blur else None,
        "camera": camera.name,
        "fstop": dof.aperture_fstop if dof.use_dof else None,
        "world": world,
        "transparent": render.film_transparent,
        "exposure": view.exposure,
        "punchy": "Punchy" in view.look,
        "lights": lights,
        "losses": sorted(set(losses)),
    }


def run(request):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    try:
        exec(compile(request["program"], "<program>", "exec"), {"__name__": "__main__", "bpy": bpy})
    except BaseException as e:
        frames = [f.lineno for f in traceback.extract_tb(e.__traceback__) if f.filename == "<program>"]
        line = frames[-1] if frames else getattr(e, "lineno", None)
        return reply(error=f"{type(e).__name__}: {e}", line=line)
    scene = bpy.context.scene
    if scene.camera is None:
        return reply(error="RuntimeError: the scene has no camera; set bpy.context.scene.camera", line=None)
    # Lights and the sidecar are read on the last frame, the rest pose.
    scene.frame_set(scene.frame_end)
    bpy.ops.export_scene.gltf(
        filepath=request["gltf"],
        export_format="GLB",
        export_yup=True,
        export_apply=True,
        export_cameras=True,
        export_lights=False,
        export_animations=True,
        export_animation_mode="SCENE",
        export_force_sampling=True,
        export_texcoords=False,
        export_image_format="NONE",
    )
    with open(request["sidecar"], "w") as f:
        json.dump(sidecar(scene), f)
    reply(ok=True)


for line in os.fdopen(0):
    try:
        run(json.loads(line))
    except BaseException:
        reply(error="internal: " + traceback.format_exc(), line=None)

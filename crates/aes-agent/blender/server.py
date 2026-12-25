"""Runs bpy programs for aes_agent::BlenderBpy.

One JSON request per stdin line, one reply line each on what was stdout: {"ok": true} or
{"error", "line"}. Blender's own output, the programs' included, goes to stderr from here on.
Each program starts from an empty factory scene. A request either
- brings its scene out, {"program", "gltf", "sidecar"}: as GLB plus the sidecar JSON
  `import_gltf` reads; or
- renders it with Cycles, {"program", "patch", "cameras", "dir", "size", "samples", "quick"},
  changed as `patch.py` says when "patch" is not null; the reply's "made" has each camera's
  name and picture. A program that runs again right after is not run again: the last patch is
  taken back; or
- writes it so changed as a .blend file, {"program", "patch", "save"}.
"""

import json
import math
import os
import sys
import traceback

import bpy
import numpy as np
from mathutils import Vector

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import patch  # noqa: E402
import shaders  # noqa: E402


# Blender's C output is block-buffered: a flush can end mid-line, and a reply written after it
# would join that line.
REPLIES = os.fdopen(os.dup(1), "w")
os.dup2(2, 1)

# Numbers one mesh's shape keys may take in the export.
MOST_SHAPES = 60_000_000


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
    end = world.node_tree.get_output_node("CYCLES") or world.node_tree.get_output_node("ALL")
    if end is None or not end.inputs["Surface"].is_linked:
        return {"color": [0.0, 0.0, 0.0], "strength": 1.0}
    ground = end.inputs["Surface"].links[0].from_node
    if ground.type != "BACKGROUND":
        return None
    color, strength = ground.inputs["Color"], ground.inputs["Strength"]
    if color.is_linked or strength.is_linked:
        return None
    return {"color": list(color.default_value)[:3], "strength": strength.default_value}


def animated(block):
    return block is not None and block.animation_data is not None and block.animation_data.action is not None


def rendered(o):
    seen = o.visible_camera or o.visible_diffuse or o.visible_glossy or o.visible_transmission or o.visible_shadow
    return not o.hide_render and seen and o.name in bpy.context.view_layer.objects


def lamps(scene, losses):
    for o in scene.objects:
        if o.type != "LIGHT" or not rendered(o):
            continue
        light, m = o.data, o.matrix_world
        if animated(o) or animated(light) or (o.parent is not None and animated(o.parent)):
            losses.add("lights")
        grown = max(m.to_scale())
        if light.type == "AREA":
            if light.shape in ("DISK", "ELLIPSE") or light.spread < math.pi - 1e-3:
                losses.add("lights")
            size = [light.size, light.size_y if light.shape in ("RECTANGLE", "ELLIPSE") else light.size]
            size = [s * grown for s in size]
        elif light.type in ("POINT", "SPOT"):
            size = [2.0 * light.shadow_soft_size * grown] * 2
        else:
            size = [0.0, 0.0]
        yield {
            "name": o.name,
            "kind": light.type,
            "size": size,
            "angle": getattr(light, "angle", 0.0),
            "cone": getattr(light, "spot_size", 0.0),
            "blend": getattr(light, "spot_blend", 0.0),
            "energy": light.energy,
            "color": list(light.color),
            "position": y_up(m.translation),
            "direction": y_up((m.to_3x3() @ Vector((0.0, 0.0, -1.0))).normalized()),
        }


def spaces():
    """Where Generated coordinates start and how far they reach, in each mesh object's own frame."""
    out = {}
    for o in bpy.context.scene.objects:
        if o.type == "MESH" and rendered(o):
            data = o.data
            out[o.name] = {
                "low": [c - s for c, s in zip(data.texspace_location, data.texspace_size)],
                "size": [2.0 * s for s in data.texspace_size],
                "scale": list(o.matrix_world.to_scale()),
            }
    return out


def read_materials(losses):
    out = {}
    for material in bpy.data.materials:
        if material.users and not material.is_grease_pencil:
            out[material.name], lost = shaders.read(material)
            if lost:
                losses.add("materials")
    return out


def on_uvs(material):
    """Whether any of a material's fields is laid on UVs."""
    return '"uv"' in json.dumps(material)


def sidecar(scene, boxes, shapes, materials, losses):
    render, view = scene.render, scene.view_settings
    world = uniform_world(scene.world)
    if world is None:
        losses.add("world")
    else:
        # Whether it gives light, and whether the camera sees it.
        seen = scene.world.cycles_visibility if scene.world else None
        world["lit"], world["seen"] = seen is None or seen.diffuse, seen is None or seen.camera
        if seen is not None and seen.glossy != seen.diffuse:
            losses.add("world")
    tonemap = {"AgX": "agx_punchy" if "Punchy" in view.look else "agx", "Standard": "srgb"}.get(view.view_transform, "filmic")
    if view.view_transform not in ("AgX", "Filmic", "Standard") or view.use_curve_mapping or not (
        tonemap == "agx_punchy" or view.look == "None" or view.look.endswith("Medium Contrast")
    ):
        losses.add("grade")
    lens = scene.camera.data
    if animated(lens) or lens.type == "PANO":
        losses.add("camera")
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
        "camera": scene.camera.name,
        "fstop": dof.aperture_fstop if dof.use_dof else None,
        "world": world,
        "transparent": render.film_transparent,
        "exposure": view.exposure,
        "tonemap": tonemap,
        "lights": list(lamps(scene, losses)),
        "shift": [lens.shift_x, lens.shift_y],
        "materials": materials,
        "spaces": boxes,
        "shapes": shapes,
        "losses": sorted(losses),
    }


def realize(scene):
    """Has geometry nodes give their instances as meshes, which is all the export takes."""
    done = {}
    for o in scene.objects:
        for modifier in o.modifiers:
            if modifier.type != "NODES" or modifier.node_group is None:
                continue
            tree = modifier.node_group
            if tree.name not in done:
                done[tree.name] = made = tree.copy()
                for end in [n for n in made.nodes if n.type == "GROUP_OUTPUT"]:
                    for link in [link for s in end.inputs if s.type == "GEOMETRY" for link in s.links]:
                        solid = made.nodes.new("GeometryNodeRealizeInstances")
                        source, sink = link.from_socket, link.to_socket
                        made.links.new(source, solid.inputs[0])
                        made.links.new(solid.outputs[0], sink)
            kept = {k: modifier[k] for k in modifier.keys()}
            modifier.node_group = done[tree.name]
            for k, v in kept.items():
                modifier[k] = v
    bpy.context.view_layer.update()


def evaluated(o):
    return o.evaluated_get(bpy.context.evaluated_depsgraph_get())


def places(mesh):
    at = np.empty(3 * len(mesh.vertices), np.float32)
    mesh.vertices.foreach_get("co", at)
    return at


def bake(scene):
    """Applies every modifier, keeping shape keys, which the exporter drops when it applies them.
    Returns each keyed object's weights."""
    keyed = {}
    for o in [o for o in scene.objects if o.type == "MESH" and rendered(o)]:
        keys = o.data.shape_keys
        if keys is None or len(keys.key_blocks) < 2:
            if o.modifiers:
                mesh = bpy.data.meshes.new_from_object(evaluated(o), preserve_all_data_layers=True, depsgraph=bpy.context.evaluated_depsgraph_get())
                o.modifiers.clear()
                o.data = mesh
            continue
        # A driver would undo the weights set here.
        keys.animation_data_clear()
        blocks = [k for k in keys.key_blocks[1:] if not k.mute]
        weights = {k.name: k.value for k in blocks}
        for k in keys.key_blocks:
            k.slider_min, k.slider_max, k.value = min(k.slider_min, 0.0), max(k.slider_max, 1.0), 0.0
        rest = bpy.data.meshes.new_from_object(evaluated(o), preserve_all_data_layers=True, depsgraph=bpy.context.evaluated_depsgraph_get())
        base, moved = places(rest), {}
        for k in blocks:
            if len(base) * (len(moved) + 1) > MOST_SHAPES:
                break
            k.value = 1.0
            bent = evaluated(o).to_mesh()
            if 3 * len(bent.vertices) == len(base):
                moved[k.name] = places(bent)
            k.value = 0.0
        o.modifiers.clear()
        o.shape_key_clear()
        o.data = rest
        if moved:
            o.shape_key_add(name="Basis", from_mix=False)
            for name, at in moved.items():
                o.shape_key_add(name=name, from_mix=False).data.foreach_set("co", at)
            keyed[o.name] = {name: weights[name] for name in moved}
    bpy.context.view_layer.update()
    return keyed


class Loaded:
    """The program whose scene is open, None when something changed it past taking back."""

    program = None
    patch = patch.Patch()


def load(program):
    if Loaded.program == program:
        return Loaded.patch.revert()
    Loaded.program, Loaded.patch = None, patch.Patch()
    bpy.ops.wm.read_factory_settings(use_empty=True)
    exec(compile(program, "<program>", "exec"), {"__name__": "__main__", "bpy": bpy})
    scene = bpy.context.scene
    if scene.camera is None:
        raise RuntimeError("the scene has no camera; set bpy.context.scene.camera")
    # Everything is read on the last frame, the rest pose.
    scene.frame_set(scene.frame_end)
    Loaded.program = program


def export(request):
    scene = bpy.context.scene
    boxes, losses = spaces(), set()
    materials = read_materials(losses)
    # From here on the scene is not the program's any more.
    Loaded.program = None
    realize(scene)
    for mesh in {o.data for o in scene.objects if o.type == "MESH"}:
        # Shaders read the UV map marked for rendering; the import, the first.
        for name in [layer.name for layer in mesh.uv_layers if not layer.active_render]:
            mesh.uv_layers.remove(mesh.uv_layers[name])
    keyed = any(o.type == "MESH" and o.data.shape_keys is not None and rendered(o) for o in scene.objects)
    shapes = bake(scene) if keyed else {}
    bpy.ops.export_scene.gltf(
        filepath=request["gltf"],
        export_format="GLB",
        export_yup=True,
        export_apply=not keyed,
        export_cameras=True,
        export_lights=False,
        export_animations=True,
        export_animation_mode="SCENE",
        export_force_sampling=True,
        export_morph=True,
        export_morph_normal=False,
        # Weights do not move in the IR. Blender 3.6 cannot leave them out, and nothing reads them.
        **({} if shaders.OLD else {"export_morph_animation": False}),
        export_skins=False,
        use_renderable=True,
        export_texcoords=any(on_uvs(m) for m in materials.values()),
        export_image_format="NONE",
    )
    with open(request["sidecar"], "w") as f:
        json.dump(sidecar(scene, boxes, shapes, materials, losses), f)


def run(request):
    try:
        load(request["program"])
    except BaseException as e:
        frames = [f.lineno for f in traceback.extract_tb(e.__traceback__) if f.filename == "<program>"]
        line = frames[-1] if frames else getattr(e, "lineno", None)
        return reply(error=f"{type(e).__name__}: {e}", line=line)
    if "gltf" in request:
        export(request)
    else:
        if request["patch"] is not None:
            Loaded.patch.apply(request["patch"])
        if "save" in request:
            for name in request["patch"]["hide"]:
                Loaded.patch.put(bpy.data.objects[name], "hide_viewport", True)
            bpy.ops.wm.save_as_mainfile(filepath=request["save"], copy=True, check_existing=False)
            return reply(ok=True)
        shot = [request[k] for k in ("cameras", "dir", "size", "samples", "quick")]
        return reply(ok=True, made=patch.render(*shot))
    reply(ok=True)


for line in os.fdopen(0):
    try:
        run(json.loads(line))
    except BaseException:
        Loaded.program = None
        reply(error="internal: " + traceback.format_exc(), line=None)

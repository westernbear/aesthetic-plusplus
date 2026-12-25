"""Changes to the open Blender scene that can be taken back.

`Patch.apply` takes what `bpy.rs` found different between two scenes and makes the same changes
to the Blender scene the first one came from. Everything it does not name stays as the file has
it, down to what the IR cannot hold. Matrices are lists of rows in Blender's axes.
"""

import os

import bpy
import numpy as np
from mathutils import Matrix

import shaders


class Patch:
    def __init__(self):
        self.undo = []

    def revert(self):
        for back in reversed(self.undo):
            back()
        self.undo.clear()
        # Until then `matrix_world`, which the next moves start from, is what the patch made it.
        bpy.context.view_layer.update()

    def put(self, owner, name, value):
        old = getattr(owner, name)
        if hasattr(old, "__len__") and not isinstance(old, str):
            old = tuple(old)
        self.undo.append(lambda: setattr(owner, name, old))
        setattr(owner, name, value)

    def made(self, blocks, block):
        """`block`, new in `bpy.data`'s collection `blocks`: it goes when the patch does."""
        self.undo.append(lambda: blocks.remove(block))
        return block

    def add(self, name, data):
        o = self.made(bpy.data.objects, bpy.data.objects.new(name, data))
        bpy.context.scene.collection.objects.link(o)
        return o

    def apply(self, patch):
        objects, scene = bpy.data.objects, bpy.context.scene
        self.places({o["name"]: Matrix(o["by"]) @ objects[o["name"]].matrix_world for o in patch["moves"]})
        for name in patch["hide"]:
            self.put(objects[name], "hide_render", True)
        for o in patch["morphs"]:
            blocks = objects[o["name"]].data.shape_keys.key_blocks
            for key, weight in o["weights"].items():
                block = blocks[key]
                self.put(block, "slider_min", min(block.slider_min, weight))
                self.put(block, "slider_max", max(block.slider_max, weight))
                self.put(block, "value", weight)
        for light in patch["lights"]:
            self.light(light)
        for mesh in patch["meshes"]:
            self.mesh(mesh)
        for material in patch["materials"]:
            self.material(material)
        camera = patch["camera"]
        if camera is not None:
            data = scene.camera.data
            if camera["matrix"] is not None:
                self.places({scene.camera.name: Matrix(camera["matrix"])})
            self.put(data, "lens", data.lens * camera["zoom"])
            self.put(data, "shift_x", data.shift_x + camera["shift"][0])
            self.put(data, "shift_y", data.shift_y + camera["shift"][1])
            if camera["fstop"] is not None:
                self.put(data.dof, "use_dof", camera["fstop"] > 0.0)
                self.put(data.dof, "focus_object", None)
                self.put(data.dof, "focus_distance", camera["focus"])
                self.put(data.dof, "aperture_fstop", max(camera["fstop"], 0.1))
        if patch["world"] is not None:
            self.world(patch["world"])
        if patch["tonemap"] is not None:
            views = {"agx": "AgX", "agx_punchy": "AgX", "filmic": "Filmic", "srgb": "Standard"}
            self.put(scene.view_settings, "view_transform", views[patch["tonemap"]])
            looks = {"agx_punchy": "AgX - Punchy"}
            self.put(scene.view_settings, "look", looks.get(patch["tonemap"], "None"))
        if patch["exposure"] != 0.0:
            self.put(scene.view_settings, "exposure", scene.view_settings.exposure + patch["exposure"])
        bpy.context.view_layer.update()

    def places(self, targets):
        """Moves each named object to a world matrix. What hangs under one stays where it was
        unless it is named too."""
        objects = bpy.data.objects
        for name in list(targets):
            for child in objects[name].children_recursive:
                targets.setdefault(child.name, child.matrix_world.copy())

        def depth(name):
            above = objects[name].parent
            return 0 if above is None else 1 + depth(above.name)

        for name in sorted(targets, key=depth):
            o = objects[name]
            # Constraints and keyed channels would put it back.
            for c in o.constraints:
                self.put(c, "mute", True)
            if o.animation_data is not None and o.animation_data.action is not None:
                self.put(o.animation_data, "action", None)
            basis = o.matrix_basis.copy()
            self.undo.append(lambda o=o, basis=basis: setattr(o, "matrix_basis", basis))
            o.matrix_world = targets[name]
            bpy.context.view_layer.update()

    def light(self, light):
        name = light["name"]
        if light["new"]:
            o = self.add(name, self.made(bpy.data.lights, bpy.data.lights.new(name, light["kind"])))
            o.matrix_world = Matrix(light["matrix"])
        else:
            o = bpy.data.objects[name]
            if light["matrix"] is not None:
                self.places({name: Matrix(light["matrix"]) @ o.matrix_world})
        if o.data.users > 1:
            self.put(o, "data", self.made(bpy.data.lights, o.data.copy()))
        self.put(o.data, "type", light["kind"])
        # `o.data` is read again each time: another type is another class.
        for key, value in light["set"].items():
            self.put(o.data, key, value)

    def world(self, world):
        w = self.made(bpy.data.worlds, bpy.data.worlds.new("aes"))
        w.use_nodes = True
        tree = w.node_tree
        ground = next(n for n in tree.nodes if n.type == "BACKGROUND")
        ground.inputs["Color"].default_value = (*world["color"], 1.0)
        ground.inputs["Strength"].default_value = world["strength"]
        if world["backdrop"] is not None:
            # The camera's own rays see another ground.
            behind, path, mix = (tree.nodes.new("ShaderNode" + k) for k in ("Background", "LightPath", "MixShader"))
            behind.inputs["Color"].default_value = (*world["backdrop"], 1.0)
            tree.links.new(path.outputs["Is Camera Ray"], mix.inputs[0])
            tree.links.new(ground.outputs[0], mix.inputs[1])
            tree.links.new(behind.outputs[0], mix.inputs[2])
            tree.links.new(mix.outputs[0], tree.get_output_node("ALL").inputs["Surface"])
        w.cycles_visibility.camera = world["seen"]
        self.put(bpy.context.scene, "world", w)

    def new_material(self, params):
        m = self.made(bpy.data.materials, bpy.data.materials.new("aes"))
        m.use_nodes = True
        m.node_tree.nodes.clear()
        shaders.write(m, params, set(params), (1.0, 1.0, 1.0))
        return m

    def mesh(self, mesh):
        """A mesh from a file of f32 positions and normals, u32 corners and parts, and f32 UVs."""
        raw = np.fromfile(mesh["file"], np.uint32)
        nv, nt = mesh["vertices"], mesh["triangles"]
        at, normal, corner, part, uv = np.split(raw, np.cumsum([3 * nv, 3 * nv, 3 * nt, nt]))
        data = self.made(bpy.data.meshes, bpy.data.meshes.new(mesh["name"]))
        data.vertices.add(nv)
        data.vertices.foreach_set("co", at.view(np.float32))
        data.loops.add(3 * nt)
        data.loops.foreach_set("vertex_index", corner.view(np.int32))
        data.polygons.add(nt)
        data.polygons.foreach_set("loop_start", np.arange(0, 3 * nt, 3, dtype=np.int32))
        data.polygons.foreach_set("material_index", part.view(np.int32))
        data.polygons.foreach_set("use_smooth", np.ones(nt, dtype=bool))
        if uv.size:
            corners = uv.view(np.float32).reshape(-1, 2)[corner]
            data.uv_layers.new(name="UVMap").data.foreach_set("uv", corners.ravel())
        data.update()
        # Drops what no mesh may hold, such as a triangle listed twice.
        data.validate()
        if hasattr(data, "use_auto_smooth"):
            # Before Blender 4.1 a mesh shows normals of its own only so.
            data.use_auto_smooth = True
        data.normals_split_custom_set_from_vertices(normal.view(np.float32).reshape(-1, 3))
        o = self.add(mesh["name"], data)
        for m in mesh["materials"]:
            kept = bpy.data.materials.get(m["keep"]) if m["keep"] is not None else None
            data.materials.append(kept or self.new_material(m["params"]))
        o.matrix_world = Matrix(mesh["matrix"])

    def material(self, m):
        """One material as `m["params"]` have it: for everything that wears it, or for some
        parts of some objects."""
        old = bpy.data.materials.get(m["name"]) if m["name"] is not None else None
        worn = [(bpy.data.objects[name], part) for name, part in m["on"]]
        if old is None:
            new = self.new_material(m["params"])
        else:
            new = self.made(bpy.data.materials, old.copy())
            shaders.write(new, m["params"], set(m["changed"]), tuple(worn[0][0].matrix_world.to_scale()))
        if old is not None and m["everywhere"]:
            # Whatever puts it there, geometry nodes too.
            old.user_remap(new)
            self.undo.append(lambda: new.user_remap(old))
            return
        for o, part in worn:
            if not o.material_slots:
                self.put(o, "data", self.made(bpy.data.meshes, o.data.copy()))
                o.data.materials.append(None)
            slot = o.material_slots[slot_of(o, part)]
            self.put(slot, "link", "OBJECT")
            self.put(slot, "material", new)


def slot_of(o, part):
    """The slot of an object's `part`th primitive: the exporter makes one for each slot in use."""
    seen = o.evaluated_get(bpy.context.evaluated_depsgraph_get()).to_mesh()
    used = np.empty(len(seen.polygons), np.int32)
    seen.polygons.foreach_get("material_index", used)
    used = [int(i) for i in np.unique(used) if i < len(o.material_slots)] or [0]
    return used[min(part, len(used) - 1)]


def render(cameras, folder, size, samples, quick):
    """Renders with Cycles from the scene's camera, or from each of `cameras` there is, into
    `folder`. `quick` denoises and keeps what the next render can use. Returns each camera's
    name and picture."""
    scene = bpy.context.scene
    r = scene.render
    r.engine = "CYCLES"
    prefs = bpy.context.preferences.addons["cycles"].preferences
    for kind in ("OPTIX", "CUDA", "HIP", "METAL", "ONEAPI"):
        try:
            prefs.compute_device_type = kind
        except TypeError:
            continue
        prefs.get_devices()
        if any(d.type == kind for d in prefs.devices):
            for d in prefs.devices:
                d.use = d.type == kind
            scene.cycles.device = "GPU"
            break
    r.resolution_x, r.resolution_y = size
    scene.cycles.samples = samples
    r.image_settings.file_format = "PNG"
    r.image_settings.color_mode = "RGB"
    r.image_settings.color_depth = "8"
    if quick:
        r.resolution_percentage = 100
        r.use_persistent_data = True
        scene.cycles.use_denoising = True
    kept, made = scene.camera, []
    for i, name in enumerate([kept.name] if cameras is None else cameras):
        if name not in bpy.data.objects:
            continue
        scene.camera = bpy.data.objects[name]
        r.filepath = os.path.join(folder, f"shot_{i}.png")
        bpy.ops.render.render(write_still=True)
        made.append([name, r.filepath])
    scene.camera = kept
    return made

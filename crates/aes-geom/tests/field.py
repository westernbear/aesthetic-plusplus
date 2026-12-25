"""Writes field.json, what Blender's own texture nodes give at a few points:
blender -b --factory-startup -P crates/aes-geom/tests/field.py"""

import json
import os

import bpy

POINTS = [(0.13, 0.27, -0.41), (1.9, -0.6, 0.35), (-2.3, 4.1, 7.7), (0.501, 0.499, 0.02), (-0.75, -1.25, 0.0), (12.3, 0.9, -3.3)]
D3 = {"noise_dimensions": "3D"}
D4 = {"noise_dimensions": "4D"}
V3 = {"voronoi_dimensions": "3D"}
V4 = {"voronoi_dimensions": "4D"}
NOISE = {"Scale": 1.7, "Detail": 2.5, "Roughness": 0.6, "Lacunarity": 2.1, "Distortion": 0.4}
CELLS = {"Scale": 1.3, "Randomness": 0.8}
WAVE = {"Scale": 0.7, "Distortion": 1.5, "Detail": 2.0, "Detail Scale": 1.2, "Detail Roughness": 0.45, "Phase Offset": 0.3}
BRICK = {"Scale": 1.1, "Mortar Size": 0.03, "Mortar Smooth": 0.0, "Bias": 0.0, "Brick Width": 0.5, "Row Height": 0.25,
         "Color1": (1, 0, 0, 1), "Color2": (0, 1, 0, 1), "Mortar": (0, 0, 1, 1)}

# name: node type, its properties, its inputs, the output to read
CASES = {
    "noise": ("ShaderNodeTexNoise", D3, NOISE, 0),
    "noise_color": ("ShaderNodeTexNoise", D3, NOISE, 1),
    "noise_4d": ("ShaderNodeTexNoise", D4, {**NOISE, "W": 0.8}, 1),
    "cells_f1": ("ShaderNodeTexVoronoi", {**V3, "feature": "F1"}, CELLS, "Distance"),
    "cells_f2": ("ShaderNodeTexVoronoi", {**V3, "feature": "F2"}, CELLS, "Distance"),
    "cells_color": ("ShaderNodeTexVoronoi", {**V3, "feature": "F1"}, CELLS, "Color"),
    "cells_edge": ("ShaderNodeTexVoronoi", {**V3, "feature": "DISTANCE_TO_EDGE"}, CELLS, "Distance"),
    "cells_4d_f2": ("ShaderNodeTexVoronoi", {**V4, "feature": "F2"}, {**CELLS, "W": 0.6}, "Distance"),
    "cells_4d_color": ("ShaderNodeTexVoronoi", {**V4, "feature": "F1"}, {**CELLS, "W": 0.6}, "Color"),
    "wave_bands": ("ShaderNodeTexWave", {"wave_type": "BANDS", "bands_direction": "X", "wave_profile": "SIN"}, WAVE, 1),
    "wave_rings": ("ShaderNodeTexWave", {"wave_type": "RINGS", "rings_direction": "Z", "wave_profile": "TRI"}, WAVE, 1),
    "checker": ("ShaderNodeTexChecker", {}, {"Scale": 2.3, "Color1": (1, 0, 0, 1), "Color2": (0, 1, 0, 1)}, 0),
    "brick": ("ShaderNodeTexBrick", {"offset": 0.5, "offset_frequency": 2, "squash": 1.0}, BRICK, 0),
    "gradient_radial": ("ShaderNodeTexGradient", {"gradient_type": "RADIAL"}, {}, 1),
    "gradient_easing": ("ShaderNodeTexGradient", {"gradient_type": "EASING"}, {}, 1),
}


def value(kind, props, inputs, output):
    mesh = bpy.data.meshes.new("points")
    mesh.from_pydata(POINTS, [], [])
    obj = bpy.data.objects.new("points", mesh)
    bpy.context.scene.collection.objects.link(obj)
    tree = bpy.data.node_groups.new("read", "GeometryNodeTree")
    tree.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
    tree.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
    source, sink = tree.nodes.new("NodeGroupInput"), tree.nodes.new("NodeGroupOutput")
    node = tree.nodes.new(kind)
    for k, v in props.items():
        setattr(node, k, v)
    for k, v in inputs.items():
        next(s for s in node.inputs if s.name == k and s.enabled).default_value = v
    where = tree.nodes.new("GeometryNodeInputPosition")
    tree.links.new(where.outputs[0], node.inputs["Vector"])
    store = tree.nodes.new("GeometryNodeStoreNamedAttribute")
    store.data_type, store.domain = "FLOAT_VECTOR", "POINT"
    store.inputs["Name"].default_value = "read"
    out = node.outputs[output] if isinstance(output, int) else next(s for s in node.outputs if s.name == output and s.enabled)
    # A color or a number both reach a vector socket unchanged.
    tree.links.new(source.outputs[0], store.inputs["Geometry"])
    tree.links.new(out, next(s for s in store.inputs if s.name == "Value" and s.enabled))
    tree.links.new(store.outputs[0], sink.inputs[0])
    obj.modifiers.new("read", "NODES").node_group = tree
    seen = obj.evaluated_get(bpy.context.evaluated_depsgraph_get()).data
    return [[round(c, 6) for c in d.vector] for d in seen.attributes["read"].data]


found = {name: value(*case) for name, case in CASES.items()}
path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "field.json")
with open(path, "w", newline="\n") as f:
    lines = [f'  "points": {json.dumps(POINTS)}', *(f'  "{k}": {json.dumps(v)}' for k, v in found.items())]
    f.write("{\n" + ",\n".join(lines) + "\n}\n")

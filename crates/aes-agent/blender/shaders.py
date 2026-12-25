"""Blender materials as the IR's, both ways.

`read` gives every parameter of a material as a field (`aes_ir::Field`'s JSON): the graph behind
each socket of a Principled BSDF, with mixed shaders blended a parameter at a time. `write` builds
the nodes of such fields again. Colors are linear Rec.709 here, and `bpy.rs` converts them.

A coordinate read from Blender (`coord`) is in Blender's axes, and `bpy.rs` turns it into the
node's frame. A field that is written is already in the node's frame.

Works in Blender 3.6 and from 4.2 on. The Principled BSDF before 4.0 (`OLD`) has other sockets,
and what they mean differs in places.
"""

import json
import math

import bpy
import numpy as np

# Field nodes one material may take: a graph's shared nodes are repeated wherever they are used.
MOST = 600


def const(v):
    return {"kind": "constant", "value": float(v)}


def tint(c):
    return {"kind": "tint", "color": [float(v) for v in list(c)[:3]]}


def coord(space):
    return {"kind": "coord", "space": space}


def number(f):
    """The one number of a constant field, else None."""
    if f["kind"] == "constant":
        return f["value"]
    if f["kind"] == "tint":
        return sum(f["color"]) / 3.0
    return None


def triple(f):
    if f["kind"] == "constant":
        return [f["value"]] * 3
    if f["kind"] == "tint":
        return f["color"]
    if f["kind"] == "join" and all(number(f[k]) is not None for k in "xyz"):
        return [number(f[k]) for k in "xyz"]
    return None


def grey(f):
    """Whether a field's three numbers are one number."""
    kind = f["kind"]
    if kind in ("constant", "gradient", "wave", "rim", "part"):
        return True
    if kind == "tint":
        return len(set(f["color"])) == 1
    if kind == "noise":
        return not f["color"]
    if kind == "cells":
        return f["feature"] != "color"
    if kind == "ramp":
        return all(len(set(s["color"])) == 1 for s in f["stops"])
    if kind in ("math", "blend"):
        return f.get("op") in ("magnitude", "luminance") or grey(f["a"]) and grey(f["b"])
    if kind == "checker":
        return grey(f["a"]) and grey(f["b"])
    if kind == "brick":
        return grey(f["a"]) and grey(f["b"]) and grey(f["mortar"])
    return False


def one(f):
    """`f` as the one number a value socket reads."""
    if grey(f):
        return f
    v = triple(f)
    if v is not None:
        return const(sum(v) / 3.0)
    r, g, b = ({"kind": "part", "of": f, "channel": c} for c in "rgb")
    return op("multiply", op("add", op("add", r, g), b), const(1.0 / 3.0))


FOLD = {
    "add": lambda a, b: a + b,
    "subtract": lambda a, b: a - b,
    "multiply": lambda a, b: a * b,
    "divide": lambda a, b: a / b if b else 0.0,
    "minimum": min,
    "maximum": max,
    "absolute": lambda a, b: abs(a),
    "clamp": lambda a, b: min(max(a, 0.0), 1.0),
    "power": lambda a, b: a**b if a > 0.0 else 0.0,
}


def op(name, a, b=None):
    b = const(0.0) if b is None else b
    x, y = triple(a), triple(b)
    if name == "luminance" and x is not None:
        return const(0.2126 * x[0] + 0.7152 * x[1] + 0.0722 * x[2])
    if name in FOLD and x is not None and y is not None:
        v = [FOLD[name](p, q) for p, q in zip(x, y)]
        return const(v[0]) if a["kind"] == b["kind"] == "constant" else tint(v)
    if (name == "multiply" and y == [1.0] * 3) or (name in ("add", "subtract") and y == [0.0] * 3):
        return a
    if (name == "multiply" and x == [1.0] * 3) or (name == "add" and x == [0.0] * 3):
        return b
    return {"kind": "math", "op": name, "a": a, "b": b}


def blend(a, b, amount, mode="mix"):
    if mode == "mix":
        f = number(amount)
        if a == b or f == 0.0:
            return a
        if f == 1.0:
            return b
        x, y = triple(a), triple(b)
        if f is not None and x is not None and y is not None:
            v = [p + (q - p) * f for p, q in zip(x, y)]
            return const(v[0]) if a["kind"] == b["kind"] == "constant" else tint(v)
    return {"kind": "blend", "mode": mode, "amount": amount, "a": a, "b": b}


MATH = {
    "ADD": "add", "SUBTRACT": "subtract", "MULTIPLY": "multiply", "DIVIDE": "divide", "POWER": "power",
    "MINIMUM": "minimum", "MAXIMUM": "maximum", "GREATER_THAN": "greater", "LESS_THAN": "less", "MODULO": "modulo",
    "FLOORED_MODULO": "modulo", "SNAP": "snap", "SINE": "sine", "COSINE": "cosine", "ABSOLUTE": "absolute",
    "FRACT": "fraction", "FRACTION": "fraction", "SQRT": "square_root", "SMOOTH_MIN": "minimum",
    "SMOOTH_MAX": "maximum", "LENGTH": "magnitude", "NORMALIZE": "normalize",
}
BLENDS = {m.upper(): m for m in (
    "mix", "add", "subtract", "multiply", "screen", "overlay", "soft_light", "linear_light", "darken", "lighten",
    "difference", "divide",
)}
FEATURES = {"F1": "f1", "SMOOTH_F1": "f1", "F2": "f2", "DISTANCE_TO_EDGE": "edge", "N_SPHERE_RADIUS": "edge"}
EASES = {"LINEAR": "linear", "EASE": "smooth", "CARDINAL": "smooth", "B_SPLINE": "smooth", "CONSTANT": "step"}
GRADIENTS = {
    "LINEAR": "linear", "QUADRATIC": "quadratic", "EASING": "easing", "DIAGONAL": "diagonal",
    "SPHERICAL": "spherical", "QUADRATIC_SPHERE": "quadratic_sphere", "RADIAL": "radial",
}
PROFILES = {"SIN": "sine", "SAW": "saw", "TRI": "triangle"}

# What a surface is before a shader says otherwise.
PLAIN = {
    "base_color": const(0.8), "base_metalness": const(0.0), "specular_roughness": const(0.5),
    "specular_weight": const(1.0), "specular_color": const(1.0), "specular_ior": const(1.5),
    "specular_roughness_anisotropy": const(0.0), "transmission_weight": const(0.0), "transmission_color": const(1.0),
    "subsurface_weight": const(0.0), "subsurface_color": const(0.8), "subsurface_radius": const(0.05),
    "subsurface_radius_scale": tint((1.0, 0.2, 0.1)), "coat_weight": const(0.0), "coat_roughness": const(0.03),
    "coat_ior": const(1.5), "coat_color": const(1.0), "fuzz_weight": const(0.0), "fuzz_color": const(1.0),
    "fuzz_roughness": const(0.5), "thin_film_thickness": const(0.0), "thin_film_ior": const(1.33),
    "emission_color": const(1.0), "emission_luminance": const(0.0), "geometry_opacity": const(1.0),
    "height": const(0.0), "height_weight": const(1.0),
}
# A black surface that reflects nothing: what a light source or a hole is without its light.
VOID = {"base_color": const(0.0), "specular_weight": const(0.0)}


class Reader:
    """One material's graph. `lost` turns true when something has no equal."""

    def __init__(self):
        self.lost = False
        self.left = MOST

    def socket(self, node, key, within):
        """The field behind an input of `node`, `within` its groups, outermost first."""
        s = node.inputs[key] if isinstance(key, int) else next(i for i in node.inputs if i.identifier == key)
        links = [link for link in s.links if link.is_valid and not link.is_muted]
        if links:
            f = self.out(links[0].from_node, links[0].from_socket, within)
            # Blender reads a color as one number by how bright it is.
            return op("luminance", f) if s.type == "VALUE" and links[0].from_socket.type == "RGBA" and not grey(f) else f
        if s.type == "RGBA":
            return tint(s.default_value)
        if s.type == "VECTOR":
            return {"kind": "join", **{k: const(v) for k, v in zip("xyz", s.default_value)}}
        return const(s.default_value)

    def linked(self, node, key):
        return any(i.identifier == key and i.is_linked for i in node.inputs)

    def value(self, node, key, within, missing=0.0):
        """An input that has to be one number everywhere; `missing` where this Blender has none."""
        if all(i.identifier != key for i in node.inputs):
            return missing
        v = number(self.socket(node, key, within))
        if v is None:
            self.lost = True
            v = next(i for i in node.inputs if i.identifier == key).default_value
        return float(v)

    def vector(self, node, key, within):
        v = triple(self.socket(node, key, within))
        if v is None:
            self.lost = True
            v = list(next(i for i in node.inputs if i.identifier == key).default_value)
        return v

    def at(self, node, within):
        return self.socket(node, "Vector", within) if self.linked(node, "Vector") else coord("box")

    def out(self, node, sock, within):
        self.left -= 1
        if self.left < 0:
            self.lost = True
            return const(0.5)
        if node.mute:
            same = next((i for i in node.inputs if i.type == sock.type and i.enabled), None)
            return self.socket(node, same.identifier, within) if same else const(0.0)
        kind, name = node.type, sock.identifier
        get = getattr(self, "n_" + kind.lower(), None)
        if get is not None:
            f = get(node, name, within)
        else:
            f = self.lose(node, within)
        return one(f) if sock.type == "VALUE" else f

    def lose(self, node, within):
        """A node without an equal passes its color on, else reads as mid grey."""
        self.lost = True
        for s in node.inputs:
            if s.type == "RGBA" and s.enabled:
                return self.socket(node, s.identifier, within)
        return const(0.5)

    def n_reroute(self, n, out, within):
        return self.socket(n, 0, within)

    def n_group(self, n, out, within):
        if n.node_tree is None:
            return const(0.0)
        end = next((o for o in n.node_tree.nodes if o.type == "GROUP_OUTPUT" and o.is_active_output), None)
        return self.socket(end, out, (*within, n)) if end else const(0.0)

    def n_group_input(self, n, out, within):
        return self.socket(within[-1], out, within[:-1])

    def n_rgb(self, n, out, within):
        return tint(n.outputs[0].default_value)

    def n_value(self, n, out, within):
        return const(n.outputs[0].default_value)

    def n_tex_coord(self, n, out, within):
        if n.object is not None:
            self.lost = True
        spaces = {"Generated": "box", "Object": "object", "UV": "uv", "Normal": "normal"}
        if out not in spaces:
            self.lost = True
        return coord(spaces.get(out, "object"))

    def n_uvmap(self, n, out, within):
        return coord("uv")

    def n_new_geometry(self, n, out, within):
        self.lost = True
        if out in ("Normal", "True Normal"):
            return coord("normal")
        return coord("object") if out == "Position" else const(0.5)

    def n_tex_noise(self, n, out, within):
        if getattr(n, "noise_type", "FBM") != "FBM":
            self.lost = True
        f = self.octaves(
            n, n.noise_dimensions, within, self.value(n, "Detail", within), self.value(n, "Roughness", within),
            self.value(n, "Lacunarity", within, 2.0),
        )
        f = {**f, "distortion": self.value(n, "Distortion", within), "color": out == "Color"}
        return f if getattr(n, "normalize", True) else self.summed(f)

    def octaves(self, n, dimensions, within, detail, roughness, lacunarity):
        if dimensions in ("1D", "2D"):
            self.lost = True
        return {
            "kind": "noise", "at": self.at(n, within), "scale": self.value(n, "Scale", within), "detail": detail,
            "roughness": roughness, "lacunarity": lacunarity, "distortion": 0.0,
            "w": self.value(n, "W", within) if dimensions in ("4D", "1D") else 0.0, "color": False,
        }

    def summed(self, f):
        """The octaves of a noise added up around 0, not brought to 0-1."""
        whole, part = divmod(min(max(f["detail"], 0.0), 15.0), 1.0)
        r = f["roughness"]
        most = sum(r**i for i in range(int(whole) + 1)) + part * r ** (whole + 1.0)
        return op("multiply", op("subtract", f, const(0.5)), const(2.0 * most))

    def n_tex_musgrave(self, n, out, within):
        # Blender 4.1 made it a type of the noise texture, with these settings.
        if n.musgrave_type != "FBM":
            self.lost = True
        lacunarity = max(self.value(n, "Lacunarity", within), 1e-5)
        roughness = lacunarity ** -max(self.value(n, "Dimension", within), 0.0)
        detail = max(self.value(n, "Detail", within) - 1.0, 0.0)
        f = self.summed(self.octaves(n, n.musgrave_dimensions, within, detail, min(roughness, 1.0), lacunarity))
        # The multifractals multiply their octaves, each shifted to around 1.
        return f if n.musgrave_type in ("FBM", "HETERO_TERRAIN") else op("add", f, const(1.0))

    def n_tex_voronoi(self, n, out, within):
        if n.distance != "EUCLIDEAN" or n.voronoi_dimensions in ("1D", "2D") or out not in ("Distance", "Color", "Radius"):
            self.lost = True
        if self.value(n, "Detail", within) > 0.0 and n.feature != "N_SPHERE_RADIUS":
            self.lost = True
        f = {
            "kind": "cells", "at": self.at(n, within), "scale": self.value(n, "Scale", within),
            "feature": "color" if out == "Color" else FEATURES[n.feature],
            "randomness": self.value(n, "Randomness", within),
            "w": self.value(n, "W", within) if n.voronoi_dimensions == "4D" else 0.0,
        }
        return f

    def n_tex_wave(self, n, out, within):
        bands = n.wave_type == "BANDS"
        way = n.bands_direction if bands else n.rings_direction
        return {
            "kind": "wave", "at": self.at(n, within), "scale": self.value(n, "Scale", within),
            "shape": ("bands_" if bands else "rings_") + way.lower(), "profile": PROFILES[n.wave_profile],
            "distortion": self.value(n, "Distortion", within), "detail": self.value(n, "Detail", within),
            "detail_scale": self.value(n, "Detail Scale", within),
            "detail_roughness": self.value(n, "Detail Roughness", within),
            "phase": self.value(n, "Phase Offset", within),
        }

    def n_tex_checker(self, n, out, within):
        pair = (const(1.0), const(0.0)) if out == "Fac" else [self.socket(n, k, within) for k in ("Color1", "Color2")]
        return {"kind": "checker", "at": self.at(n, within), "scale": self.value(n, "Scale", within), "a": pair[0], "b": pair[1]}

    def n_tex_brick(self, n, out, within):
        if n.offset_frequency != 2 or n.squash != 1.0 or self.value(n, "Mortar Smooth", within) > 0.2:
            self.lost = True
        if out == "Fac":
            colors = [const(0.0), const(0.0), const(1.0)]
        else:
            colors = [self.socket(n, k, within) for k in ("Color1", "Color2", "Mortar")]
        return {
            "kind": "brick", "at": self.at(n, within), "scale": self.value(n, "Scale", within),
            "a": colors[0], "b": colors[1], "mortar": colors[2], "mortar_size": self.value(n, "Mortar Size", within),
            "width": self.value(n, "Brick Width", within), "height": self.value(n, "Row Height", within),
            "offset": n.offset,
        }

    def n_tex_gradient(self, n, out, within):
        return {"kind": "gradient", "at": self.at(n, within), "shape": GRADIENTS[n.gradient_type]}

    def n_tex_image(self, n, out, within):
        self.lost = True
        if n.image is None or not n.image.size[0] or not n.image.has_data and not n.image.packed_file and not n.image.filepath:
            return const(0.5)
        pixels = np.empty(n.image.size[0] * n.image.size[1] * n.image.channels, np.float32)
        try:
            n.image.pixels.foreach_get(pixels)
        except (RuntimeError, TypeError):
            return const(0.5)
        # `pixels` are as stored; most color images are sRGB.
        mean = pixels.reshape(-1, n.image.channels)[::97]
        rgb = mean[:, :3] if n.image.channels >= 3 else np.repeat(mean[:, :1], 3, 1)
        if n.image.colorspace_settings.name == "sRGB" and not n.image.is_float:
            rgb = np.where(rgb <= 0.04045, rgb / 12.92, ((np.maximum(rgb, 0.0) + 0.055) / 1.055) ** 2.4)
        if out == "Alpha":
            return const(mean[:, 3].mean() if n.image.channels == 4 else 1.0)
        return tint(rgb.mean(0))

    def n_valtorgb(self, n, out, within):
        ramp = n.color_ramp
        stops = sorted(ramp.elements, key=lambda e: e.position)
        color = (lambda e: [e.alpha] * 3) if out == "Alpha" else (lambda e: list(e.color)[:3])
        of = one(self.socket(n, 0, within))
        v = number(of)
        if v is not None:
            seen = ramp.evaluate(v)
            return const(seen[3]) if out == "Alpha" else tint(seen)
        return {
            "kind": "ramp", "of": of, "stops": [{"at": e.position, "color": color(e)} for e in stops],
            "ease": EASES[ramp.interpolation],
        }

    def n_curve_rgb(self, n, out, within):
        curves = n.mapping
        curves.initialize()
        x = self.socket(n, "Color", within)
        spots = [i / 8.0 for i in range(9)]

        def bent(of, c):
            # The combined curve comes first, then each color's own.
            at = [curves.evaluate(curves.curves[c], curves.evaluate(curves.curves[3], s)) for s in spots]
            return {"kind": "ramp", "of": of, "stops": [{"at": s, "color": [v] * 3} for s, v in zip(spots, at)], "ease": "linear"}

        if grey(x) and all(len(c.points) == 2 for c in curves.curves[:3]):
            y = bent(x, 0)
        else:
            y = {"kind": "join", **{k: bent({"kind": "part", "of": x, "channel": ch}, i) for i, (k, ch) in enumerate(zip("xyz", "rgb"))}}
        return blend(x, y, one(self.socket(n, "Fac", within)))

    def n_curve_float(self, n, out, within):
        curves = n.mapping
        curves.initialize()
        x = one(self.socket(n, "Value", within))
        stops = [{"at": i / 8.0, "color": [curves.evaluate(curves.curves[0], i / 8.0)] * 3} for i in range(9)]
        return blend(x, {"kind": "ramp", "of": x, "stops": stops, "ease": "linear"}, one(self.socket(n, "Factor", within)))

    def mixed(self, mode, a, b, amount, clamped):
        if mode not in BLENDS:
            self.lost = True
        f = blend(a, b, amount, BLENDS.get(mode, "mix"))
        return op("clamp", f) if clamped else f

    def n_mix(self, n, out, within):
        kind = {"FLOAT": "Float", "VECTOR": "Vector", "RGBA": "Color"}.get(n.data_type)
        if kind is None:
            return self.lose(n, within)
        uneven = n.data_type == "VECTOR" and n.factor_mode == "NON_UNIFORM"
        amount = self.socket(n, "Factor_Vector" if uneven else "Factor_Float", within)
        amount = amount if uneven else one(amount)
        if n.clamp_factor:
            v = number(amount)
            amount = const(min(max(v, 0.0), 1.0)) if v is not None else amount
        a, b = self.socket(n, "A_" + kind, within), self.socket(n, "B_" + kind, within)
        if kind == "Color":
            return self.mixed(n.blend_type, a, b, amount, n.clamp_result)
        return blend(a, b, amount)

    def n_mix_rgb(self, n, out, within):
        a, b = self.socket(n, "Color1", within), self.socket(n, "Color2", within)
        return self.mixed(n.blend_type, a, b, one(self.socket(n, "Fac", within)), n.use_clamp)

    def n_math(self, n, out, within):
        a, b, c = (one(self.socket(n, i, within)) for i in range(3))
        o = n.operation
        if o in MATH:
            f = op(MATH[o], a, b)
        elif o == "MULTIPLY_ADD":
            f = op("add", op("multiply", a, b), c)
        elif o in ("FLOOR", "TRUNC"):
            f = op("snap", a, const(1.0))
        elif o == "ROUND":
            f = op("snap", op("add", a, const(0.5)), const(1.0))
        elif o == "CEIL":
            f = op("subtract", const(0.0), op("snap", op("subtract", const(0.0), a), const(1.0)))
        elif o == "INVERSE_SQRT":
            f = op("divide", const(1.0), op("square_root", a))
        elif o == "EXPONENT":
            f = op("power", const(math.e), a)
        elif o == "COMPARE":
            f = op("less", op("absolute", op("subtract", a, b)), op("maximum", c, const(1e-5)))
        elif o in ("RADIANS", "DEGREES"):
            f = op("multiply", a, const(math.radians(1.0) if o == "RADIANS" else math.degrees(1.0)))
        else:
            self.lost = True
            f = a
        return op("clamp", f) if n.use_clamp else f

    def n_vect_math(self, n, out, within):
        a, b, c = (self.socket(n, i, within) for i in range(3))
        o = n.operation
        total = lambda v: op("add", op("add", *(({"kind": "part", "of": v, "channel": k}) for k in "rg")), {"kind": "part", "of": v, "channel": "b"})
        if o in MATH:
            return op(MATH[o], a, b)
        if o == "MULTIPLY_ADD":
            return op("add", op("multiply", a, b), c)
        if o == "SCALE":
            return op("multiply", a, one(self.socket(n, "Scale", within)))
        if o == "FLOOR":
            return op("snap", a, const(1.0))
        if o == "DISTANCE":
            return op("magnitude", op("subtract", a, b))
        if o == "DOT_PRODUCT":
            return total(op("multiply", a, b))
        self.lost = True
        return a

    def n_mapping(self, n, out, within):
        at = self.socket(n, "Vector", within)
        by, turn, size = (self.vector(n, k, within) if self.linked(n, k) or any(i.identifier == k for i in n.inputs) else None for k in ("Location", "Rotation", "Scale"))
        if n.vector_type in ("VECTOR", "NORMAL"):
            by = [0.0] * 3
        if n.vector_type == "TEXTURE":
            # The inverse: moved back, turned back, then divided. One `moved` holds it unturned.
            if any(turn):
                self.lost = True
            size = [1.0 / s if s else 0.0 for s in size]
            by = [-p * s for p, s in zip(by, size)]
        if not any(by) and not any(turn) and list(size) == [1.0] * 3:
            return at
        return {"kind": "moved", "at": at, "by": list(by), "turn": list(turn), "scale": list(size)}

    def n_map_range(self, n, out, within):
        if n.data_type != "FLOAT":
            return self.lose(n, within)
        x, lo, hi, to_lo, to_hi = (one(self.socket(n, k, within)) for k in ("Value", "From Min", "From Max", "To Min", "To Max"))
        f = op("divide", op("subtract", x, lo), op("subtract", hi, lo))
        if n.clamp or n.interpolation_type.startswith("SMOOTH"):
            f = op("clamp", f)
        if n.interpolation_type.startswith("SMOOTH"):
            ends = [{"at": 0.0, "color": [0.0] * 3}, {"at": 1.0, "color": [1.0] * 3}]
            f = {"kind": "ramp", "of": f, "stops": ends, "ease": "smooth"}
        return op("add", op("multiply", f, op("subtract", to_hi, to_lo)), to_lo)

    def n_clamp(self, n, out, within):
        x, lo, hi = (one(self.socket(n, k, within)) for k in ("Value", "Min", "Max"))
        return op("minimum", op("maximum", x, lo), hi)

    def n_hue_sat(self, n, out, within):
        color = self.socket(n, "Color", within)
        turned = {
            "kind": "hue", "of": color, "hue": self.value(n, "Hue", within),
            "saturation": self.value(n, "Saturation", within), "value": self.value(n, "Value", within),
        }
        return blend(color, turned, one(self.socket(n, "Fac", within)))

    def n_invert(self, n, out, within):
        color = self.socket(n, "Color", within)
        return blend(color, op("subtract", const(1.0), color), one(self.socket(n, "Fac", within)))

    def n_brightcontrast(self, n, out, within):
        color, bright, contrast = self.socket(n, "Color", within), self.value(n, "Bright", within), self.value(n, "Contrast", within)
        gain = 1.0 + contrast
        return op("maximum", op("add", op("multiply", color, const(gain)), const(bright - contrast * 0.5)), const(0.0))

    def n_gamma(self, n, out, within):
        return op("power", self.socket(n, "Color", within), one(self.socket(n, "Gamma", within)))

    def n_layer_weight(self, n, out, within):
        f = {"kind": "rim", "blend": min(max(self.value(n, "Blend", within), 0.0), 1.0)}
        if out == "Fresnel":
            self.lost = True
            return op("power", f, const(3.0))
        return f

    def n_fresnel(self, n, out, within):
        # Schlick's: the reflection head on, rising to 1 at the rim with the fifth power.
        ior = max(self.value(n, "IOR", within), 1.0001)
        head = ((ior - 1.0) / (ior + 1.0)) ** 2
        rise = op("power", {"kind": "rim", "blend": 0.5}, const(5.0))
        return op("add", op("multiply", rise, const(1.0 - head)), const(head))

    def part(self, n, key, i, within):
        whole = self.socket(n, key, within)
        v = triple(whole)
        return const(v[i]) if v is not None else {"kind": "part", "of": whole, "channel": "rgb"[i]}

    def n_sepxyz(self, n, out, within):
        return self.part(n, "Vector", "XYZ".index(out), within)

    def n_separate_color(self, n, out, within):
        self.lost |= n.mode != "RGB"
        return self.part(n, "Color", ("Red", "Green", "Blue").index(out), within)

    def n_combxyz(self, n, out, within):
        return {"kind": "join", **{k: one(self.socket(n, i, within)) for i, k in enumerate("xyz")}}

    def n_combine_color(self, n, out, within):
        self.lost |= n.mode != "RGB"
        return self.n_combxyz(n, out, within)

    def n_rgbtobw(self, n, out, within):
        return one(self.socket(n, 0, within))

    # Surfaces: a dict of parameters.

    def surface(self, node, key, within):
        s = next(i for i in node.inputs if i.identifier == key)
        if not s.is_linked:
            return {**PLAIN, **VOID}
        return self.shade(s.links[0].from_node, s.links[0].from_socket, within)

    def relief(self, node, key, within):
        """The height behind a `Normal` input, the bumps on the way added up, and how much shows."""
        s = next((i for i in node.inputs if i.identifier == key), None)
        if s is None or not s.is_linked:
            return FLAT
        n, out = s.links[0].from_node, s.links[0].from_socket
        while n.type == "REROUTE" and n.inputs[0].is_linked:
            n, out = n.inputs[0].links[0].from_node, n.inputs[0].links[0].from_socket
        if n.type == "GROUP" and n.node_tree is not None:
            end = next((o for o in n.node_tree.nodes if o.type == "GROUP_OUTPUT" and o.is_active_output), None)
            return self.relief(end, out.identifier, (*within, n)) if end else FLAT
        if n.type == "GROUP_INPUT":
            return self.relief(within[-1], out.identifier, within[:-1])
        if n.type != "BUMP":
            self.lost |= n.type not in ("NEW_GEOMETRY", "TEX_COORD")
            return FLAT
        shown, far = one(self.socket(n, "Strength", within)), one(self.socket(n, "Distance", within))
        height = op("multiply", one(self.socket(n, "Height", within)), op("multiply", far, const(-1.0 if n.invert else 1.0)))
        if number(shown) is None:
            height, shown = op("multiply", height, shown), const(1.0)
        return heaped((height, min(max(number(shown), 0.0), 1.0)), self.relief(n, "Normal", within))

    def shade(self, n, sock, within):
        kind = n.type
        get = lambda key: self.socket(n, key, within)
        num = lambda key: one(self.socket(n, key, within))
        if kind == "REROUTE":
            links = n.inputs[0].links
            return self.shade(links[0].from_node, links[0].from_socket, within) if links else {**PLAIN, **VOID}
        if kind == "GROUP" and n.node_tree is not None:
            end = next((o for o in n.node_tree.nodes if o.type == "GROUP_OUTPUT" and o.is_active_output), None)
            return self.surface(end, sock.identifier, (*within, n)) if end else {**PLAIN, **VOID}
        if kind == "GROUP_INPUT":
            return self.surface(within[-1], sock.identifier, within[:-1])
        if kind == "MIX_SHADER":
            a, b = self.surface(n, "Shader", within), self.surface(n, "Shader_001", within)
            return self.between(a, b, num("Fac"))
        if kind == "ADD_SHADER":
            a, b = self.surface(n, "Shader", within), self.surface(n, "Shader_001", within)
            dark = lambda s: triple(s["base_color"]) == [0.0] * 3 and number(s["specular_weight"]) == 0.0
            if not dark(a) and not dark(b):
                self.lost = True
            a, b = (b, a) if dark(a) else (a, b)
            if number(b["emission_luminance"]) != 0.0:
                a = {**a, "emission_color": b["emission_color"], "emission_luminance": b["emission_luminance"]}
            return a
        relief = self.relief(n, "Normal", within)
        plain = {**PLAIN, "height": relief[0], "height_weight": const(relief[1])}
        if kind == "BSDF_PRINCIPLED" and OLD:
            color, under, through = get("Base Color"), num("Subsurface"), num("Transmission")
            radius = triple(get("Subsurface Radius")) or [1.0, 0.2, 0.1]
            most = max(*radius, 1e-9)
            # What is under the surface has a color of its own, as far as it shows.
            base = blend(color, get("Subsurface Color"), under)
            tinted = lambda key: blend(const(1.0), color, num(key))
            return {
                **plain, "base_color": base, "base_metalness": num("Metallic"), "specular_roughness": num("Roughness"),
                # The IOR is only that of what goes through.
                "specular_ior": const(1.5) if number(through) == 0.0 else num("IOR"),
                "specular_weight": op("multiply", num("Specular"), const(2.0)), "specular_color": tinted("Specular Tint"),
                "specular_roughness_anisotropy": num("Anisotropic"), "transmission_weight": through,
                "transmission_color": color, "subsurface_weight": const(0.0) if number(under) == 0.0 else const(1.0),
                "subsurface_color": base, "subsurface_radius": op("multiply", under, const(most)),
                "subsurface_radius_scale": tint([r / most for r in radius]),
                "coat_weight": op("multiply", num("Clearcoat"), const(COAT)), "coat_roughness": num("Clearcoat Roughness"),
                "fuzz_weight": op("multiply", num("Sheen"), const(SHEEN)), "fuzz_color": tinted("Sheen Tint"),
                "emission_color": get("Emission"), "emission_luminance": num("Emission Strength"),
                "geometry_opacity": num("Alpha"),
            }
        if kind == "BSDF_PRINCIPLED":
            color = get("Base Color")
            radius = triple(get("Subsurface Radius")) or [1.0, 0.2, 0.1]
            most = max(*radius, 1e-9)
            return {
                **plain, "base_color": color, "base_metalness": num("Metallic"), "specular_roughness": num("Roughness"),
                "specular_ior": num("IOR"), "specular_weight": op("multiply", num("Specular IOR Level"), const(2.0)),
                "specular_color": get("Specular Tint"), "specular_roughness_anisotropy": num("Anisotropic"),
                "transmission_weight": num("Transmission Weight"), "transmission_color": color,
                "subsurface_weight": num("Subsurface Weight"), "subsurface_color": color,
                "subsurface_radius": op("multiply", num("Subsurface Scale"), const(most)),
                "subsurface_radius_scale": tint([r / most for r in radius]),
                "coat_weight": num("Coat Weight"), "coat_roughness": num("Coat Roughness"), "coat_ior": num("Coat IOR"),
                "coat_color": get("Coat Tint"), "fuzz_weight": num("Sheen Weight"), "fuzz_color": get("Sheen Tint"),
                "fuzz_roughness": num("Sheen Roughness"), "emission_color": get("Emission Color"),
                "emission_luminance": num("Emission Strength"), "geometry_opacity": num("Alpha"),
                "thin_film_thickness": op("multiply", num("Thin Film Thickness"), const(1e-9)),
                "thin_film_ior": num("Thin Film IOR"),
            }
        if kind == "BSDF_DIFFUSE":
            return {**plain, "base_color": get("Color"), "specular_weight": const(0.0)}
        if kind == "BSDF_GLOSSY":
            return {**plain, "base_color": get("Color"), "base_metalness": const(1.0), "specular_roughness": num("Roughness")}
        if kind in ("BSDF_GLASS", "BSDF_REFRACTION"):
            return {
                **plain, "transmission_weight": const(1.0), "transmission_color": get("Color"),
                "base_color": get("Color"), "specular_roughness": num("Roughness"), "specular_ior": num("IOR"),
            }
        if kind == "EMISSION":
            return {**plain, **VOID, "emission_color": get("Color"), "emission_luminance": num("Strength")}
        if kind == "SUBSURFACE_SCATTERING":
            return {
                **plain, "base_color": get("Color"), "subsurface_color": get("Color"), "subsurface_weight": const(1.0),
                "subsurface_radius": num("Scale"), "specular_weight": const(0.0),
            }
        if kind == "BSDF_TRANSPARENT":
            return {**plain, "geometry_opacity": const(0.0)}
        if kind == "BSDF_SHEEN":
            return {**plain, **VOID, "fuzz_weight": const(1.0), "fuzz_color": get("Color"), "fuzz_roughness": num("Roughness")}
        if kind == "HOLDOUT":
            return {**plain, **VOID}
        self.lost = True
        color = next((get(i.identifier) for i in n.inputs if i.type == "RGBA"), const(0.8))
        return {**plain, "base_color": color}

    def between(self, a, b, f):
        """`a` toward `b`, a parameter at a time. What one of them does not show is the other's."""
        out = {k: blend(a[k], b[k], f) for k in PLAIN}
        for mine, other in ((a, b), (b, a)):
            if number(mine["geometry_opacity"]) == 0.0:
                out = {**other, "geometry_opacity": out["geometry_opacity"]}
            if number(mine["emission_luminance"]) == 0.0:
                out["emission_color"] = other["emission_color"]
            if number(mine["transmission_weight"]) == 0.0:
                out["transmission_color"] = other["transmission_color"]
            if number(mine["height"]) is not None:
                out["height_weight"] = other["height_weight"]
            # A surface with neither a color nor a reflection has no roughness to blend in.
            if number(mine["specular_weight"]) == 0.0:
                out["specular_roughness"] = other["specular_roughness"]
        return out


# No height at all, and how much of it shows.
FLAT = (const(0.0), 1.0)


def heaped(a, b):
    """One height on another, each with how much of its tilt shows: exact where both are gentle."""
    if number(a[0]) is not None or number(b[0]) is not None:
        return b if number(a[0]) is not None else a
    most = max(a[1], b[1], 1e-9)
    return op("add", *(op("multiply", h, const(w / most)) for h, w in (a, b))), most


def read(material):
    """The material's parameters as fields, and whether something was lost."""
    if not material.use_nodes:
        color = tint(material.diffuse_color)
        plain = {"base_color": color, "base_metalness": const(material.metallic), "specular_roughness": const(material.roughness)}
        return {**PLAIN, **plain}, False
    end = material.node_tree.get_output_node("CYCLES") or material.node_tree.get_output_node("ALL")
    if end is None:
        return {**PLAIN, **VOID}, False
    r = Reader()
    out = dict(r.surface(end, "Surface", ()))
    moved = end.inputs["Displacement"]
    if moved.is_linked and moved.links[0].from_node.type == "DISPLACEMENT":
        n = moved.links[0].from_node
        up = op("subtract", one(r.socket(n, "Height", ())), one(r.socket(n, "Midlevel", ())))
        up = op("multiply", up, one(r.socket(n, "Scale", ())))
        height, shown = heaped((up, 1.0), (out["height"], number(out["height_weight"]) or 1.0))
        out["height"], out["height_weight"] = height, const(shown)
    elif moved.is_linked:
        r.lost = True
    return out, r.lost or r.left < 0


# The Principled BSDF as it was before Blender 4.0, which made a clearcoat a quarter and a sheen a
# fifth of what they were when it took such materials over.
OLD = bpy.app.version < (4, 0, 0)
COAT, SHEEN = 0.25, 0.2

# Which socket of a Principled BSDF a parameter is.
SOCKETS = {
    "base_color": "Base Color", "base_metalness": "Metallic", "specular_roughness": "Roughness", "specular_ior": "IOR",
    "specular_roughness_anisotropy": "Anisotropic", "geometry_opacity": "Alpha", "transmission_weight": "Transmission",
    "coat_roughness": "Clearcoat Roughness", "emission_color": "Emission", "emission_luminance": "Emission Strength",
} if OLD else {
    "base_color": "Base Color", "base_metalness": "Metallic", "specular_roughness": "Roughness", "specular_ior": "IOR",
    "specular_color": "Specular Tint", "specular_roughness_anisotropy": "Anisotropic", "geometry_opacity": "Alpha",
    "transmission_weight": "Transmission Weight", "subsurface_weight": "Subsurface Weight",
    "subsurface_radius": "Subsurface Scale", "subsurface_radius_scale": "Subsurface Radius", "coat_weight": "Coat Weight",
    "coat_roughness": "Coat Roughness", "coat_ior": "Coat IOR", "coat_color": "Coat Tint", "fuzz_weight": "Sheen Weight",
    "fuzz_color": "Sheen Tint", "fuzz_roughness": "Sheen Roughness", "emission_color": "Emission Color",
    "emission_luminance": "Emission Strength", "thin_film_ior": "Thin Film IOR",
}


class Writer:
    """Nodes for fields, in `tree`. `size` is the object's scale: its frame there is not in meters."""

    def __init__(self, tree, size):
        self.tree, self.size, self.made = tree, size, {}

    def node(self, kind, **props):
        n = self.tree.nodes.new("ShaderNode" + kind)
        for k, v in props.items():
            setattr(n, k, v)
        return n

    def feed(self, node, key, f):
        """Gives an input `f`: its value, or a link to the nodes that make it."""
        s = node.inputs[key] if isinstance(key, int) else next(i for i in node.inputs if i.identifier == key)
        for link in list(s.links):
            self.tree.links.remove(link)
        v = triple(f)
        if v is None:
            self.tree.links.new(self.scalar(f) if s.type == "VALUE" else self.field(f), s)
        elif s.type == "VALUE":
            s.default_value = sum(v) / 3.0
        else:
            s.default_value = (*v, 1.0) if s.type == "RGBA" else v
        return node

    def scalar(self, f):
        """The mean of the three numbers; Blender's own conversion weighs colors by brightness."""
        if grey(f):
            return self.field(f)
        n = self.node("VectorMath", operation="DOT_PRODUCT")
        self.feed(n, 0, f)
        n.inputs[1].default_value = (1 / 3, 1 / 3, 1 / 3)
        return n.outputs["Value"]

    def field(self, f):
        """The output that carries `f`."""
        key = json.dumps(f, sort_keys=True)
        if key not in self.made:
            self.made[key] = getattr(self, "w_" + f["kind"])(f)
        return self.made[key]

    def pattern(self, n, f, **inputs):
        for i in n.inputs:
            # Blender 3.6 has no lacunarity on a noise: it is 2.
            i.default_value = inputs.get(i.identifier.replace(" ", "_"), i.default_value)
        return self.feed(n, "Vector", f.get("at") or coord("object"))

    def w_constant(self, f):
        n = self.node("Value")
        n.outputs[0].default_value = f["value"]
        return n.outputs[0]

    def w_tint(self, f):
        n = self.node("RGB")
        n.outputs[0].default_value = (*f["color"], 1.0)
        return n.outputs[0]

    def w_coord(self, f):
        """Blender's coordinates turned into the node's frame: meters, Y up, UVs from the top."""
        n, back = self.node("Mapping"), (-math.pi / 2, 0.0, 0.0)
        out, place, turn, size = {
            "object": ("Object", (0, 0, 0), back, self.size),
            "box": ("Generated", (0, 0, 1), back, (1, 1, 1)),
            "uv": ("UV", (0, 1, 0), (0, 0, 0), (1, -1, 1)),
            "normal": ("Normal", (0, 0, 0), back, (1, 1, 1)),
        }[f["space"]]
        for key, v in (("Location", place), ("Rotation", turn), ("Scale", size)):
            n.inputs[key].default_value = v
        self.tree.links.new(self.node("TexCoord").outputs[out], n.inputs["Vector"])
        return n.outputs[0]

    def w_noise(self, f):
        n = self.node("TexNoise", noise_dimensions="4D" if f["w"] else "3D")
        self.pattern(n, f, Scale=f["scale"], Detail=f["detail"], Roughness=f["roughness"], Lacunarity=f["lacunarity"], Distortion=f["distortion"], W=f["w"])
        return n.outputs["Color" if f["color"] else "Fac"]

    def w_cells(self, f):
        kinds = {"f1": "F1", "f2": "F2", "edge": "DISTANCE_TO_EDGE", "color": "F1"}
        n = self.node("TexVoronoi", voronoi_dimensions="4D" if f["w"] else "3D", feature=kinds[f["feature"]])
        self.pattern(n, f, Scale=f["scale"], Randomness=f["randomness"], W=f["w"])
        return n.outputs["Color" if f["feature"] == "color" else "Distance"]

    def w_wave(self, f):
        kind, way = f["shape"].upper().split("_")
        n = self.node("TexWave", wave_type=kind, wave_profile={v: k for k, v in PROFILES.items()}[f["profile"]])
        setattr(n, "bands_direction" if kind == "BANDS" else "rings_direction", way)
        self.pattern(n, f, Scale=f["scale"], Distortion=f["distortion"], Detail=f["detail"], Detail_Scale=f["detail_scale"], Detail_Roughness=f["detail_roughness"], Phase_Offset=f["phase"])
        return n.outputs["Fac"]

    def w_checker(self, f):
        n = self.pattern(self.node("TexChecker"), f, Scale=f["scale"])
        self.feed(n, "Color1", f["a"])
        self.feed(n, "Color2", f["b"])
        return n.outputs["Color"]

    def w_brick(self, f):
        n = self.node("TexBrick", offset=f["offset"], offset_frequency=2, squash=1.0)
        self.pattern(n, f, Scale=f["scale"], Mortar_Size=f["mortar_size"], Mortar_Smooth=0.0, Bias=0.0, Brick_Width=f["width"], Row_Height=f["height"])
        for key, of in (("Color1", "a"), ("Color2", "b"), ("Mortar", "mortar")):
            self.feed(n, key, f[of])
        return n.outputs["Color"]

    def w_gradient(self, f):
        n = self.node("TexGradient", gradient_type=f["shape"].upper())
        return self.pattern(n, f).outputs["Fac"]

    def w_ramp(self, f):
        n = self.node("ValToRGB")
        ramp = n.color_ramp
        ramp.interpolation = {"linear": "LINEAR", "smooth": "EASE", "step": "CONSTANT"}[f["ease"]]
        # A ramp has two elements to begin with and holds 32.
        stops = sorted(f["stops"], key=lambda s: s["at"])[:32]
        stops = stops if len(stops) > 1 else [stops[0], {**stops[0], "at": 1.0}]
        while len(ramp.elements) < len(stops):
            ramp.elements.new(1.0)
        for e, s in zip(ramp.elements, stops):
            e.position = s["at"]
        for e, s in zip(ramp.elements, stops):
            e.color = (*s["color"], 1.0)
        self.feed(n, 0, f["of"])
        return n.outputs["Color"]

    def w_blend(self, f):
        n = self.node("Mix", data_type="RGBA", blend_type=f["mode"].upper(), clamp_factor=False)
        self.feed(n, "Factor_Float", f["amount"])
        self.feed(n, "A_Color", f["a"])
        self.feed(n, "B_Color", f["b"])
        return next(o for o in n.outputs if o.identifier == "Result_Color")

    def w_math(self, f):
        whole = {
            "add": "ADD", "subtract": "SUBTRACT", "multiply": "MULTIPLY", "divide": "DIVIDE", "minimum": "MINIMUM",
            "maximum": "MAXIMUM", "modulo": "MODULO", "snap": "SNAP", "sine": "SINE", "cosine": "COSINE",
            "absolute": "ABSOLUTE", "fraction": "FRACTION", "magnitude": "LENGTH", "normalize": "NORMALIZE",
        }
        if f["op"] == "luminance":
            return self.feed(self.node("RGBToBW"), "Color", f["a"]).outputs[0]
        if f["op"] in whole:
            n = self.node("VectorMath", operation=whole[f["op"]])
            self.feed(n, 0, f["a"])
            if n.inputs[1].enabled:
                self.feed(n, 1, f["b"])
            return n.outputs["Value" if f["op"] == "magnitude" else "Vector"]
        name = {"power": "POWER", "greater": "GREATER_THAN", "less": "LESS_THAN", "square_root": "SQRT", "clamp": "ADD"}[f["op"]]
        alone = grey(f)
        outs = []
        for c in "r" if alone else "rgb":
            n = self.node("Math", operation=name, use_clamp=f["op"] == "clamp")
            pick = (lambda x: x) if alone else (lambda x, c=c: {"kind": "part", "of": x, "channel": c})
            self.feed(n, 0, pick(f["a"]))
            if f["op"] == "clamp":
                n.inputs[1].default_value = 0.0
            else:
                self.feed(n, 1, pick(f["b"]))
            outs.append(n.outputs[0])
        return outs[0] if alone else self.joined(outs)

    def joined(self, outs):
        n = self.node("CombineXYZ")
        for i, o in enumerate(outs):
            self.tree.links.new(o, n.inputs[i])
        return n.outputs[0]

    def w_moved(self, f):
        n = self.feed(self.node("Mapping"), "Vector", f.get("at") or coord("object"))
        for key, of in (("Location", "by"), ("Rotation", "turn"), ("Scale", "scale")):
            n.inputs[key].default_value = f[of]
        return n.outputs[0]

    def w_rim(self, f):
        n = self.node("LayerWeight")
        n.inputs["Blend"].default_value = f["blend"]
        return n.outputs["Facing"]

    def w_part(self, f):
        v = triple(f["of"])
        if v is not None:
            return self.w_constant({"value": v["rgb".index(f["channel"])]})
        n = self.feed(self.node("SeparateXYZ"), 0, f["of"])
        return n.outputs["rgb".index(f["channel"])]

    def w_join(self, f):
        n = self.node("CombineXYZ")
        for i, k in enumerate("xyz"):
            self.feed(n, i, f[k])
        return n.outputs[0]

    def w_hue(self, f):
        n = self.feed(self.node("HueSaturation"), "Color", f["of"])
        for key, of in (("Hue", "hue"), ("Saturation", "saturation"), ("Value", "value")):
            n.inputs[key].default_value = f[of]
        return n.outputs[0]

    def surface(self, bsdf, params, keys):
        """Gives a Principled BSDF the parameters of `params` that `keys` names."""
        for key in keys:
            if key in SOCKETS:
                self.feed(bsdf, SOCKETS[key], params[key])
        if "specular_weight" in keys:
            half = op("multiply", params["specular_weight"], const(0.5))
            self.feed(bsdf, "Specular" if OLD else "Specular IOR Level", half)
        if OLD:
            if "base_color" in keys:
                self.feed(bsdf, "Subsurface Color", params["base_color"])
            for key, name, whole in (("coat_weight", "Clearcoat", COAT), ("fuzz_weight", "Sheen", SHEEN)):
                if key in keys:
                    self.feed(bsdf, name, op("clamp", op("divide", params[key], const(whole))))
            if any(k.startswith("subsurface_") for k in keys):
                # Its weight there is also how far the light gets.
                weight, reach = params["subsurface_weight"], number(params["subsurface_radius"]) or 0.0
                self.feed(bsdf, "Subsurface", weight)
                scale = triple(params["subsurface_radius_scale"]) or [1.0] * 3
                bsdf.inputs["Subsurface Radius"].default_value = [s * reach / (number(weight) or 1.0) for s in scale]
        elif "thin_film_thickness" in keys:
            self.feed(bsdf, "Thin Film Thickness", op("multiply", params["thin_film_thickness"], const(1e9)))
        # Principled tints what it lets through by its base color.
        if "transmission_color" in keys and number(params["transmission_weight"]) != 0.0 and "base_color" not in keys:
            self.feed(bsdf, "Base Color", params["transmission_color"])
        if "height" in keys or "height_weight" in keys:
            normal = bsdf.inputs["Normal"]
            under = normal.links[0].from_socket if normal.is_linked and normal.links[0].from_node.type != "BUMP" else None
            for link in list(normal.links):
                self.tree.links.remove(link)
            if number(params["height"]) is None:
                n = self.node("Bump")
                n.inputs["Strength"].default_value, n.inputs["Distance"].default_value = number(params["height_weight"]), 1.0
                self.feed(n, "Height", params["height"])
                if under is not None:
                    self.tree.links.new(under, n.inputs["Normal"])
                self.tree.links.new(n.outputs[0], normal)
            elif under is not None:
                self.tree.links.new(under, normal)


def write(material, params, changed, size):
    """Makes `material` show `params`. Where one Principled BSDF is its whole surface, only the
    sockets of what `changed` are touched; otherwise its nodes are made anew."""
    material.use_nodes = True
    tree = material.node_tree
    end = tree.get_output_node("CYCLES") or tree.get_output_node("ALL")
    top = end.inputs["Surface"].links[0].from_node if end is not None and end.inputs["Surface"].is_linked else None
    relief = "height" in changed and end is not None and end.inputs["Displacement"].is_linked
    if top is not None and top.type == "BSDF_PRINCIPLED" and not relief:
        return Writer(tree, size).surface(top, params, changed)
    tree.nodes.clear()
    w = Writer(tree, size)
    end, bsdf = w.node("OutputMaterial"), w.node("BsdfPrincipled")
    tree.links.new(bsdf.outputs[0], end.inputs["Surface"])
    w.surface(bsdf, params, params.keys())

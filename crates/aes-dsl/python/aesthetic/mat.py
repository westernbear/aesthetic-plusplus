from aesthetic.color import linear
from aesthetic._ir import DEFAULT_MATERIAL, Channel, Field, Length, Material, Projected, Rgb, TexParam, Texture, Uv, Varying, VaryParam
from aesthetic.units import mm

DEFAULT = DEFAULT_MATERIAL


def plastic(color: str, roughness: float = 0.35) -> Material:
    return DEFAULT.replace(base_color=linear(color), specular_roughness=roughness)


def metal(color: str, roughness: float = 0.25, anisotropy: float = 0.0) -> Material:
    return DEFAULT.replace(
        base_color=linear(color), base_metalness=1.0,
        specular_roughness=roughness, specular_roughness_anisotropy=anisotropy,
    )


def glass(color: str = "#ffffff", roughness: float = 0.0, ior: float = 1.5, thin: bool = False) -> Material:
    """Clear or tinted glass. `thin` for single-sheet surfaces (no refraction through volume)."""
    return DEFAULT.replace(
        transmission_weight=1.0, transmission_color=linear(color),
        specular_roughness=roughness, specular_ior=ior, geometry_thin_walled=thin,
    )


def ceramic(color: str, glaze: float = 0.9) -> Material:
    return DEFAULT.replace(base_color=linear(color), specular_roughness=0.5, coat_weight=glaze, coat_roughness=0.05)


def rubber(color: str) -> Material:
    return DEFAULT.replace(base_color=linear(color), specular_roughness=0.75)


def emissive(color: str, nits: float = 100.0) -> Material:
    return DEFAULT.replace(emission_color=linear(color), emission_luminance=nits)


def textured(
    material: Material, param: TexParam, image: str, scale: float = 1.0, uv: bool = False, channel: Channel = "r",
) -> Material:
    """`image` in place of a parameter's constant, projected at `scale` repeats a meter, or laid
    on an imported mesh's own `uv`. A one-number parameter reads `channel`."""
    white = Rgb((1.0, 1.0, 1.0))
    if param == "base_color":
        material = material.replace(base_color=white)
    elif param == "emission":
        material = material.replace(emission_color=white)
    elif param == "base_metalness":
        material = material.replace(base_metalness=1.0)
    elif param == "specular_roughness":
        material = material.replace(specular_roughness=1.0)
    elif param == "coat_roughness":
        material = material.replace(coat_roughness=1.0)
    elif param == "geometry_opacity":
        material = material.replace(geometry_opacity=1.0)
    mapping = Uv() if uv else Projected(scale=scale)
    return material.replace(textures=(*material.textures, Texture(param=param, image=image, mapping=mapping, channel=channel)))


def vary(material: Material, param: VaryParam, field: Field) -> Material:
    """`field` (`ae.tex`) in place of a parameter's constant; "height" is relief in meters."""
    rest = tuple(v for v in material.varying if v.param != param)
    return material.replace(varying=(*rest, Varying(param=param, field=field)))


def skin(color: str, roughness: float = 0.5, depth: Length = mm(4)) -> Material:
    """Light passes under the surface: skin, wax, marble, milk."""
    return DEFAULT.replace(
        base_color=linear(color), subsurface_weight=1.0, subsurface_color=linear(color), subsurface_radius=depth,
        specular_roughness=roughness,
    )

from aesthetic.color import linear
from aesthetic._ir import DEFAULT_MATERIAL, Material, TexParam, Texture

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


def textured(material: Material, param: TexParam, image: str, scale: float = 1.0) -> Material:
    return material.replace(textures=(*material.textures, Texture(param=param, image=image, scale=scale)))

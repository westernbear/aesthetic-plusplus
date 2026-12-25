//! OpenPBR Surface, every parameter. Field names match the spec so export to
//! MaterialX is a rename-free copy.

use crate::{ImageKey, Length, Rgb, Varying, dsl};

/// OpenPBR Surface. Colors are linear ACEScg. Start from an `ae.mat` builder, which fills the
/// spec defaults, and override what you need.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Material {
    pub base_weight: f64,
    pub base_color: Rgb,
    pub base_metalness: f64,
    pub base_diffuse_roughness: f64,

    pub specular_weight: f64,
    pub specular_color: Rgb,
    pub specular_roughness: f64,
    pub specular_roughness_anisotropy: f64,
    pub specular_ior: f64,

    pub transmission_weight: f64,
    pub transmission_color: Rgb,
    pub transmission_depth: Length,
    pub transmission_scatter: Rgb,
    pub transmission_scatter_anisotropy: f64,
    pub transmission_dispersion_scale: f64,
    pub transmission_dispersion_abbe_number: f64,

    pub subsurface_weight: f64,
    pub subsurface_color: Rgb,
    pub subsurface_radius: Length,
    pub subsurface_radius_scale: Rgb,
    pub subsurface_scatter_anisotropy: f64,

    pub fuzz_weight: f64,
    pub fuzz_color: Rgb,
    pub fuzz_roughness: f64,

    pub coat_weight: f64,
    pub coat_color: Rgb,
    pub coat_roughness: f64,
    pub coat_roughness_anisotropy: f64,
    pub coat_ior: f64,
    pub coat_darkening: f64,

    pub thin_film_weight: f64,
    pub thin_film_thickness: Length,
    pub thin_film_ior: f64,

    /// Nits.
    pub emission_luminance: f64,
    pub emission_color: Rgb,

    pub geometry_opacity: f64,
    pub geometry_thin_walled: bool,
    /// How much of the tilt a varying `height` gives shows, 0 to 1; None is all of it. Less than
    /// all also keeps the steepest relief from turning dark.
    pub height_weight: Option<f64>,

    pub textures: Vec<Texture>,
    /// Procedural textures, at most one a parameter.
    pub varying: Vec<Varying>,
}

impl Material {
    /// OpenPBR Surface 1.1 spec defaults: what a node renders with when neither it nor a
    /// container has a material. Re-check them when the pinned spec version changes. The
    /// prelude's `ae.mat.DEFAULT` is this.
    pub const DEFAULT: Material = {
        let (white, grey) = (Rgb([1.0, 1.0, 1.0]), Rgb([0.8, 0.8, 0.8]));
        Material {
            base_weight: 1.0,
            base_color: grey,
            base_metalness: 0.0,
            base_diffuse_roughness: 0.0,
            specular_weight: 1.0,
            specular_color: white,
            specular_roughness: 0.3,
            specular_roughness_anisotropy: 0.0,
            specular_ior: 1.5,
            transmission_weight: 0.0,
            transmission_color: white,
            transmission_depth: Length(0.0),
            transmission_scatter: Rgb([0.0, 0.0, 0.0]),
            transmission_scatter_anisotropy: 0.0,
            transmission_dispersion_scale: 0.0,
            transmission_dispersion_abbe_number: 20.0,
            subsurface_weight: 0.0,
            subsurface_color: grey,
            subsurface_radius: Length(1.0),
            subsurface_radius_scale: Rgb([1.0, 0.5, 0.25]),
            subsurface_scatter_anisotropy: 0.0,
            fuzz_weight: 0.0,
            fuzz_color: white,
            fuzz_roughness: 0.5,
            coat_weight: 0.0,
            coat_color: white,
            coat_roughness: 0.0,
            coat_roughness_anisotropy: 0.0,
            coat_ior: 1.6,
            coat_darkening: 1.0,
            thin_film_weight: 0.0,
            thin_film_thickness: Length(0.5e-6),
            thin_film_ior: 1.4,
            emission_luminance: 0.0,
            emission_color: white,
            geometry_opacity: 1.0,
            geometry_thin_walled: false,
            height_weight: None,
            textures: Vec::new(),
            varying: Vec::new(),
        }
    };
}

/// Image bound to one parameter, multiplying its constant value; a normal map has none.
#[dsl]
#[derive(Debug, Clone, PartialEq)]
pub struct Texture {
    pub param: TexParam,
    pub image: ImageKey,
    pub mapping: Mapping,
    /// What a one-number parameter reads; a color or a normal map takes R, G and B.
    pub channel: Channel,
}

/// How an image lies on a surface. It repeats past its edges.
#[dsl]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mapping {
    /// On the imported mesh's own UVs; other shapes have none and read one corner.
    Uv,
    /// Projected along the node's three axes, `scale` repeats a meter.
    Projected { scale: f64 },
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    R,
    G,
    B,
    A,
}

#[dsl]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TexParam {
    BaseColor,
    BaseMetalness,
    SpecularRoughness,
    CoatRoughness,
    GeometryOpacity,
    Normal,
    Emission,
}

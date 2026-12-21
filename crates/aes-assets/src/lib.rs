//! The asset registry: every mesh, HDRI, font and texture image a scene can name. Each one is pinned to a
//! content hash and recorded with its license and source. Image-to-3D results are
//! ingested like any other file, so a scene never depends on a remote service after ingest.

use aes_ir::{Diagnostic, Scene};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

aes_ir::codes! {
    UNKNOWN_ASSET = "AST001" Error "No asset, HDRI, font or image of this kind has this key"
        "Use a key from the asset list.";
    UNKNOWN_PART = "AST002" Error "The asset has no part with this name"
        "Use one of the part names the asset list gives for it.";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Mesh,
    Hdri,
    Font,
    Image,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum License {
    Cc0,
    CcBy {
        credit: String,
    },
    /// Made by a generator, on its terms: an image-to-3D service, or Blender for the bpy
    /// baseline.
    Generated {
        provider: String,
        model: String,
        seed: u64,
    },
}

/// A registry entry: an asset and the hash its file is stored under, `root/<hash>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// blake3 of the file, hex.
    pub hash: String,
    #[serde(flatten)]
    pub asset: Asset,
}

/// What a person records about an asset at ingest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub kind: Kind,
    pub license: License,
    /// Where it came from: a URL, or provider + job id.
    pub source: String,
    /// Mesh only: a name per connected component, in the order `mesh` numbers them.
    /// Confirmed by a person on a turntable render at ingest.
    pub parts: Vec<String>,
}

/// Triangles in the node's local frame (meters, +Y up).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TriMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// Per triangle: index into the asset's part names, or into `Shape.materials` once built.
    pub parts: Vec<u32>,
}

/// A registry mesh with its part names, in the order `mesh.parts` numbers them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Imported {
    pub mesh: TriMesh,
    pub parts: Vec<String>,
}

/// `registry.json` plus the files it names.
pub struct Registry {
    pub root: PathBuf,
    pub entries: BTreeMap<String, Entry>,
}

impl Registry {
    pub fn open(root: &Path) -> io::Result<Self> {
        let _ = root;
        todo!("read root/registry.json")
    }

    /// Loads a mesh after checking its hash. A mismatch is an I/O error: pinned files are never edited.
    /// Components are connected through shared vertex positions and numbered by their lowest
    /// vertex index, so part numbers are stable.
    pub fn mesh(&self, key: &str) -> io::Result<Imported> {
        let _ = key;
        todo!("glTF import, base color not loaded; split into connected components")
    }

    /// Every registry key `scene` names exists as the right kind (`AST001`), and every part
    /// an asset's `parts` names exists (`AST002`).
    pub fn check(&self, scene: &Scene) -> Vec<Diagnostic> {
        let _ = scene;
        todo!("each MeshKey, HdriKey, FontKey and ImageKey in the scene's JSON, found through its schema")
    }

    /// Stores `bytes` under their hash and records the entry. Library files must be CC0 or CC-BY.
    pub fn ingest(&mut self, key: &str, bytes: &[u8], asset: Asset) -> io::Result<()> {
        let _ = (key, bytes, asset);
        todo!("blake3 the bytes, write root/<hash>, rewrite registry.json")
    }
}

/// An image-to-3D service. Returns GLB with shape and base color, no PBR maps. The base
/// color only helps a person name the parts at ingest; scenes never show it.
pub trait ImageTo3d {
    fn generate(&self, image_png: &[u8], seed: u64) -> io::Result<Vec<u8>>;
}

/// Primary. Model version pinned to H3.1, seed passed through.
pub struct Tripo {
    pub api_key: String,
}

/// Backup. Meshy 7.5; the account must have training on user data turned off.
pub struct Meshy {
    pub api_key: String,
}

impl ImageTo3d for Tripo {
    fn generate(&self, image_png: &[u8], seed: u64) -> io::Result<Vec<u8>> {
        let _ = (image_png, seed);
        todo!()
    }
}

impl ImageTo3d for Meshy {
    fn generate(&self, image_png: &[u8], seed: u64) -> io::Result<Vec<u8>> {
        let _ = (image_png, seed);
        todo!()
    }
}

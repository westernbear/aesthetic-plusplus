//! The asset registry: every mesh, HDRI, font and texture image a scene can name. Each one is pinned to a
//! content hash and recorded with its license and source. Image-to-3D results are
//! ingested like any other file, so a scene never depends on a remote service after ingest.

use aes_ir::schema::{Dsl, Shape, Ty, TypeDef};
use aes_ir::{
    Channel, Diagnostic, FontKey, HdriKey, ImageKey, Mapping, Material, MeshKey, NodeKind, Rgb, Scene, TexParam,
    Texture,
};
use base64::Engine as _;
use gltf::Semantic;
use gltf::accessor::{DataType, Dimensions};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

mod hdr;

pub use hdr::Hdr;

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
    /// A file its owner brought, for their own scenes.
    Owned,
    Cc0,
    CcBy {
        credit: String,
    },
    /// SIL Open Font License: fonts only. `credit` is the copyright notice the license
    /// requires to travel with the font.
    Ofl {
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
    /// One a position, v running down the image as in glTF; empty when the mesh has none.
    pub uvs: Vec<[f32; 2]>,
    pub triangles: Vec<[u32; 3]>,
    /// Per triangle: index into the asset's part names, or into `Shape.materials` once built.
    pub parts: Vec<u32>,
}

/// Most pixels a side of an image, 1 GiB once decoded.
const IMAGE_SIDE: u32 = 8192;

/// A registry mesh with its part names, in the order `mesh.parts` numbers them, and the
/// materials its file gives it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Imported {
    pub mesh: TriMesh,
    pub parts: Vec<String>,
    /// Their images are `<mesh key>#<number in the file>`.
    pub materials: Vec<Material>,
    /// Per triangle: index into `materials`.
    pub faces: Vec<u32>,
    /// Whether the file shows the back of any of them. Those of the others are to be hidden.
    pub double_sided: bool,
    /// The file's blend shapes (morph targets).
    pub morphs: Vec<BlendShape>,
}

/// One way a mesh can deform.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlendShape {
    pub name: String,
    /// How far the file itself applies it.
    pub weight: f32,
    /// How far it moves each vertex at weight 1. Vertices past the end stay.
    pub by: Vec<[f32; 3]>,
}

/// `registry.json` plus the files it names, or several of them as one.
pub struct Registry {
    /// Assets are ingested into the first.
    roots: Vec<PathBuf>,
    pub entries: BTreeMap<String, Entry>,
    /// By hash, the files of a registry that is nowhere on disk.
    held: BTreeMap<String, Vec<u8>>,
}

/// A root without `registry.json` is an empty registry.
fn listed(root: &Path) -> io::Result<BTreeMap<String, Entry>> {
    match fs::read(root.join(REGISTRY)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(invalid),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(e),
    }
}

impl Registry {
    pub fn open(root: &Path) -> io::Result<Self> {
        Self::layered(&[root.to_owned()])
    }

    /// Several registries read as one; the first that has a key wins.
    pub fn layered(roots: &[PathBuf]) -> io::Result<Self> {
        let mut entries = BTreeMap::new();
        for root in roots.iter().rev() {
            entries.extend(listed(root)?);
        }
        Ok(Self { roots: roots.to_vec(), entries, held: BTreeMap::new() })
    }

    /// A registry in memory, of files the user of a scene brought along.
    pub fn held<const N: usize>(files: [(&str, Kind, Vec<u8>); N]) -> Self {
        Self::held_iter(files)
    }

    /// A registry in memory from an iterator of `(key, kind, bytes)` entries.
    pub fn held_iter<'a>(files: impl IntoIterator<Item = (&'a str, Kind, Vec<u8>)>) -> Self {
        let (mut entries, mut held) = (BTreeMap::new(), BTreeMap::new());
        for (key, kind, bytes) in files {
            let hash = blake3::hash(&bytes).to_hex().to_string();
            let asset = Asset { kind, license: License::Owned, source: String::new(), parts: vec![] };
            entries.insert(key.to_owned(), Entry { hash: hash.clone(), asset });
            held.insert(hash, bytes);
        }
        Self { roots: vec![], entries, held }
    }

    /// Returns a clone of this registry with additional or overridden in-memory files.
    pub fn with_held<'a>(&self, files: impl IntoIterator<Item = (&'a str, Kind, Vec<u8>)>) -> Self {
        let mut entries = self.entries.clone();
        let mut held = self.held.clone();
        for (key, kind, bytes) in files {
            let hash = blake3::hash(&bytes).to_hex().to_string();
            let asset = Asset { kind, license: License::Owned, source: String::new(), parts: vec![] };
            entries.insert(key.to_owned(), Entry { hash: hash.clone(), asset });
            held.insert(hash, bytes);
        }
        Self { roots: self.roots.clone(), entries, held }
    }

    /// The image `key`, or image `n` inside the mesh `m` for `m#n`; RGBA from 0 to 1 as stored.
    /// A side is at most `IMAGE_SIDE`: a small file may claim any size.
    pub fn image(&self, key: &str) -> io::Result<image::Rgba32FImage> {
        let bytes = match key.rsplit_once('#') {
            Some((mesh, n)) if !self.entries.contains_key(key) => {
                embedded(&self.file(mesh, Kind::Mesh)?, n.parse().map_err(invalid)?)?
            }
            _ => self.file(key, Kind::Image)?,
        };
        Ok(decode(&bytes)?.into_rgba32f())
    }

    pub fn hdri(&self, key: &str) -> io::Result<Hdr> {
        hdr::decode(&self.file(key, Kind::Hdri)?)
    }

    /// The pinned bytes of `key`, which must be an asset of `kind`. A hash mismatch is an
    /// I/O error: pinned files are never edited.
    pub fn file(&self, key: &str, kind: Kind) -> io::Result<Vec<u8>> {
        let entry =
            self.entries.get(key).filter(|e| e.asset.kind == kind).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("the registry has no {kind:?} `{key}`"))
            })?;
        if let Some(bytes) = self.held.get(&entry.hash) {
            return Ok(bytes.clone());
        }
        let paths: Vec<PathBuf> = self.roots.iter().map(|r| r.join(&entry.hash)).collect();
        let bytes = fs::read(paths.iter().find(|p| p.exists()).unwrap_or(&paths[0]))?;
        let actual = blake3::hash(&bytes).to_hex();
        if actual.as_str() != entry.hash {
            return Err(invalid(format!("`{key}` is pinned to {} but its file hashes to {actual}", entry.hash)));
        }
        Ok(bytes)
    }

    /// Loads a mesh after checking its hash.
    /// Components are connected through shared vertex positions and numbered by their lowest
    /// vertex index, so part numbers are stable.
    pub fn mesh(&self, key: &str) -> io::Result<Imported> {
        named(&self.file(key, Kind::Mesh)?, key, &self.entries[key].asset.parts)
    }

    /// Every registry key `scene` names exists as the right kind (`AST001`), and every part
    /// an asset's `parts` names exists (`AST002`).
    pub fn check(&self, scene: &Scene) -> Vec<Diagnostic> {
        let mut out = vec![];
        let value = serde_json::to_value(scene).expect("IR types serialize to JSON");
        let Shape::Record(fields) = &Scene::def().shape else { unreachable!("Scene is a record") };
        for f in fields.iter() {
            self.keys_in(&value[f.name], &f.ty, &format!("#{}", f.name), &mut out);
        }
        for (n, _) in scene.walk() {
            let NodeKind::Asset { key, parts, .. } = &n.kind else { continue };
            let Some(entry) = self.entries.get(&key.0).filter(|e| e.asset.kind == Kind::Mesh) else { continue };
            for p in parts.iter().filter(|p| !entry.asset.parts.contains(&p.part)) {
                let msg = format!("`{}` has no part `{}`", key.0, p.part);
                out.push(Diagnostic {
                    expected: Some(entry.asset.parts.join(", ")),
                    actual: Some(p.part.clone()),
                    ..Diagnostic::new(&UNKNOWN_PART, Some(n.id.0.clone()), msg)
                });
            }
        }
        out
    }

    /// `AST001` for each registry key in `v`, a value of type `ty`, found under `at`: the
    /// nearest enclosing id, else the Scene field.
    fn keys_in(&self, v: &Value, ty: &Ty, at: &str, out: &mut Vec<Diagnostic>) {
        match ty {
            Ty::Named(def) => {
                let def = def();
                let at = v.get("id").and_then(Value::as_str).unwrap_or(at);
                let fields = match &def.shape {
                    Shape::Newtype(_) => return self.key(def, v, at, out),
                    Shape::Record(fields) => *fields,
                    Shape::Union { tag, variants } => {
                        variants.iter().find(|var| v[tag] == var.tag).map_or(&[][..], |var| var.fields)
                    }
                    Shape::Choice(_) => &[],
                };
                for f in fields {
                    self.keys_in(&v[f.name], &f.ty, at, out);
                }
            }
            Ty::Option(t) => self.keys_in(v, t, at, out),
            Ty::List(t) | Ty::Array(t, _) => {
                for item in v.as_array().into_iter().flatten() {
                    self.keys_in(item, t, at, out);
                }
            }
            Ty::Float | Ty::Int | Ty::Bool | Ty::Str => {}
        }
    }

    fn key(&self, def: &TypeDef, v: &Value, at: &str, out: &mut Vec<Diagnostic>) {
        let kinds = [
            (MeshKey::def(), Kind::Mesh),
            (HdriKey::def(), Kind::Hdri),
            (FontKey::def(), Kind::Font),
            (ImageKey::def(), Kind::Image),
        ];
        let (Some(&(_, kind)), Some(key)) = (kinds.iter().find(|(d, _)| std::ptr::eq(*d, def)), v.as_str()) else {
            return;
        };
        let inside = || (kind == Kind::Image && self.image(key).is_ok()).then_some(kind);
        let found = self.entries.get(key).map(|e| e.asset.kind).or_else(inside);
        if found != Some(kind) {
            let msg = format!("the registry has no {} `{key}`", kind.noun());
            out.push(Diagnostic {
                expected: Some(kind.noun().into()),
                actual: Some(found.map_or("nothing", Kind::noun).into()),
                ..Diagnostic::new(&UNKNOWN_ASSET, Some(at.into()), msg)
            });
        }
    }

    /// Stores `bytes` under their hash and records the entry in the first root, once they
    /// decode as the engine will read them.
    pub fn ingest(&mut self, key: &str, bytes: &[u8], asset: Asset) -> io::Result<()> {
        if matches!(asset.license, License::Ofl { .. }) && asset.kind != Kind::Font {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("`{key}`: OFL covers fonts only")));
        }
        match asset.kind {
            Kind::Mesh => {
                named(bytes, key, &asset.parts)?;
                for n in 0..gltf::Gltf::from_slice(bytes).map_err(invalid)?.images().len() {
                    decode(&embedded(bytes, n)?)?;
                }
            }
            Kind::Hdri => _ = hdr::decode(bytes)?,
            Kind::Font => _ = skrifa::FontRef::new(bytes).map_err(invalid)?,
            Kind::Image => _ = decode(bytes)?,
        }
        let entry = Entry { hash: blake3::hash(bytes).to_hex().to_string(), asset };
        let root = &self.roots[0];
        fs::create_dir_all(root)?;
        // Held until it is dropped: another process may be adding to the same registry.
        let turn = fs::File::create(root.join("registry.lock"))?;
        turn.lock()?;
        write_whole(&root.join(&entry.hash), bytes)?;
        let mut own = listed(root)?;
        own.insert(key.into(), entry.clone());
        write_whole(&root.join(REGISTRY), &serde_json::to_vec_pretty(&own).map_err(invalid)?)?;
        self.entries.insert(key.into(), entry);
        Ok(())
    }
}

const REGISTRY: &str = "registry.json";

/// Writes `<path>.part` first, so that a file under its own name is whole.
pub fn write_whole(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let part = path.with_added_extension("part");
    fs::write(&part, bytes)?;
    fs::rename(part, path)
}

impl Kind {
    fn noun(self) -> &'static str {
        match self {
            Kind::Mesh => "mesh",
            Kind::Hdri => "HDRI",
            Kind::Font => "font",
            Kind::Image => "image",
        }
    }
}

fn invalid(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

/// The triangles of a binary or embedded glTF's default scene, node transforms applied.
/// `parts` numbers the connected components.
pub fn read_glb(bytes: &[u8]) -> io::Result<TriMesh> {
    Ok(import(bytes, "")?.mesh)
}

fn buffers(g: &gltf::Gltf) -> io::Result<Vec<Vec<u8>>> {
    g.buffers()
        .map(|b| match b.source() {
            gltf::buffer::Source::Bin => g.blob.clone().ok_or_else(|| invalid("the GLB has no binary chunk")),
            gltf::buffer::Source::Uri(uri) => data_uri(uri),
        })
        .collect()
}

/// A mesh file with a name for each of its parts, or without names.
fn named(bytes: &[u8], key: &str, parts: &[String]) -> io::Result<Imported> {
    let read = import(bytes, key)?;
    let found = read.mesh.parts.iter().max().map_or(0, |p| p + 1) as usize;
    if !parts.is_empty() && parts.len() != found {
        let msg = format!("`{key}` names {} parts but its mesh has {found} connected components", parts.len());
        return Err(invalid(msg));
    }
    Ok(Imported { parts: parts.to_vec(), ..read })
}

/// The pixels of an image file, at most `IMAGE_SIDE` a side.
pub fn decode(bytes: &[u8]) -> io::Result<image::DynamicImage> {
    let mut reader = image::ImageReader::new(io::Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(IMAGE_SIDE), Some(IMAGE_SIDE));
    reader.limits(limits);
    reader.decode().map_err(invalid)
}

/// The file of image `n` in a glTF.
fn embedded(bytes: &[u8], n: usize) -> io::Result<Vec<u8>> {
    let g = gltf::Gltf::from_slice(bytes).map_err(invalid)?;
    let missing = || invalid(format!("the glTF has no image {n}"));
    match g.images().nth(n).ok_or_else(missing)?.source() {
        gltf::image::Source::Uri { uri, .. } => data_uri(uri),
        gltf::image::Source::View { view, .. } => {
            let buffers = buffers(&g)?;
            let data = buffers[view.buffer().index()].get(view.offset()..).and_then(|b| b.get(..view.length()));
            data.map(<[u8]>::to_vec).ok_or_else(missing)
        }
    }
}

/// glTF's metallic-roughness material in OpenPBR, its images named for the mesh `key`.
// ponytail: no KHR extensions, occlusion (the tracer finds its own) or normal scale; a masked
// alpha blends instead of cutting. Add what a provider's files turn out to need.
fn material(m: &gltf::Material, key: &str) -> Material {
    let pbr = m.pbr_metallic_roughness();
    let [r, g, b, a] = pbr.base_color_factor().map(f64::from);
    let base = pbr.base_color_texture().map(|t| (t.texture(), t.tex_coord()));
    let metal = pbr.metallic_roughness_texture().map(|t| (t.texture(), t.tex_coord()));
    let normal = m.normal_texture().map(|t| (t.texture(), t.tex_coord()));
    let glow = m.emissive_texture().map(|t| (t.texture(), t.tex_coord()));
    let clear = m.alpha_mode() != gltf::material::AlphaMode::Opaque;
    let bound = [
        (TexParam::BaseColor, &base, Channel::R),
        (TexParam::GeometryOpacity, if clear { &base } else { &None }, Channel::A),
        (TexParam::BaseMetalness, &metal, Channel::B),
        (TexParam::SpecularRoughness, &metal, Channel::G),
        (TexParam::Normal, &normal, Channel::R),
        (TexParam::Emission, &glow, Channel::R),
    ];
    let textures = bound.into_iter().filter_map(|(param, texture, channel)| {
        let (texture, _) = texture.as_ref().filter(|(_, set)| *set == uv_set(m))?;
        let image = ImageKey(format!("{key}#{}", texture.source().index()));
        Some(Texture { param, image, mapping: Mapping::Uv, channel })
    });
    Material {
        base_color: Rgb::from_rec709([r, g, b]),
        base_metalness: pbr.metallic_factor().into(),
        specular_roughness: pbr.roughness_factor().into(),
        geometry_opacity: if clear { a } else { 1.0 },
        emission_luminance: 1.0,
        emission_color: Rgb::from_rec709(m.emissive_factor().map(f64::from)),
        textures: textures.collect(),
        ..Material::DEFAULT
    }
}

/// The UV set a mesh keeps: its base color's.
// ponytail: one set a vertex; a texture on another set is left off. Baked lightmaps, which the
// engine does not read, are what usually has a second one.
fn uv_set(m: &gltf::Material) -> u32 {
    m.pbr_metallic_roughness().base_color_texture().map_or(0, |t| t.tex_coord())
}

/// Refuses an accessor that is not `count` values of `shape` and one of `kinds`, or that reads
/// past its data: the gltf crate panics on some of these and leaves others out.
fn sound(
    a: &gltf::Accessor,
    buffers: &[Vec<u8>],
    count: usize,
    shape: Dimensions,
    kinds: &[DataType],
) -> io::Result<()> {
    let fits = |view: gltf::buffer::View, offset: usize, item: usize, count: usize| {
        let stride = view.stride().unwrap_or(item);
        let last = count.checked_sub(1).and_then(|n| n.checked_mul(stride));
        let end = last.and_then(|n| n.checked_add(item)?.checked_add(offset));
        let bytes = view.offset().checked_add(view.length());
        stride >= item
            && end.is_some_and(|e| e <= view.length())
            && bytes.is_some_and(|e| buffers.get(view.buffer().index()).is_some_and(|b| e <= b.len()))
    };
    let base = a.view().map_or(a.sparse().is_some(), |v| fits(v, a.offset(), a.size(), a.count()));
    let sparse = a.sparse().is_none_or(|s| {
        let (at, new) = (s.indices(), s.values());
        fits(at.view(), at.offset(), at.index_type().size(), s.count())
            && fits(new.view(), new.offset(), a.size(), s.count())
    });
    if a.count() == count && a.dimensions() == shape && kinds.contains(&a.data_type()) && base && sparse {
        return Ok(());
    }
    Err(invalid(format!("accessor {} does not fit its data or its use", a.index())))
}

fn import(bytes: &[u8], key: &str) -> io::Result<Imported> {
    let g = gltf::Gltf::from_slice(bytes).map_err(invalid)?;
    let buffers = buffers(&g)?;
    let mut materials = vec![];
    let mut slots: HashMap<Option<usize>, u32> = HashMap::new();
    let mut faces = vec![];
    let scene = g.default_scene().or_else(|| g.scenes().next()).ok_or_else(|| invalid("the glTF has no scene"))?;
    let mut mesh = TriMesh::default();
    let mut seen = vec![false; g.nodes().len()];
    let mut morphs: Vec<BlendShape> = vec![];
    let mut todo: Vec<(gltf::Node, [[f32; 4]; 4])> = scene.nodes().map(|n| (n, IDENTITY)).collect();
    while let Some((node, parent)) = todo.pop() {
        // glTF nodes form a strict tree; a node reached twice would repeat or never end.
        if std::mem::replace(&mut seen[node.index()], true) {
            return Err(invalid(format!("node {} is reached twice; glTF nodes must form a tree", node.index())));
        }
        let m = mul(&parent, &node.transform().matrix());
        let shapes = node.mesh().map(|m| shape_names(&m)).unwrap_or_default();
        for prim in node.mesh().iter().flat_map(|m| m.primitives()) {
            if prim.mode() != gltf::mesh::Mode::Triangles {
                return Err(invalid(format!("a primitive is drawn as {:?}, not triangles", prim.mode())));
            }
            let points = prim.get(&Semantic::Positions).ok_or_else(|| invalid("a primitive has no positions"))?;
            let set = uv_set(&prim.material());
            let (count, uv) = (points.count(), [DataType::F32, DataType::U8, DataType::U16]);
            sound(&points, &buffers, count, Dimensions::Vec3, &[DataType::F32])?;
            if let Some(a) = prim.get(&Semantic::Normals) {
                sound(&a, &buffers, count, Dimensions::Vec3, &[DataType::F32])?;
            }
            if let Some(a) = prim.get(&Semantic::TexCoords(set)) {
                sound(&a, &buffers, count, Dimensions::Vec2, &uv)?;
            }
            if let Some(a) = prim.indices() {
                let whole = [DataType::U8, DataType::U16, DataType::U32];
                sound(&a, &buffers, a.count(), Dimensions::Scalar, &whole)?;
            }
            // Before anything is read: a sparse accessor needs no data for the values it counts.
            let corners = prim.indices().map_or(count, |a| a.count());
            if mesh.positions.len().saturating_add(count).max(mesh.triangles.len() + corners / 3) > MAX_ELEMENTS {
                return Err(invalid(format!("the mesh has over {MAX_ELEMENTS} triangles or vertices")));
            }
            for a in prim.morph_targets().filter_map(|t| t.positions()) {
                sound(&a, &buffers, count, Dimensions::Vec3, &[DataType::F32])?;
            }
            let moved = (mesh.positions.len() + count).saturating_mul(prim.morph_targets().len());
            if moved > MAX_ELEMENTS {
                return Err(invalid(format!("the blend shapes move over {MAX_ELEMENTS} vertices")));
            }
            let r = prim.reader(|b| buffers.get(b.index()).map(Vec::as_slice));
            let base = mesh.positions.len() as u32;
            for (i, (by, _, _)) in r.read_morph_targets().enumerate() {
                let (name, weight) = shapes.get(i).cloned().unwrap_or((format!("shape {i}"), 0.0));
                let at = morphs.iter().position(|m| m.name == name).unwrap_or_else(|| {
                    morphs.push(BlendShape { name, weight, by: vec![] });
                    morphs.len() - 1
                });
                let linear = [m[0], m[1], m[2]].map(|c| [c[0], c[1], c[2]]);
                morphs[at].by.resize(base as usize, [0.0; 3]);
                morphs[at].by.extend(by.into_iter().flatten().map(|d| self::linear(&linear, d)));
            }
            let positions: Vec<[f32; 3]> =
                r.read_positions().ok_or_else(|| invalid("a primitive has no positions"))?.collect();
            let indices: Vec<u32> = match r.read_indices() {
                Some(i) => i.into_u32().collect(),
                None => (0..positions.len() as u32).collect(),
            };
            let triangles: Vec<[u32; 3]> = indices.as_chunks().0.to_vec();
            if triangles.iter().flatten().any(|&i| i as usize >= positions.len()) {
                return Err(invalid("a triangle index is out of range"));
            }
            let normals: Vec<[f32; 3]> = match r.read_normals() {
                Some(n) => n.collect(),
                None => vertex_normals(&positions, &triangles),
            };
            let slot = *slots.entry(prim.material().index()).or_insert_with(|| {
                materials.push(material(&prim.material(), key));
                materials.len() as u32 - 1
            });
            faces.resize(faces.len() + triangles.len(), slot);
            if let Some(uvs) = r.read_tex_coords(set) {
                mesh.uvs.resize(base as usize, [0.0; 2]);
                mesh.uvs.extend(uvs.into_f32());
            }
            let (cof, mirrors) = cofactor(&m);
            mesh.positions.extend(positions.iter().map(|p| point(&m, *p)));
            mesh.normals.extend(normals.iter().map(|n| normalize(linear(&cof, *n))));
            // A mirror turns the corners' order around, and with it which side is the front.
            let order = if mirrors { [0, 2, 1] } else { [0, 1, 2] };
            mesh.triangles.extend(triangles.iter().map(|t| order.map(|i| t[i] + base)));
        }
        todo.extend(node.children().map(|c| (c, m)));
    }
    let moved = morphs.iter().flat_map(|m| &m.by);
    if !mesh.positions.iter().chain(&mesh.normals).chain(moved).flatten().all(|c| c.is_finite()) {
        return Err(invalid("a vertex is not at a finite place"));
    }
    if !mesh.uvs.is_empty() {
        mesh.uvs.resize(mesh.positions.len(), [0.0; 2]);
    }
    mesh.parts = components(&mesh);
    let double_sided = g.materials().any(|m| m.double_sided());
    Ok(Imported { mesh, parts: vec![], materials, faces, double_sided, morphs })
}

/// The names and weights of a mesh's blend shapes: `extras.targetNames`, as Blender writes them.
pub fn shape_names(m: &gltf::Mesh) -> Vec<(String, f32)> {
    #[derive(Deserialize)]
    struct Extras {
        #[serde(rename = "targetNames")]
        names: Vec<String>,
    }
    let extras = m.extras().as_ref().and_then(|e| serde_json::from_str::<Extras>(e.get()).ok());
    let weights = m.weights().unwrap_or_default();
    let names = extras.map(|e| e.names).unwrap_or_default();
    let weight = |i: usize| weights.get(i).copied().unwrap_or(0.0);
    (0..names.len().max(weights.len()))
        .map(|i| (names.get(i).cloned().unwrap_or_else(|| format!("shape {i}")), weight(i)))
        .collect()
}

/// Triangles, and vertices, of a mesh: far above any product (image-to-3D tops out near 2M
/// triangles), low enough that a hostile file cannot exhaust memory by instancing.
const MAX_ELEMENTS: usize = 20_000_000;

fn data_uri(uri: &str) -> io::Result<Vec<u8>> {
    let data = uri
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))
        .ok_or_else(|| invalid(format!("`{uri}` is not embedded; pinned files must be self-contained")))?
        .1;
    base64::engine::general_purpose::STANDARD.decode(data).map_err(invalid)
}

/// Per triangle, the number of its connected component; components are joined by shared
/// vertices and by vertices at the same position, and numbered by their lowest vertex.
fn components(mesh: &TriMesh) -> Vec<u32> {
    let mut parent: Vec<usize> = (0..mesh.positions.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let union = |parent: &mut Vec<usize>, a: usize, b: usize| {
        let (ra, rb) = (root(parent, a), root(parent, b));
        parent[ra.max(rb)] = ra.min(rb);
    };
    let mut at: HashMap<[u32; 3], usize> = HashMap::new();
    for (i, p) in mesh.positions.iter().enumerate() {
        let first = *at.entry(p.map(f32::to_bits)).or_insert(i);
        union(&mut parent, first, i);
    }
    for t in &mesh.triangles {
        union(&mut parent, t[0] as usize, t[1] as usize);
        union(&mut parent, t[0] as usize, t[2] as usize);
    }
    // Each root is its component's lowest vertex; number the roots triangles reach, in order.
    let mut used: Vec<usize> = mesh.triangles.iter().map(|t| root(&mut parent, t[0] as usize)).collect();
    let roots = used.clone();
    used.sort_unstable();
    used.dedup();
    roots.iter().map(|r| used.binary_search(r).expect("a root of a triangle") as u32).collect()
}

/// Area-weighted vertex normals.
pub fn vertex_normals(positions: &[[f32; 3]], triangles: &[[u32; 3]]) -> Vec<[f32; 3]> {
    let mut n = vec![[0.0f32; 3]; positions.len()];
    for t in triangles {
        let [a, b, c] = t.map(|i| positions[i as usize]);
        let face = cross(sub(b, a), sub(c, a));
        for &i in t {
            n[i as usize] = add(n[i as usize], face);
        }
    }
    n.into_iter().map(normalize).collect()
}

const IDENTITY: [[f32; 4]; 4] =
    [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

/// Column-major 4x4 product, as glTF stores matrices.
fn mul(a: &[[f32; 4]; 4], b: &[[f32; 4]; 4]) -> [[f32; 4]; 4] {
    std::array::from_fn(|c| std::array::from_fn(|r| (0..4).map(|k| a[k][r] * b[c][k]).sum()))
}

fn point(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r])
}

fn linear(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| m[0][r] * v[0] + m[1][r] * v[1] + m[2][r] * v[2])
}

/// The cofactor matrix of `m`'s linear part: the inverse transpose up to a positive scale
/// that keeps normals on their side, and whether `m` mirrors.
fn cofactor(m: &[[f32; 4]; 4]) -> ([[f32; 3]; 3], bool) {
    let col = |c: usize| [m[c][0], m[c][1], m[c][2]];
    let (x, y, z) = (col(0), col(1), col(2));
    let mirrors = dot(x, cross(y, z)) < 0.0;
    let s = if mirrors { -1.0 } else { 1.0 };
    ([cross(y, z), cross(z, x), cross(x, y)].map(|c| c.map(|v| v * s)), mirrors)
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalize(v: [f32; 3]) -> [f32; 3] {
    let l = dot(v, v).sqrt();
    if l > 0.0 { v.map(|x| x / l) } else { [0.0, 1.0, 0.0] }
}

/// A binary glTF under construction: JSON arrays plus one binary buffer.
pub struct Glb {
    json: serde_json::Map<String, Value>,
    bin: Vec<u8>,
}

impl Default for Glb {
    fn default() -> Self {
        let Value::Object(json) = json!({"asset": {"version": "2.0", "generator": "aesthetic++"}, "scene": 0}) else {
            unreachable!("an object literal")
        };
        Self { json, bin: vec![] }
    }
}

impl Glb {
    /// Appends `item` to the top-level array `array` and returns its index.
    pub fn push(&mut self, array: &str, item: Value) -> usize {
        let Value::Array(items) = self.json.entry(array).or_insert_with(|| json!([])) else {
            unreachable!("`{array}` is only ever an array")
        };
        items.push(item);
        items.len() - 1
    }

    /// Adds `mesh` with one primitive per part number, drawn with `materials[part]` when
    /// given, and returns the mesh index.
    pub fn mesh(&mut self, mesh: &TriMesh, materials: Option<&[usize]>) -> usize {
        let position =
            self.accessor(mesh.positions.as_flattened(), 5126, "VEC3", Some(bounds(&mesh.positions)), Some(34962));
        let normal = self.accessor(mesh.normals.as_flattened(), 5126, "VEC3", None, Some(34962));
        let mut attributes = json!({"POSITION": position, "NORMAL": normal});
        if !mesh.uvs.is_empty() {
            attributes["TEXCOORD_0"] = json!(self.accessor(mesh.uvs.as_flattened(), 5126, "VEC2", None, Some(34962)));
        }
        let parts = mesh.parts.iter().max().map_or(0, |p| p + 1);
        let primitives: Vec<Value> = (0..parts)
            .filter_map(|part| {
                let idx: Vec<u32> =
                    mesh.triangles.iter().zip(&mesh.parts).filter(|(_, p)| **p == part).flat_map(|(t, _)| *t).collect();
                (!idx.is_empty()).then(|| {
                    let indices = self.accessor(&idx, 5125, "SCALAR", None, Some(34963));
                    let mut prim = json!({"attributes": attributes, "indices": indices});
                    if let Some(m) = materials {
                        prim["material"] = json!(m[part as usize]);
                    }
                    prim
                })
            })
            .collect();
        self.push("meshes", json!({"primitives": primitives}))
    }

    /// Adds `m` as glTF 2.0 metallic-roughness, plus the KHR extensions for whatever of
    /// emission, IOR, transmission, absorption, clearcoat, sheen, specular and thin film
    /// differs from glTF's defaults, and returns the material index. Colors become linear
    /// Rec.709; a glass with no depth passes its transmission color as the base color, as
    /// glTF tints transmission by it.
    // ponytail: no anisotropy (glTF needs tangents), textures or subsurface.
    pub fn material(&mut self, m: &Material) -> usize {
        let rgb = |c: [f64; 3]| Rgb(c).to_rec709().map(|v| v.clamp(0.0, 1.0));
        let surface_tint = if m.transmission_depth.0 > 0.0 { 0.0 } else { m.transmission_weight };
        let base: [f64; 3] = std::array::from_fn(|k| {
            let b = m.base_color.0[k] * m.base_weight;
            b + (m.transmission_color.0[k] - b) * surface_tint
        });
        let [r, g, b] = rgb(base);
        let mut out = json!({
            "pbrMetallicRoughness": {
                "baseColorFactor": [r, g, b, m.geometry_opacity],
                "metallicFactor": m.base_metalness,
                "roughnessFactor": m.specular_roughness,
            },
            "alphaMode": if m.geometry_opacity < 1.0 { "BLEND" } else { "OPAQUE" },
            "doubleSided": m.geometry_thin_walled,
        });
        let mut ext = serde_json::Map::new();
        let emission = m.emission_color.to_rec709().map(|v| v.max(0.0) * m.emission_luminance);
        let peak = emission.iter().copied().fold(0.0, f64::max);
        if peak > 0.0 {
            out["emissiveFactor"] = json!(emission.map(|v| v / peak));
            ext.insert("KHR_materials_emissive_strength".into(), json!({"emissiveStrength": peak}));
        }
        if m.specular_ior != 1.5 {
            ext.insert("KHR_materials_ior".into(), json!({"ior": m.specular_ior}));
        }
        if m.transmission_weight > 0.0 {
            ext.insert("KHR_materials_transmission".into(), json!({"transmissionFactor": m.transmission_weight}));
        }
        if m.transmission_weight > 0.0 && m.transmission_depth.0 > 0.0 {
            let volume = json!({
                "thicknessFactor": 1.0,
                "attenuationColor": rgb(m.transmission_color.0),
                "attenuationDistance": m.transmission_depth.0,
            });
            ext.insert("KHR_materials_volume".into(), volume);
        }
        if m.coat_weight > 0.0 {
            let coat = json!({"clearcoatFactor": m.coat_weight, "clearcoatRoughnessFactor": m.coat_roughness});
            ext.insert("KHR_materials_clearcoat".into(), coat);
        }
        if m.fuzz_weight > 0.0 {
            let sheen = json!({
                "sheenColorFactor": rgb(m.fuzz_color.0.map(|c| c * m.fuzz_weight)),
                "sheenRoughnessFactor": m.fuzz_roughness,
            });
            ext.insert("KHR_materials_sheen".into(), sheen);
        }
        if m.specular_weight != 1.0 || m.specular_color != Rgb([1.0; 3]) {
            let spec = json!({"specularFactor": m.specular_weight, "specularColorFactor": rgb(m.specular_color.0)});
            ext.insert("KHR_materials_specular".into(), spec);
        }
        if m.thin_film_weight > 0.0 {
            let nm = m.thin_film_thickness.0 * 1e9;
            let film = json!({
                "iridescenceFactor": m.thin_film_weight,
                "iridescenceIor": m.thin_film_ior,
                "iridescenceThicknessMinimum": nm,
                "iridescenceThicknessMaximum": nm,
            });
            ext.insert("KHR_materials_iridescence".into(), film);
        }
        for name in ext.keys() {
            let Value::Array(used) = self.json.entry("extensionsUsed").or_insert_with(|| json!([])) else {
                unreachable!("`extensionsUsed` is only ever an array")
            };
            if !used.iter().any(|u| u == name) {
                used.push(json!(name));
            }
        }
        if !ext.is_empty() {
            out["extensions"] = Value::Object(ext);
        }
        self.push("materials", out)
    }

    /// Writes `data` (f32 or u32 words; `kind` SCALAR or VEC2–VEC4) to the buffer and returns
    /// its accessor index. `target` is the buffer view's: vertices, indices, or none for
    /// animation samples.
    pub fn accessor<T: ToLe + Copy>(
        &mut self,
        data: &[T],
        component: u32,
        kind: &str,
        bounds: Option<([f32; 3], [f32; 3])>,
        target: Option<u32>,
    ) -> usize {
        let width = kind.strip_prefix("VEC").and_then(|n| n.parse().ok()).unwrap_or(1);
        let count = data.len() / width;
        let offset = self.bin.len();
        for v in data {
            self.bin.extend_from_slice(&v.to_le());
        }
        let mut view = json!({"buffer": 0, "byteOffset": offset, "byteLength": self.bin.len() - offset});
        if let Some(t) = target {
            view["target"] = json!(t);
        }
        let view = self.push("bufferViews", view);
        let mut a = json!({"bufferView": view, "componentType": component, "count": count, "type": kind});
        if let Some((lo, hi)) = bounds {
            a["min"] = json!(lo);
            a["max"] = json!(hi);
        }
        self.push("accessors", a)
    }

    pub fn finish(mut self) -> Vec<u8> {
        self.json.insert("buffers".into(), json!([{"byteLength": self.bin.len()}]));
        let mut text = serde_json::to_vec(&self.json).expect("JSON values serialize");
        text.resize(text.len().next_multiple_of(4), b' ');
        self.bin.resize(self.bin.len().next_multiple_of(4), 0);
        let total = 12 + 8 + text.len() + 8 + self.bin.len();
        let mut out = Vec::with_capacity(total);
        let word = |out: &mut Vec<u8>, w: usize| out.extend_from_slice(&(w as u32).to_le_bytes());
        out.extend_from_slice(b"glTF");
        word(&mut out, 2);
        word(&mut out, total);
        word(&mut out, text.len());
        out.extend_from_slice(b"JSON");
        out.extend_from_slice(&text);
        word(&mut out, self.bin.len());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(&self.bin);
        out
    }
}

fn bounds(points: &[[f32; 3]]) -> ([f32; 3], [f32; 3]) {
    points.iter().fold(([f32::MAX; 3], [f32::MIN; 3]), |(lo, hi), p| {
        (std::array::from_fn(|i| lo[i].min(p[i])), std::array::from_fn(|i| hi[i].max(p[i])))
    })
}

/// A buffer word in little-endian order.
pub trait ToLe {
    fn to_le(self) -> [u8; 4];
}

impl ToLe for f32 {
    fn to_le(self) -> [u8; 4] {
        self.to_le_bytes()
    }
}

impl ToLe for u32 {
    fn to_le(self) -> [u8; 4] {
        self.to_le_bytes()
    }
}

/// A GLB of `mesh` alone, one primitive per part, in one node of one scene.
pub fn write_glb(mesh: &TriMesh) -> Vec<u8> {
    write_morphs(mesh, &[])
}

/// `write_glb` with blend shapes.
pub fn write_morphs(mesh: &TriMesh, morphs: &[BlendShape]) -> Vec<u8> {
    let mut g = Glb::default();
    let m = g.mesh(mesh, None);
    if !morphs.is_empty() {
        let targets: Vec<Value> = morphs
            .iter()
            .map(|s| json!({"POSITION": g.accessor(s.by.as_flattened(), 5126, "VEC3", Some(bounds(&s.by)), Some(34962))}))
            .collect();
        let mesh = &mut g.json["meshes"][m];
        for prim in mesh["primitives"].as_array_mut().into_iter().flatten() {
            prim["targets"] = json!(targets);
        }
        mesh["weights"] = json!(morphs.iter().map(|s| s.weight).collect::<Vec<f32>>());
        mesh["extras"] = json!({"targetNames": morphs.iter().map(|s| &s.name).collect::<Vec<_>>()});
    }
    let node = g.push("nodes", json!({"mesh": m}));
    g.push("scenes", json!({"nodes": [node]}));
    g.finish()
}

/// An image-to-3D service. Returns GLB with shape and base color, no PBR maps. The base
/// color only helps a person name the parts at ingest; scenes never show it.
pub trait ImageTo3d {
    fn generate(&self, image_png: &[u8], seed: u64) -> io::Result<Vec<u8>>;
}

/// Primary: Tripo H3.1 over the v3 API, model version pinned, seed passed as `model_seed`.
// ponytail: written from the API docs (2026-12); untested against the live service, which
// needs a key. The image goes inline as a data URL.
pub struct Tripo {
    pub api_key: String,
    /// `TRIPO_API`, except in tests.
    pub base_url: String,
}

pub const TRIPO_API: &str = "https://openapi.tripo3d.ai/v3";
/// Tripo H3.1.
pub const TRIPO_MODEL: &str = "v3.1-20260211";

/// Backup: Meshy 7.5 over the v2 API. The account must have training on user data turned off.
// ponytail: Meshy takes no seed, so the same image can give another mesh; the seed recorded
// in the license is the caller's. Untested against the live service, like Tripo.
pub struct Meshy {
    pub api_key: String,
    /// `MESHY_API`, except in tests.
    pub base_url: String,
}

pub const MESHY_API: &str = "https://api.meshy.ai/openapi/v2";
pub const MESHY_MODEL: &str = "meshy-7.5";

impl ImageTo3d for Tripo {
    fn generate(&self, image_png: &[u8], seed: u64) -> io::Result<Vec<u8>> {
        let body = json!({"input": png_data_url(image_png), "model": TRIPO_MODEL, "texture": true, "pbr": false, "model_seed": seed});
        let created = post(&format!("{}/generation/image-to-model", self.base_url), &self.api_key, &body)?;
        let id = created["data"]["task_id"].as_str().ok_or_else(|| invalid(format!("no task id in {created}")))?;
        let url = format!("{}/tasks/{id}", self.base_url);
        let model = poll(|| {
            let task = get(&url, &self.api_key)?;
            let data = &task["data"];
            Ok(match data["status"].as_str() {
                Some("success") => Some(data["output"]["model_url"].as_str().map(str::to_owned)),
                Some("failed" | "cancelled" | "banned" | "expired") => {
                    return Err(io::Error::other(format!("Tripo task {id} ended: {data}")));
                }
                _ => None,
            })
        })?;
        download(&model.ok_or_else(|| invalid("Tripo returned no model_url"))?)
    }
}

impl ImageTo3d for Meshy {
    fn generate(&self, image_png: &[u8], seed: u64) -> io::Result<Vec<u8>> {
        let _ = seed;
        let body = json!({"image_url": png_data_url(image_png), "ai_model": MESHY_MODEL, "should_texture": true, "enable_pbr": false});
        let created = post(&format!("{}/image-to-3d", self.base_url), &self.api_key, &body)?;
        let id = created["id"].as_str().ok_or_else(|| invalid(format!("no task id in {created}")))?;
        let url = format!("{}/tasks/{id}", self.base_url);
        let model = poll(|| {
            let task = get(&url, &self.api_key)?;
            Ok(match task["status"].as_str() {
                Some("SUCCEEDED") => Some(task["model_urls"]["glb"].as_str().map(str::to_owned)),
                Some("FAILED" | "CANCELED") => return Err(io::Error::other(format!("Meshy task {id} ended: {task}"))),
                _ => None,
            })
        })?;
        download(&model.ok_or_else(|| invalid("Meshy returned no glb URL"))?)
    }
}

fn png_data_url(png: &[u8]) -> String {
    format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png))
}

fn post(url: &str, key: &str, body: &Value) -> io::Result<Value> {
    json_of(ureq::post(url).header("Authorization", format!("Bearer {key}")).send_json(body))
}

fn get(url: &str, key: &str) -> io::Result<Value> {
    json_of(ureq::get(url).header("Authorization", format!("Bearer {key}")).call())
}

fn json_of(resp: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> io::Result<Value> {
    resp.map_err(io::Error::other)?.body_mut().read_json().map_err(io::Error::other)
}

/// Calls `step` every 5 seconds until it returns a result, for at most 30 minutes.
fn poll<T>(mut step: impl FnMut() -> io::Result<Option<T>>) -> io::Result<T> {
    for _ in 0..360 {
        if let Some(done) = step()? {
            return Ok(done);
        }
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
    Err(io::Error::new(io::ErrorKind::TimedOut, "the task did not finish in 30 minutes"))
}

/// The body at `url`, up to 1 GiB.
pub fn download(url: &str) -> io::Result<Vec<u8>> {
    let mut resp = ureq::get(url).call().map_err(io::Error::other)?;
    resp.body_mut().with_config().limit(1 << 30).read_to_vec().map_err(io::Error::other)
}

//! `cargo xtask assets [root]`: fills an asset registry (default `assets/`) with what the
//! examples and tests name. Meshes are stand-ins built here from primitives; the HDRI and
//! the font are downloaded and checked against pinned hashes.

use aes_assets::{Asset, Kind, License, Registry, TriMesh, download, write_glb};
use aes_geom::{Transform, build};
use aes_ir::{Material, NodeKind, Placement};
use std::path::Path;

/// Each top-level group is one asset; its children are the parts, in order.
const STAND_INS: &str = r#"
import aesthetic as ae
from aesthetic.units import cm, mm, deg

serum = ae.geo.group(
    "serum_bottle",
    ae.geo.subtract(
        "glass",
        ae.geo.union(
            "glass_outer",
            ae.geo.cylinder("body", cm(2.2), cm(9), fillet=mm(6)),
            ae.geo.at(ae.geo.cylinder("neck", cm(0.9), cm(1.6)), (cm(0), cm(5), cm(0))),
        ),
        ae.geo.at(ae.geo.cylinder("hollow", cm(2.0), cm(8.6), fillet=mm(4)), (cm(0), mm(1), cm(0))),
        ae.geo.at(ae.geo.cylinder("throat", cm(0.7), cm(2)), (cm(0), cm(5), cm(0))),
    ),
    ae.geo.at(ae.geo.cylinder("liquid", cm(1.95), cm(6), fillet=mm(4)), (cm(0), mm(-11.5), cm(0))),
    ae.geo.at(ae.geo.cylinder("cap", cm(1.2), cm(2.6), fillet=mm(1.5)), (cm(0), mm(71.2), cm(0))),
)

case = ae.geo.group(
    "phone_case_clear",
    ae.geo.subtract(
        "shell",
        ae.geo.round_box("outer", (cm(7.8), cm(16.2), cm(1.1)), fillet=mm(5)),
        ae.geo.at(ae.geo.round_box("pocket", (cm(7.4), cm(15.8), cm(1.1)), fillet=mm(4)), (cm(0), cm(0), mm(-1.5))),
        ae.geo.at(ae.geo.round_box("camera", (cm(3.2), cm(3.4), cm(1)), fillet=mm(4)), (cm(-1.8), cm(5.8), mm(5))),
    ),
)

side = (deg(0), deg(0), deg(90))
headphones = ae.geo.group(
    "headphones_over_ear",
    ae.geo.union(
        "headphones",
        ae.geo.subtract(
            "band",
            ae.geo.at(ae.geo.torus("arc", cm(8), mm(9)), (cm(0), cm(0), cm(0)), (deg(90), deg(0), deg(0))),
            ae.geo.at(ae.geo.round_box("below", (cm(20), cm(10), cm(4))), (cm(0), cm(-6), cm(0))),
        ),
        ae.geo.at(ae.geo.cylinder("cup_l", cm(4), cm(3), fillet=mm(8)), (cm(-8.6), cm(-3), cm(0)), side),
        ae.geo.at(ae.geo.cylinder("cup_r", cm(4), cm(3), fillet=mm(8)), (cm(8.6), cm(-3), cm(0)), side),
        ae.geo.at(ae.geo.cylinder("cushion_l", cm(3.8), cm(1.6), fillet=mm(7)), (cm(-6.6), cm(-3), cm(0)), side),
        ae.geo.at(ae.geo.cylinder("cushion_r", cm(3.8), cm(1.6), fillet=mm(7)), (cm(6.6), cm(-3), cm(0)), side),
    ),
)

watch = ae.geo.group(
    "smartwatch",
    ae.geo.union(
        "watch",
        ae.geo.round_box("case_body", (cm(4), cm(4.6), cm(1.1)), fillet=mm(5)),
        ae.geo.at(ae.geo.cylinder("crown", mm(3.5), mm(5)), (cm(2.1), cm(0.6), cm(0)), side),
        ae.geo.at(ae.geo.round_box("strap_top", (cm(2.2), cm(1.4), mm(3.5)), fillet=mm(1.5)), (cm(0), cm(2.8), mm(-2))),
        ae.geo.at(ae.geo.round_box("strap_bottom", (cm(2.2), cm(1.4), mm(3.5)), fillet=mm(1.5)), (cm(0), cm(-2.8), mm(-2))),
    ),
)

scene = ae.scene("stand_ins", nodes=[serum, case, headphones, watch], camera=ae.cam.shot("cam", target=serum), look=ae.presets.hero())
"#;

struct Download {
    key: &'static str,
    kind: Kind,
    url: &'static str,
    blake3: &'static str,
    license: fn() -> License,
}

const DOWNLOADS: &[Download] = &[
    Download {
        key: "studio_small_09",
        kind: Kind::Hdri,
        url: "https://dl.polyhaven.org/file/ph-assets/HDRIs/hdr/2k/studio_small_09_2k.hdr",
        blake3: "49f1984d6d11d1b4b40ff26c3b67860177f6a8d57bed41e58a44f428eab3a2bd",
        license: || License::Cc0,
    },
    Download {
        key: "Pretendard",
        kind: Kind::Font,
        url: "https://cdn.jsdelivr.net/gh/orioncactus/pretendard@v1.3.9/packages/pretendard/dist/public/variable/PretendardVariable.ttf",
        blake3: "f6d0bde7efb7cce9354a6a5f67ba59dd74adb33011bcbd848892289b6d3cc04f",
        license: || License::Ofl {
            credit: "Copyright (c) 2021, Kil Hyung-jin, with Reserved Font Name Pretendard".into(),
        },
    },
];

pub fn run(root: &Path) -> Result<(), String> {
    let mut reg = Registry::open(root).map_err(|e| format!("{}: {e}", root.display()))?;
    for d in DOWNLOADS {
        if reg.entries.get(d.key).is_some_and(|e| e.hash == d.blake3) {
            println!("{}: already in the registry", d.key);
            continue;
        }
        let bytes = download(d.url).map_err(|e| format!("{}: {e}", d.url))?;
        let hash = blake3::hash(&bytes).to_hex().to_string();
        if hash != d.blake3 {
            return Err(format!("{} changed upstream: blake3 {hash}, pinned {}", d.url, d.blake3));
        }
        let asset = Asset { kind: d.kind, license: (d.license)(), source: d.url.into(), parts: vec![] };
        reg.ingest(d.key, &bytes, asset).map_err(|e| format!("{}: {e}", d.key))?;
        println!("{}: downloaded", d.key);
    }
    for (key, mesh, parts) in stand_ins(&reg)? {
        let generated = License::Generated { provider: "xtask".into(), model: "stand-in".into(), seed: 0 };
        let asset = Asset { kind: Kind::Mesh, license: generated, source: "cargo xtask assets".into(), parts };
        reg.ingest(&key, &write_glb(&mesh), asset).map_err(|e| format!("{key}: {e}"))?;
        println!("{key}: built, {} triangles", mesh.triangles.len());
    }
    Ok(())
}

/// (key, mesh, part names) for each stand-in.
fn stand_ins(reg: &Registry) -> Result<Vec<(String, TriMesh, Vec<String>)>, String> {
    let scene = aes_dsl::compile(STAND_INS).map_err(|e| format!("{e:?}"))?;
    let mut out = vec![];
    for group in &scene.nodes {
        let NodeKind::Group { children } = &group.kind else { unreachable!("every stand-in is a group") };
        let mut mesh = TriMesh::default();
        for (part, child) in children.iter().enumerate() {
            let mut diagnostics = vec![];
            let shape = build(child, &Material::DEFAULT, reg, &mut diagnostics)
                .filter(|_| diagnostics.is_empty())
                .ok_or_else(|| format!("{}: {diagnostics:?}", child.id.0))?;
            let pose = match child.placement {
                Some(Placement::At { position, rotation }) => {
                    Transform::from_euler(position.map(|l| l.0), rotation.map(|a| a.0))
                }
                _ => Transform::IDENTITY,
            };
            let base = mesh.positions.len() as u32;
            for (p, n) in shape.mesh.positions.iter().zip(&shape.mesh.normals) {
                mesh.positions.push(pose.apply(p.map(f64::from)).map(|c| c as f32));
                mesh.normals.push(pose.rotate(n.map(f64::from)).map(|c| c as f32));
            }
            mesh.triangles.extend(shape.mesh.triangles.iter().map(|t| t.map(|i| i + base)));
            mesh.parts.extend(std::iter::repeat_n(part as u32, shape.mesh.triangles.len()));
        }
        out.push((group.id.0.clone(), mesh, children.iter().map(|c| c.id.0.clone()).collect()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn stand_ins_build_and_their_parts_are_separate_pieces() {
        let root = std::env::temp_dir().join(format!("xtask-stand-ins-{}", std::process::id()));
        let reg = aes_assets::Registry::open(&root).unwrap();
        for (key, mesh, parts) in super::stand_ins(&reg).unwrap() {
            let read = aes_assets::read_glb(&aes_assets::write_glb(&mesh)).unwrap();
            assert_eq!(read.parts.iter().max().map(|p| p + 1), Some(parts.len() as u32), "{key}");
        }
    }
}

//! Composition from the camera draft at rest, text from the graded draft at the end.

use crate::{
    FLAT, LOW_CONTRAST, MERGED_SILHOUETTES, OFF_SLOT, TEXT_OVERLAP, TEXT_TOO_SMALL, TEXT_UNSAFE, UNSAFE_AREA, finding,
};
use aes_assets::Registry;
use aes_geom::{dot, sub};
use aes_ir::{ACTION_SAFE, Constraint, DEPTH_BAND, Diagnostic, NodeId, RevealUnit, TITLE_SAFE};
use aes_render::{Draft, Gpu, View, draft, grade};
use aes_scene::Resolved;
use std::collections::{BTreeMap, BTreeSet};

/// Width of the drafts these checks read; height follows the output's aspect.
const WIDTH: u32 = 480;
/// How far a slot anchor may land from its point, in frame fractions.
const SLOT: f64 = 0.05;
/// Silhouette boxes sharing this fraction of the smaller box read as one shape.
const MERGE: f64 = 0.1;
/// Smallest readable cap height, as a fraction of frame height.
const MIN_TEXT: f64 = 0.025;
/// Text at least this tall reads as large text: WCAG's lower contrast bar applies.
const LARGE_TEXT: f64 = 0.04;
/// Share of the hero's pixels text may cover.
const COVER: f64 = 0.02;

fn size(scene: &Resolved) -> [u32; 2] {
    let [w, h] = scene.scene.output.resolution.map(f64::from);
    // resolve bounds the aspect; the clamp keeps a hand-built `Resolved` from asking for more.
    [WIDTH, (f64::from(WIDTH) * h / w).round().clamp(1.0, f64::from(WIDTH) * aes_scene::ASPECT) as u32]
}

/// `node` and everything it contains, as legend entries of `d`.
fn members(scene: &Resolved, d: &Draft, node: &NodeId) -> BTreeSet<u32> {
    let containers: BTreeMap<NodeId, NodeId> =
        scene.scene.walk().into_iter().filter_map(|(n, c)| Some((n.id.clone(), c?.clone()))).collect();
    let inside = |id: &NodeId| {
        let mut at = Some(id);
        while let Some(a) = at {
            if a == node {
                return true;
            }
            at = containers.get(a);
        }
        false
    };
    d.legend.iter().enumerate().filter(|(_, id)| inside(id)).map(|(i, _)| i as u32 + 1).collect()
}

fn pixels(d: &Draft, set: &BTreeSet<u32>) -> Vec<usize> {
    (0..d.ids.len()).filter(|i| set.contains(&d.ids[*i])).collect()
}

/// x0, y0, x1, y1 in frame fractions.
fn bbox(d: &Draft, px: &[usize]) -> [f64; 4] {
    let [w, h] = d.color.size.map(f64::from);
    let width = d.color.size[0] as usize;
    let (xs, ys) = (px.iter().map(|i| (i % width) as f64), px.iter().map(|i| (i / width) as f64));
    let (x0, x1) = xs.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| (a.min(x), b.max(x + 1.0)));
    let (y0, y1) = ys.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), y| (a.min(y), b.max(y + 1.0)));
    [x0 / w, y0 / h, x1 / w, y1 / h]
}

fn shared(a: &[f64; 4], b: &[f64; 4]) -> f64 {
    let w = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let h = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let area = |r: &[f64; 4]| ((r[2] - r[0]) * (r[3] - r[1])).max(1e-12);
    w * h / area(a).min(area(b))
}

fn fractions(b: &[f64; 4]) -> String {
    format!("x {:.2}–{:.2}, y {:.2}–{:.2}", b[0], b[2], b[1], b[3])
}

pub(crate) fn composition(gpu: &Gpu, scene: &Resolved, out: &mut Vec<Diagnostic>) {
    let d = draft(gpu, scene, &scene.rest_frame(), View::Camera, size(scene));
    let camera = &scene.scene.camera;
    let box_of = |node: &NodeId| {
        let px = pixels(&d, &members(scene, &d, node));
        (!px.is_empty()).then(|| bbox(&d, &px))
    };
    let mut subjects: Vec<&NodeId> = vec![&camera.target];
    for c in &scene.scene.constraints {
        let Constraint::Frame { node, slot, .. } = c else { continue };
        subjects.push(node);
        let (point, anchor) = slot.anchor();
        let expected = format!("({:.2}, {:.2})", point[0], point[1]);
        let Some(b) = box_of(node) else {
            out.push(finding(&OFF_SLOT, node, format!("`{}` is not in the frame", node.0), expected, "not visible"));
            continue;
        };
        let at = [b[0] + anchor[0] * (b[2] - b[0]), b[1] + anchor[1] * (b[3] - b[1])];
        if (at[0] - point[0]).abs() > SLOT || (at[1] - point[1]).abs() > SLOT {
            let msg = format!("`{}` is off its {slot:?} slot", node.0);
            out.push(finding(&OFF_SLOT, node, msg, expected, format!("({:.2}, {:.2})", at[0], at[1])));
        }
    }
    subjects.dedup();
    let (lo, hi) = ((1.0 - ACTION_SAFE) / 2.0, (1.0 + ACTION_SAFE) / 2.0);
    let boxes: Vec<(&NodeId, [f64; 4])> = subjects.iter().filter_map(|n| Some((*n, box_of(n)?))).collect();
    for (n, b) in &boxes {
        if b[0] < lo || b[1] < lo || b[2] > hi || b[3] > hi {
            let msg = format!("`{}` reaches past the action-safe area", n.0);
            out.push(finding(&UNSAFE_AREA, n, msg, format!("within {lo:.3}–{hi:.3}"), fractions(b)));
        }
    }
    let separated = |a: &NodeId, b: &NodeId| {
        scene
            .scene
            .constraints
            .iter()
            .any(|c| matches!(c, Constraint::Separate { nodes, .. } if nodes.contains(a) && nodes.contains(b)))
    };
    for (i, (a, ba)) in boxes.iter().enumerate() {
        for (b, bb) in &boxes[i + 1..] {
            let s = shared(ba, bb);
            if s > MERGE && !separated(a, b) {
                let msg = format!("`{}` and `{}` overlap in the frame", a.0, b.0);
                out.push(finding(
                    &MERGED_SILHOUETTES,
                    a,
                    msg,
                    format!("under {:.0} % shared", MERGE * 100.0),
                    format!("{:.0} %", s * 100.0),
                ));
            }
        }
    }
    // Bands by each visible node's median depth against the camera target's.
    let cam = scene.rest_camera;
    let aim = dot(sub(cam.target, cam.eye), cam.forward());
    let (mut fore, mut back) = (false, false);
    for (i, _) in d.legend.iter().enumerate() {
        let mut depths: Vec<f32> = (0..d.ids.len()).filter(|p| d.ids[*p] == i as u32 + 1).map(|p| d.depth[p]).collect();
        if depths.len() * 500 < d.ids.len() {
            continue;
        }
        depths.sort_by(f32::total_cmp);
        let z = f64::from(depths[depths.len() / 2]) / aim;
        fore |= z < 1.0 - DEPTH_BAND;
        back |= z > 1.0 + DEPTH_BAND;
    }
    let empty: Vec<&str> = [("fore", fore), ("back", back)].into_iter().filter(|(_, f)| !f).map(|(b, _)| b).collect();
    if !empty.is_empty() {
        let msg = format!("nothing fills the {} band", empty.join(" or "));
        out.push(finding(
            &FLAT,
            &camera.id,
            msg,
            "a node in the fore and in the back band",
            format!("{} empty", empty.join(" and ")),
        ));
    }
}

/// sRGB-encoded to relative luminance.
fn luminance(c: [f64; 3]) -> f64 {
    let lin = c.map(|v| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) });
    0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]
}

pub(crate) fn text(gpu: &Gpu, scene: &Resolved, assets: &Registry, out: &mut Vec<Diagnostic>) {
    if scene.scene.overlays.is_empty() {
        return;
    }
    // ponytail: read at the last frame, where reveals have ended and the camera has settled.
    let fps = f64::from(scene.scene.output.fps);
    let frame = scene.at(scene.duration);
    let size = size(scene);
    let d = draft(gpu, scene, &frame, View::Camera, size);
    let graded = grade(&d.color, &scene.scene.look.grade, (scene.duration * fps).round() as u64);
    let hero = pixels(&d, &members(scene, &d, &scene.scene.camera.target));
    let [w, h] = size.map(f64::from);
    let (lo, hi) = ((1.0 - TITLE_SAFE) / 2.0, (1.0 + TITLE_SAFE) / 2.0);
    let mut placed: Vec<(&NodeId, [f64; 4])> = vec![];
    for o in &scene.scene.overlays {
        if o.size < MIN_TEXT {
            let msg = format!("`{}` has a cap height of {:.1} % of the frame", o.id.0, o.size * 100.0);
            out.push(finding(
                &TEXT_TOO_SMALL,
                &o.id,
                msg,
                format!("at least {:.1} %", MIN_TEXT * 100.0),
                format!("{:.1} %", o.size * 100.0),
            ));
        }
        let Ok(layout) = aes_media::layout(o, RevealUnit::Line, assets, size) else { continue };
        let [x, y, bw, bh] = layout.bounds.map(f64::from);
        let b = [x / w, y / h, (x + bw) / w, (y + bh) / h];
        if b[0] < lo || b[1] < lo || b[2] > hi || b[3] > hi {
            let msg = format!("`{}` reaches past the title-safe area", o.id.0);
            out.push(finding(&TEXT_UNSAFE, &o.id, msg, format!("within {lo:.2}–{hi:.2}"), fractions(&b)));
        }
        // The background is judged by its part nearest the text's own lightness.
        let width = size[0] as usize;
        let mut under: Vec<f64> = (0..graded.pixels.len())
            .filter(|i| {
                let (px, py) = ((i % width) as f64 + 0.5, (i / width) as f64 + 0.5);
                px >= x && px < x + bw && py >= y && py < y + bh
            })
            .map(|i| {
                let p = graded.pixels[i];
                luminance([p[0], p[1], p[2]].map(f64::from))
            })
            .collect();
        if !under.is_empty() {
            under.sort_by(f64::total_cmp);
            let ink = luminance(o.color.0);
            let median = under[under.len() / 2];
            let ground = if ink > median { under[under.len() * 9 / 10] } else { under[under.len() / 10] };
            let ratio = (ink.max(ground) + 0.05) / (ink.min(ground) + 0.05);
            let need = if o.size >= LARGE_TEXT { 3.0 } else { 4.5 };
            if ratio < need {
                let msg = format!("`{}` stands {ratio:.1}:1 against what is behind it", o.id.0);
                out.push(finding(&LOW_CONTRAST, &o.id, msg, format!("at least {need}:1"), format!("{ratio:.1}:1")));
            }
        }
        let covered = hero
            .iter()
            .filter(|i| {
                let (px, py) = ((*i % size[0] as usize) as f64 + 0.5, (*i / size[0] as usize) as f64 + 0.5);
                px >= x && px < x + bw && py >= y && py < y + bh
            })
            .count();
        if !hero.is_empty() && covered as f64 > COVER * hero.len() as f64 {
            let target = &scene.scene.camera.target;
            let msg = format!("`{}` covers the hero `{}`", o.id.0, target.0);
            out.push(finding(
                &TEXT_OVERLAP,
                &o.id,
                msg,
                "clear of the hero",
                format!("{:.0} % of it", 100.0 * covered as f64 / hero.len() as f64),
            ));
        }
        for (other, ob) in &placed {
            if shared(&b, ob) > 0.0 {
                let msg = format!("`{}` and `{}` overlap", o.id.0, other.0);
                out.push(finding(&TEXT_OVERLAP, &o.id, msg, "apart", fractions(&b)));
            }
        }
        placed.push((&o.id, b));
    }
}

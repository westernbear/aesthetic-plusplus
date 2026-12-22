//! Motion, sampled at the output frame rate.

use crate::physics::{bounds, colliders, near, overlap};
use crate::{CAMERA_INSIDE, CAMERA_SPEED, JERK, OVERSHOOT, PATH_COLLISION, PREDICATE, Predicate, finding};
use aes_geom::{add, dot, length, scale, sub};
use aes_ir::{Diagnostic, NodeId, Projection};
use aes_scene::{CameraPose, Frame, Resolved, drive};
use std::collections::HashSet;

/// Most a driver may run past its end.
const MAX_OVERSHOOT: f64 = 0.15;
/// A velocity change this share of the peak speed between two frames is a jerk.
const JERK_STEP: f64 = 0.9;
/// Velocities are taken over this step, in seconds.
const EPS: f64 = 1e-4;
/// Most of the frame width the view may sweep, or its distance change, in one frame.
const MAX_SWEEP: f64 = 0.03;
/// Collisions are looked for at this rate at most, in frames per second.
const COLLISION_RATE: f64 = 10.0;

pub(crate) fn check(
    scene: &Resolved,
    predicates: &[Predicate],
    touching: &HashSet<(&NodeId, &NodeId)>,
    out: &mut Vec<Diagnostic>,
) {
    for p in predicates {
        if let Some(d) = predicate(scene, p) {
            out.push(d);
        }
    }
    for (track, driver) in scene.drivers() {
        let (start, end) = scene.spans[track];
        let len = (end - start).max(1e-6);
        let peak = (0..=400).map(|i| drive(driver, len * f64::from(i) / 400.0)).fold(f64::NEG_INFINITY, f64::max);
        if peak - 1.0 > MAX_OVERSHOOT {
            let msg = format!("`{}` runs {:.0} % past its end", track.0, (peak - 1.0) * 100.0);
            out.push(finding(
                &OVERSHOOT,
                track,
                msg,
                format!("at most {:.0} %", MAX_OVERSHOOT * 100.0),
                format!("{:.0} %", (peak - 1.0) * 100.0),
            ));
        }
    }
    let fps = f64::from(scene.scene.output.fps);
    let count = (scene.duration * fps).ceil() as usize;
    let frames: Vec<Frame> = (0..=count).map(|i| scene.at(i as f64 / fps)).collect();
    // Positions now and an instant later, from one frame before the shot starts.
    let instants: Vec<(Frame, Frame)> = (0..=count + 1)
        .map(|i| {
            let t = (i as f64 - 1.0) / fps;
            (scene.at(t), scene.at(t + EPS))
        })
        .collect();
    let velocity = |at: &dyn Fn(&Frame) -> [f64; 3]| -> Vec<[f64; 3]> {
        instants.iter().map(|(a, b)| scale(sub(at(b), at(a)), 1.0 / EPS)).collect()
    };
    for id in scene.rest.keys() {
        if scene.motion(id).is_none() {
            continue;
        }
        let (lo, hi) = scene.shapes[id].bounds();
        let center = scale(add(lo, hi), 0.5);
        if let Some(t) = jerk(&velocity(&|f: &Frame| f.nodes[id].0.apply(center)), fps) {
            let msg = format!("`{}` changes speed abruptly at {t:.2} s", id.0);
            out.push(finding(&JERK, id, msg, "a smooth start and stop", format!("a jump at {t:.2} s")));
        }
    }
    let camera = &scene.scene.camera.id;
    if let Some(t) = jerk(&velocity(&|f: &Frame| f.camera.eye), fps) {
        let msg = format!("the camera changes speed abruptly at {t:.2} s");
        out.push(finding(&JERK, camera, msg, "a smooth start and stop", format!("a jump at {t:.2} s")));
    }
    let distance = |c: &CameraPose| length(sub(c.target, c.eye));
    // Half the frame's width at the target, in meters.
    let half = |c: &CameraPose| {
        let [w, _] = c.half(scene.scene.output.resolution);
        if c.projection == Projection::Perspective { w * distance(c) } else { w }
    };
    let mut worst = (0.0, 0.0);
    for (i, w) in frames.windows(2).enumerate() {
        let (a, b) = (&w[0].camera, &w[1].camera);
        let turn = dot(a.forward(), b.forward()).clamp(-1.0, 1.0).acos() / (2.0 * (half(a) / distance(a)).atan());
        let sweep = turn.max((half(b) - half(a)).abs() / half(a));
        if sweep > worst.0 {
            worst = (sweep, (i + 1) as f64 / fps);
        }
    }
    if worst.0 > MAX_SWEEP {
        let msg = format!("the view sweeps {:.1} % of the frame in one frame at {:.2} s", worst.0 * 100.0, worst.1);
        out.push(finding(
            &CAMERA_SPEED,
            camera,
            msg,
            format!("at most {:.0} % a frame", MAX_SWEEP * 100.0),
            format!("{:.1} %", worst.0 * 100.0),
        ));
    }
    collisions(scene, &frames, fps, touching, out);
}

fn predicate(scene: &Resolved, p: &Predicate) -> Option<Diagnostic> {
    let span = |n: &NodeId| scene.motion(n);
    let show = |s: Option<(f64, f64)>| s.map_or("no motion".into(), |(a, b)| format!("{a:.2}–{b:.2} s"));
    let (at, ok, msg, expected, actual) = match p {
        Predicate::Before(a, b) => {
            let ok = matches!((span(a), span(b)), (Some(x), Some(y)) if x.1 <= y.0 + 1e-9);
            let actual = format!("`{}` {}, `{}` {}", a.0, show(span(a)), b.0, show(span(b)));
            (
                a,
                ok,
                format!("`{}` must finish before `{}` starts", a.0, b.0),
                "first ends before second starts".to_string(),
                actual,
            )
        }
        Predicate::Overlap(a, b) => {
            let ok = matches!((span(a), span(b)), (Some(x), Some(y)) if x.0 < y.1 && y.0 < x.1);
            let actual = format!("`{}` {}, `{}` {}", a.0, show(span(a)), b.0, show(span(b)));
            (a, ok, format!("`{}` and `{}` must move at the same time", a.0, b.0), "shared time".to_string(), actual)
        }
        Predicate::Length { node, min, max } => {
            let ok = span(node).is_some_and(|(a, b)| (min - 1e-9..=max + 1e-9).contains(&(b - a)));
            let actual = span(node).map_or("no motion".into(), |(a, b)| format!("{:.2} s", b - a));
            (
                node,
                ok,
                format!("`{}` must move for {min:.2}–{max:.2} s", node.0),
                format!("{min:.2}–{max:.2} s"),
                actual,
            )
        }
    };
    (!ok).then(|| finding(&PREDICATE, at, msg, expected, actual))
}

/// When a velocity (one per frame, from one frame before the shot) changes by more than
/// `JERK_STEP` of its peak between two frames: a move that starts, stops or turns at full
/// speed, as linear keys do. Even a quick spring needs a few frames to reach its speed.
fn jerk(velocity: &[[f64; 3]], fps: f64) -> Option<f64> {
    let peak = velocity.iter().map(|v| length(*v)).fold(0.0, f64::max);
    if peak < 1e-4 {
        return None;
    }
    velocity.windows(2).position(|w| length(sub(w[1], w[0])) > JERK_STEP * peak).map(|i| i as f64 / fps)
}

/// Solids that share volume while moving, unless they touch at rest; the camera inside a solid.
fn collisions(
    scene: &Resolved,
    frames: &[Frame],
    fps: f64,
    touching: &HashSet<(&NodeId, &NodeId)>,
    out: &mut Vec<Diagnostic>,
) {
    let local = colliders(scene);
    let ids: Vec<&NodeId> = local.keys().copied().collect();
    let moving: HashSet<&NodeId> =
        ids.iter().copied().filter(|id| frames.iter().any(|f| f.nodes[*id].0 != scene.rest[*id])).collect();
    let every = (fps / COLLISION_RATE).ceil().max(1.0) as usize;
    let mut reported: HashSet<(&NodeId, &NodeId)> = HashSet::new();
    let mut inside = false;
    for f in frames.iter().step_by(every) {
        let pose = |id: &NodeId| f.nodes[id].0;
        for id in &ids {
            if !inside && f.nodes[*id].1 > 0.0 && local[id].placed(&pose(id)).contains(f.camera.eye) {
                inside = true;
                let msg = format!("the camera is inside `{}` at {:.2} s", id.0, f.t);
                out.push(finding(
                    &CAMERA_INSIDE,
                    &scene.scene.camera.id,
                    msg,
                    "outside every solid",
                    format!("inside `{}`", id.0),
                ));
            }
        }
        for (i, a) in ids.iter().enumerate() {
            for b in &ids[i + 1..] {
                let quiet = !moving.contains(a) && !moving.contains(b);
                let hidden = f.nodes[*a].1 <= 0.0 || f.nodes[*b].1 <= 0.0;
                if quiet || hidden || touching.contains(&(*a, *b)) || reported.contains(&(*a, *b)) {
                    continue;
                }
                let (ta, tb) = (pose(a), pose(b));
                if !near(&bounds(&scene.shapes[*a], &ta), &bounds(&scene.shapes[*b], &tb), 0.0) {
                    continue;
                }
                if overlap(&local[a].placed(&ta), &local[b].placed(&tb)).is_some() {
                    reported.insert((a, b));
                    let msg = format!("`{}` passes through `{}` at {:.2} s", a.0, b.0, f.t);
                    out.push(finding(
                        &PATH_COLLISION,
                        a,
                        msg,
                        "apart all along",
                        format!("intersecting at {:.2} s", f.t),
                    ));
                }
            }
        }
    }
}

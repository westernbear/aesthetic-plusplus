//! When every track runs, and its value at any time, in closed form.

use crate::DOUBLE_DRIVE;
use crate::refs::track_id;
use aes_ir::{Clip, Curve, Diagnostic, Driver, Marker, NodeId, RevealStyle, RevealUnit, Scene};
use std::collections::BTreeMap;
use std::f64::consts::PI;

/// What a track drives on its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Prop {
    Position,
    Rotation,
    Scale,
    Opacity,
    Orbit,
    Dolly,
    Reveal,
}

#[derive(Debug, Clone)]
pub(crate) struct Track {
    pub id: NodeId,
    pub target: NodeId,
    pub start: f64,
    pub end: f64,
    pub what: What,
}

/// Times in seconds from the track start, each with its value.
pub(crate) type Keyed = Vec<(f64, Vec<f64>)>;

#[derive(Debug, Clone)]
pub(crate) enum What {
    Lerp {
        prop: Prop,
        from: Vec<f64>,
        to: Vec<f64>,
        driver: Driver,
    },
    /// Keys at times from the clip's start; one track per keyed property.
    Keys {
        prop: Prop,
        keys: Keyed,
        curve: Curve,
    },
    Reveal {
        per: RevealUnit,
        style: RevealStyle,
        every: f64,
        driver: Driver,
        units: usize,
    },
    Follow {
        leader: NodeId,
        lag: f64,
        gain: f64,
    },
}

impl Track {
    pub fn prop(&self) -> Option<Prop> {
        match &self.what {
            What::Lerp { prop, .. } | What::Keys { prop, .. } => Some(*prop),
            What::Reveal { .. } => Some(Prop::Reveal),
            What::Follow { .. } => None,
        }
    }

    /// The value at `t`, held at the ends; reveal gives each unit's progress.
    pub fn value(&self, t: f64) -> Vec<f64> {
        let local = (t - self.start).max(0.0);
        match &self.what {
            What::Lerp { from, to, driver, .. } => {
                let w = if t >= self.end { 1.0 } else { drive(driver, local) };
                from.iter().zip(to).map(|(a, b)| a + (b - a) * w).collect()
            }
            What::Keys { keys, curve, .. } => {
                let i = keys.iter().rposition(|(k, _)| *k <= local);
                match i {
                    None => keys[0].1.clone(),
                    Some(i) if i + 1 == keys.len() => keys[i].1.clone(),
                    Some(i) => {
                        let ((t0, a), (t1, b)) = (&keys[i], &keys[i + 1]);
                        let w = ease(*curve, (local - t0) / (t1 - t0));
                        a.iter().zip(b).map(|(a, b)| a + (b - a) * w).collect()
                    }
                }
            }
            What::Reveal { every, driver, units, .. } => (0..*units)
                .map(|i| {
                    let u = local - i as f64 * every;
                    if u <= 0.0 {
                        0.0
                    } else if u >= duration(driver) {
                        1.0
                    } else {
                        drive(driver, u)
                    }
                })
                .collect(),
            What::Follow { .. } => vec![],
        }
    }

    /// The value before the track starts.
    pub fn first(&self) -> Vec<f64> {
        match &self.what {
            What::Lerp { from, .. } => from.clone(),
            What::Keys { keys, .. } => keys[0].1.clone(),
            What::Reveal { units, .. } => vec![0.0; *units],
            What::Follow { .. } => vec![],
        }
    }
}

/// The value of `prop` on `target` at `t` by the last track on it that has started, or the
/// first one's start value; None when no track drives it.
pub(crate) fn value(tracks: &[Track], target: &NodeId, prop: Prop, t: f64) -> Option<Vec<f64>> {
    let on: Vec<&Track> = tracks.iter().filter(|k| &k.target == target && k.prop() == Some(prop)).collect();
    let first = on.first()?;
    Some(on.iter().rev().find(|k| k.start <= t).map_or_else(|| first.first(), |k| k.value(t)))
}

/// Every track with its span, the end of the motion, and SLV005 for tracks that overlap
/// on one property.
pub(crate) fn schedule(scene: &Scene, out: &mut Vec<Diagnostic>) -> (Vec<Track>, f64) {
    let Some(root) = &scene.motion else { return (vec![], 0.0) };
    let mut s = Scheduler { scene, tracks: vec![] };
    let end = s.place(root, 0.0);
    // Follow runs from its leader's first track until `lag` after its last.
    let leaders: Vec<(usize, NodeId, f64)> = s
        .tracks
        .iter()
        .enumerate()
        .filter_map(|(i, k)| match &k.what {
            What::Follow { leader, lag, .. } => Some((i, leader.clone(), *lag)),
            _ => None,
        })
        .collect();
    for (i, leader, lag) in leaders {
        let led = s.tracks.iter().filter(|k| k.target == leader && k.prop().is_some_and(|p| p <= Prop::Scale));
        let (a, b) = led.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), k| (a.min(k.start), b.max(k.end)));
        s.tracks[i].start = if a.is_finite() { a } else { 0.0 };
        s.tracks[i].end = if b.is_finite() { b + lag } else { lag };
    }
    let mut by: BTreeMap<(&NodeId, Prop), Vec<&Track>> = BTreeMap::new();
    for k in &s.tracks {
        if let Some(p) = k.prop() {
            by.entry((&k.target, p)).or_default().push(k);
        }
    }
    for on in by.values_mut() {
        on.sort_by(|a, b| a.start.total_cmp(&b.start));
        for w in on.windows(2) {
            if w[1].start < w[0].end - 1e-9 {
                let msg = format!(
                    "`{}` ({:.2}–{:.2} s) and `{}` ({:.2}–{:.2} s) both drive `{}`",
                    w[0].id.0, w[0].start, w[0].end, w[1].id.0, w[1].start, w[1].end, w[0].target.0
                );
                out.push(Diagnostic::new(&DOUBLE_DRIVE, Some(w[1].id.0.clone()), msg));
            }
        }
    }
    let last = s.tracks.iter().map(|k| k.end).fold(end, f64::max);
    (s.tracks, last)
}

struct Scheduler<'a> {
    scene: &'a Scene,
    tracks: Vec<Track>,
}

impl Scheduler<'_> {
    /// Places `clip` from `t0`; returns when it ends in its parent's time.
    fn place(&mut self, clip: &Clip, t0: f64) -> f64 {
        let default = &self.scene.look.motion;
        let lerp = |prop, from: Vec<f64>, to: Vec<f64>, d: &Driver| What::Lerp { prop, from, to, driver: d.clone() };
        let (target, what) = match clip {
            Clip::Seq { clips } => return clips.iter().fold(t0, |t, c| self.place(c, t)),
            Clip::Par { clips } => return clips.iter().map(|c| self.place(c, t0)).fold(t0, f64::max),
            Clip::Stagger { clips, every } => {
                let ends: Vec<f64> =
                    clips.iter().enumerate().map(|(i, c)| self.place(c, t0 + i as f64 * every.0)).collect();
                return ends.into_iter().fold(t0, f64::max);
            }
            Clip::Delay { by, clip } => return self.place(clip, t0 + by.0),
            Clip::Hold { dur } => return t0 + dur.0,
            Clip::Sync { cue, clip } => {
                let at = self.scene.markers.iter().find_map(|m| match m {
                    Marker::Cue { id, at } if id == cue => Some(at.0),
                    _ => None,
                });
                self.place(clip, at.unwrap_or(0.0));
                return t0;
            }
            Clip::OnBeat { grid, n, clip } => {
                let at = self.scene.markers.iter().find_map(|m| match m {
                    Marker::Beat { id, bpm, offset } if id == grid => Some(offset.0 + f64::from(*n) * 60.0 / bpm),
                    _ => None,
                });
                self.place(clip, at.unwrap_or(0.0));
                return t0;
            }
            Clip::Move { target, start, end, driver, .. } => {
                let d = driver.as_ref().unwrap_or(default);
                (target, lerp(Prop::Position, start.map(|l| l.0).into(), end.map(|l| l.0).into(), d))
            }
            Clip::Turn { target, start, end, driver, .. } => {
                let d = driver.as_ref().unwrap_or(default);
                (target, lerp(Prop::Rotation, start.map(|a| a.0).into(), end.map(|a| a.0).into(), d))
            }
            Clip::Scale { target, start, end, driver, .. } => {
                (target, lerp(Prop::Scale, vec![*start], vec![*end], driver.as_ref().unwrap_or(default)))
            }
            Clip::Fade { target, start, end, driver, .. } => {
                (target, lerp(Prop::Opacity, vec![*start], vec![*end], driver))
            }
            Clip::Orbit { target, start, end, driver, .. } => {
                (target, lerp(Prop::Orbit, start.map(|a| a.0).into(), end.map(|a| a.0).into(), driver))
            }
            Clip::Dolly { target, start, end, driver, .. } => {
                (target, lerp(Prop::Dolly, vec![start.0], vec![end.0], driver))
            }
            Clip::Reveal { target, style, per, every, driver, .. } => {
                let text = self.scene.overlays.iter().find(|o| &o.id == target).map_or("", |o| o.text.as_str());
                let units = per.units(text).len();
                (target, What::Reveal { per: *per, style: *style, every: every.0, driver: driver.clone(), units })
            }
            Clip::Follow { target, leader, lag, gain, .. } => {
                // Takes no time in its parent; its span comes from its leader's tracks.
                let what = What::Follow { leader: leader.clone(), lag: lag.0, gain: *gain };
                let id = track_id(clip).expect("a track").clone();
                self.tracks.push(Track { id, target: target.clone(), start: t0, end: t0, what });
                return t0;
            }
            Clip::Keys { id, target, curve, position, rotation, scale, opacity } => {
                let lists: [(Prop, Keyed); 4] = [
                    (Prop::Position, position.iter().map(|k| (k.t.0, k.value.map(|l| l.0).into())).collect()),
                    (Prop::Rotation, rotation.iter().map(|k| (k.t.0, k.value.map(|a| a.0).into())).collect()),
                    (Prop::Scale, scale.iter().map(|k| (k.t.0, vec![k.value])).collect()),
                    (Prop::Opacity, opacity.iter().map(|k| (k.t.0, vec![k.value])).collect()),
                ];
                let last = lists.iter().flat_map(|(_, ks)| ks.last()).map(|(t, _)| *t).fold(0.0, f64::max);
                for (prop, keys) in lists.into_iter().filter(|(_, ks)| !ks.is_empty()) {
                    let what = What::Keys { prop, keys, curve: *curve };
                    self.tracks.push(Track { id: id.clone(), target: target.clone(), start: t0, end: t0 + last, what });
                }
                return t0 + last;
            }
        };
        let len = match &what {
            What::Lerp { driver, .. } => duration(driver),
            What::Reveal { every, driver, units, .. } => units.saturating_sub(1) as f64 * every + duration(driver),
            What::Keys { .. } | What::Follow { .. } => unreachable!("returned above"),
        };
        let id = track_id(clip).expect("a track").clone();
        self.tracks.push(Track { id, target: target.clone(), start: t0, end: t0 + len, what });
        t0 + len
    }
}

/// How long a driver runs: its `dur`, or until a spring stays within 0.1 % of rest.
pub(crate) fn duration(d: &Driver) -> f64 {
    match d {
        Driver::Ease { dur, .. } | Driver::Overshoot { dur, .. } | Driver::Anticipate { dur, .. } => dur.0,
        Driver::Spring { period, damping } => settle(period.0, *damping),
    }
}

/// Progress from 0 toward 1, `t` seconds in.
pub(crate) fn drive(d: &Driver, t: f64) -> f64 {
    match d {
        Driver::Ease { curve, dur } => ease(*curve, t / dur.0),
        Driver::Spring { period, damping } => spring(period.0, *damping, t),
        Driver::Overshoot { amount, dur } => {
            let u = (t / dur.0).clamp(0.0, 1.0) - 1.0;
            1.0 + (amount + 1.0) * u.powi(3) + amount * u.powi(2)
        }
        Driver::Anticipate { amount, dur } => {
            let u = (t / dur.0).clamp(0.0, 1.0);
            (amount + 1.0) * u.powi(3) - amount * u.powi(2)
        }
    }
}

pub(crate) fn ease(curve: Curve, u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    match curve {
        Curve::Linear => u,
        Curve::SineInOut => (1.0 - (PI * u).cos()) / 2.0,
        Curve::CubicInOut if u < 0.5 => 4.0 * u.powi(3),
        Curve::CubicInOut => 1.0 - (-2.0 * u + 2.0).powi(3) / 2.0,
        Curve::CubicOut => 1.0 - (1.0 - u).powi(3),
        Curve::QuintOut => 1.0 - (1.0 - u).powi(5),
        Curve::ExpoOut if u >= 1.0 => 1.0,
        Curve::ExpoOut => 1.0 - 2f64.powf(-10.0 * u),
    }
}

/// Unit step response of a damped oscillator with undamped `period` and damping ratio `zeta`.
pub(crate) fn spring(period: f64, zeta: f64, t: f64) -> f64 {
    let w = 2.0 * PI / period;
    if t <= 0.0 {
        return 0.0;
    }
    if zeta < 1.0 {
        let s = (1.0 - zeta * zeta).sqrt();
        1.0 - (-zeta * w * t).exp() * ((w * s * t).cos() + zeta / s * (w * s * t).sin())
    } else if zeta == 1.0 {
        1.0 - (-w * t).exp() * (1.0 + w * t)
    } else {
        let r = (zeta * zeta - 1.0).sqrt();
        let (s1, s2) = (-w * (zeta - r), -w * (zeta + r));
        1.0 + (s2 * (s1 * t).exp() - s1 * (s2 * t).exp()) / (s1 - s2)
    }
}

/// When the step response last leaves 0.1 % of 1: scanned in steps of a 400th of the
/// period up to where the decay envelope is below it, then bisected.
fn settle(period: f64, zeta: f64) -> f64 {
    let w = 2.0 * PI / period;
    // The slowest decay rate, and a bound on the amplitude in front of it.
    let (rate, amp) = if zeta < 1.0 {
        (zeta * w, 1.0 / (1.0 - zeta * zeta).sqrt())
    } else if zeta == 1.0 {
        // (1 + wt) e^(-wt) stays under 2 e^(-wt/2).
        (w / 2.0, 2.0)
    } else {
        let r = (zeta * zeta - 1.0).sqrt();
        (w * (zeta - r), zeta / r)
    };
    let bound = (1000.0 * amp).ln() / rate;
    let step = period / 400.0;
    let off = |t: f64| (spring(period, zeta, t) - 1.0).abs() > 1e-3;
    let mut last = 0.0;
    let mut t = 0.0;
    while t <= bound {
        if off(t) {
            last = t;
        }
        t += step;
    }
    let (mut a, mut b) = (last, last + step);
    for _ in 0..50 {
        let m = (a + b) / 2.0;
        if off(m) { a = m } else { b = m }
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spring_lasts_until_it_stays_within_a_thousandth_of_rest() {
        for zeta in [0.3, 0.7, 1.0, 1.5] {
            let end = settle(0.5, zeta);
            assert!((spring(0.5, zeta, end) - 1.0).abs() <= 1.0001e-3, "zeta {zeta}");
            assert!((1..200).all(|i| (spring(0.5, zeta, end + i as f64 * 0.01) - 1.0).abs() <= 1e-3), "zeta {zeta}");
            assert!((spring(0.5, zeta, end - 0.01) - 1.0).abs() > 1e-3 || zeta < 1.0, "zeta {zeta}");
        }
    }

    #[test]
    fn eases_run_from_zero_to_one() {
        for c in [Curve::Linear, Curve::SineInOut, Curve::CubicInOut, Curve::CubicOut, Curve::QuintOut, Curve::ExpoOut]
        {
            assert_eq!((ease(c, 0.0), ease(c, 1.0)), (0.0, 1.0), "{c:?}");
        }
    }
}

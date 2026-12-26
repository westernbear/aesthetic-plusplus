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
    Aim,
    Lens,
    Fstop,
    Height,
    Azimuth,
    Elevation,
    Exposure,
    Kelvin,
    BaseColor,
    Roughness,
    Emission,
    SkyExposure,
    SkyRotation,
    SkyColor,
    CameraRoll,
    CameraShiftX,
    CameraShiftY,
    GradeExposure,
    GradeContrast,
    GradeSaturation,
}

/// The target of the sky's tracks, which no node can be named.
pub(crate) const SKY: &str = "#sky";
/// The target of the grade's tracks, which no node can be named.
pub(crate) const GRADE: &str = "#grade";

#[derive(Debug, Clone)]
pub(crate) struct Track {
    pub id: NodeId,
    pub target: NodeId,
    pub start: f64,
    pub end: f64,
    pub what: What,
}

/// A value `t` seconds from the track's start.
#[derive(Debug, Clone)]
pub(crate) struct Key {
    pub t: f64,
    pub value: Vec<f64>,
    pub bezier: Option<[f64; 4]>,
}

/// The properties a clip of keys drives, each with at least one key; none for other clips.
pub(crate) fn keyed(clip: &Clip) -> Vec<(Prop, Vec<Key>)> {
    macro_rules! keys {
        ($list:expr, $v:ident => $value:expr) => {
            $list
                .iter()
                .map(|k| {
                    let $v = &k.value;
                    Key { t: k.t.0, value: $value, bezier: k.bezier }
                })
                .collect()
        };
    }
    let mut all: Vec<(Prop, Vec<Key>)> = match clip {
        Clip::Keys { position, rotation, scale, opacity, .. } => vec![
            (Prop::Position, keys!(position, v => v.map(|l| l.0).into())),
            (Prop::Rotation, keys!(rotation, v => v.map(|a| a.0).into())),
            (Prop::Scale, keys!(scale, v => vec![*v])),
            (Prop::Opacity, keys!(opacity, v => vec![*v])),
        ],
        Clip::CameraKeys { aim, lens, fstop, height, .. } => vec![
            (Prop::Aim, keys!(aim, v => v.map(|l| l.0).into())),
            (Prop::Lens, keys!(lens, v => vec![v.0])),
            (Prop::Fstop, keys!(fstop, v => vec![*v])),
            (Prop::Height, keys!(height, v => vec![v.0])),
        ],
        Clip::LightKeys { azimuth, elevation, exposure, kelvin, .. } => vec![
            (Prop::Azimuth, keys!(azimuth, v => vec![v.0])),
            (Prop::Elevation, keys!(elevation, v => vec![v.0])),
            (Prop::Exposure, keys!(exposure, v => vec![*v])),
            (Prop::Kelvin, keys!(kelvin, v => vec![*v])),
        ],
        Clip::MaterialKeys { base_color, specular_roughness, emission_luminance, .. } => vec![
            (Prop::BaseColor, keys!(base_color, v => v.0.into())),
            (Prop::Roughness, keys!(specular_roughness, v => vec![*v])),
            (Prop::Emission, keys!(emission_luminance, v => vec![*v])),
        ],
        Clip::SkyKeys { exposure, rotation, color, .. } => vec![
            (Prop::SkyExposure, keys!(exposure, v => vec![*v])),
            (Prop::SkyRotation, keys!(rotation, v => vec![v.0])),
            (Prop::SkyColor, keys!(color, v => v.0.into())),
        ],
        Clip::CameraRigKeys { roll, shift_x, shift_y, .. } => vec![
            (Prop::CameraRoll, keys!(roll, v => vec![v.0])),
            (Prop::CameraShiftX, keys!(shift_x, v => vec![*v])),
            (Prop::CameraShiftY, keys!(shift_y, v => vec![*v])),
        ],
        Clip::GradeKeys { exposure, contrast, saturation, .. } => vec![
            (Prop::GradeExposure, keys!(exposure, v => vec![*v])),
            (Prop::GradeContrast, keys!(contrast, v => vec![*v])),
            (Prop::GradeSaturation, keys!(saturation, v => vec![*v])),
        ],
        _ => vec![],
    };
    all.retain(|(_, keys)| !keys.is_empty());
    all
}

#[derive(Debug, Clone)]
pub(crate) enum What {
    Lerp {
        prop: Prop,
        from: Vec<f64>,
        to: Vec<f64>,
        driver: Driver,
    },
    /// One track per keyed property; `curve` eases into the keys without a bezier.
    Keys {
        prop: Prop,
        keys: Vec<Key>,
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
                let i = keys.iter().rposition(|k| k.t <= local);
                match i {
                    None => keys[0].value.clone(),
                    Some(i) if i + 1 == keys.len() => keys[i].value.clone(),
                    Some(i) => {
                        let (a, b) = (&keys[i], &keys[i + 1]);
                        let u = (local - a.t) / (b.t - a.t);
                        let w = b.bezier.map_or_else(|| ease(*curve, u), |z| bezier(z, u));
                        a.value.iter().zip(&b.value).map(|(a, b)| a + (b - a) * w).collect()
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
            What::Keys { keys, .. } => keys[0].value.clone(),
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
            Clip::Keys { target, curve, .. }
            | Clip::CameraKeys { target, curve, .. }
            | Clip::CameraRigKeys { target, curve, .. }
            | Clip::LightKeys { target, curve, .. }
            | Clip::MaterialKeys { target, curve, .. } => return self.keys(clip, target.clone(), *curve, t0),
            Clip::SkyKeys { curve, .. } => return self.keys(clip, NodeId(SKY.into()), *curve, t0),
            Clip::GradeKeys { curve, .. } => return self.keys(clip, NodeId(GRADE.into()), *curve, t0),
            Clip::Repeat { clip, count, ping_pong } => {
                let mut cur = t0;
                for i in 0..*count {
                    let before = self.tracks.len();
                    let next = self.place(clip, cur);
                    if *ping_pong && i % 2 == 1 {
                        for tr in &mut self.tracks[before..] {
                            let (old_start, old_end) = (tr.start, tr.end);
                            tr.start = cur + (next - old_end);
                            tr.end = cur + (next - old_start);
                            match &mut tr.what {
                                What::Lerp { from, to, .. } => std::mem::swap(from, to),
                                What::Keys { keys, .. } => {
                                    let dur = tr.end - tr.start;
                                    keys.reverse();
                                    for k in keys {
                                        k.t = (dur - k.t).max(0.0);
                                    }
                                }
                                _ => {}
                            }
                        }
                        self.tracks[before..].reverse();
                    }
                    cur = next;
                }
                return cur;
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

    /// One track for each property `clip` keys, all lasting until its last key.
    fn keys(&mut self, clip: &Clip, target: NodeId, curve: Curve, t0: f64) -> f64 {
        let id = track_id(clip).expect("a track");
        let props = keyed(clip);
        let end = t0 + props.iter().flat_map(|(_, ks)| ks.last()).map(|k| k.t).fold(0.0, f64::max);
        for (prop, keys) in props {
            let what = What::Keys { prop, keys, curve };
            self.tracks.push(Track { id: id.clone(), target: target.clone(), start: t0, end, what });
        }
        end
    }
}

/// How long a driver runs: its `dur`, or until a spring stays within 0.1 % of rest.
pub(crate) fn duration(d: &Driver) -> f64 {
    match d {
        Driver::Ease { dur, .. }
        | Driver::Overshoot { dur, .. }
        | Driver::Anticipate { dur, .. }
        | Driver::Step { dur }
        | Driver::Wiggle { dur, .. } => dur.0,
        Driver::Spring { period, damping } => settle(period.0, *damping),
    }
}

/// Progress from 0 toward 1, `t` seconds in.
pub fn drive(d: &Driver, t: f64) -> f64 {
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
        Driver::Step { dur } => {
            if t >= dur.0 {
                1.0
            } else {
                0.0
            }
        }
        Driver::Wiggle { amplitude, frequency, dur, seed } => {
            let u = (t / dur.0).clamp(0.0, 1.0);
            let x = t * frequency;
            let i = x.floor() as i64;
            let f = x - x.floor();
            let s = f * f * (3.0 - 2.0 * f);
            let hash = |n: i64| {
                let mut z = (n as u64).wrapping_add(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                z ^= z >> 31;
                (z as f64 / u64::MAX as f64) * 2.0 - 1.0
            };
            let n = hash(i) + (hash(i + 1) - hash(i)) * s;
            u + amplitude * n * (u * PI).sin()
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
        Curve::Step if u >= 1.0 => 1.0,
        Curve::Step => 0.0,
    }
}

/// CSS `cubic-bezier(x1, y1, x2, y2)`, x1 and x2 within 0 and 1, a fraction `u` of the way.
fn bezier([x1, y1, x2, y2]: [f64; 4], u: f64) -> f64 {
    let at = |a: f64, b: f64, s: f64| ((1.0 + 3.0 * (a - b)) * s + 3.0 * b - 6.0 * a) * s * s + 3.0 * a * s;
    // x never falls as s grows, so halving finds the s where it reaches u.
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..52 {
        let s = (lo + hi) / 2.0;
        if at(x1, x2, s) < u { lo = s } else { hi = s }
    }
    at(y1, y2, hi)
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

    #[test]
    fn beziers_match_css() {
        // CSS's named curves, at points solved apart from this code.
        let (ease, ease_in, ease_in_out) = ([0.25, 0.1, 0.25, 1.0], [0.42, 0.0, 1.0, 1.0], [0.42, 0.0, 0.58, 1.0]);
        for (z, u, want) in [(ease, 0.5, 0.802403), (ease_in, 0.5, 0.315357), (ease_in_out, 0.25, 0.129162)] {
            assert!((bezier(z, u) - want).abs() < 1e-5, "{z:?} at {u}: {}", bezier(z, u));
            assert!((bezier(z, 1.0) - 1.0).abs() < 1e-12);
        }
        assert!(bezier([0.34, 1.56, 0.64, 1.0], 0.6) > 1.0, "y may overshoot");
    }
}

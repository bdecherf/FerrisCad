//! Lining a model up with a part: the rigid transform that brings the pads the model was made
//! for onto the part's pads. It works whatever the provider, and absorbs differences of origin
//! and rotation between a library footprint and the one in the project.

use super::Model;
use std::collections::BTreeMap;

/// Where a model sits in the part's footprint frame.
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    cos: f32,
    sin: f32,
    shift: (f32, f32),
    /// The part is on the back of the board.
    pub back: bool,
    /// Largest remaining pad distance (mm).
    pub error: f32,
}

impl Placement {
    const IDENTITY: Placement = Placement { cos: 1.0, sin: 0.0, shift: (0.0, 0.0), back: false, error: 0.0 };

    /// A model point (x, y) in the footprint frame.
    pub fn apply(&self, q: (f32, f32)) -> (f32, f32) {
        let y = if self.back { -q.1 } else { q.1 };
        (q.0 * self.cos - y * self.sin + self.shift.0, q.0 * self.sin + y * self.cos + self.shift.1)
    }
}

/// A pad of the part, in its footprint frame.
pub struct PartPad {
    pub number: String,
    pub pos: (f32, f32),
    /// Surface-mount pad on the back copper.
    pub back_smd: bool,
}

/// One point per pad number (pads sharing a number are averaged).
fn by_number<'a>(pads: impl Iterator<Item = (&'a str, (f32, f32))>) -> BTreeMap<&'a str, (f32, f32)> {
    let mut sum: BTreeMap<&str, (f32, f32, f32)> = BTreeMap::new();
    for (n, q) in pads {
        let e = sum.entry(n).or_default();
        *e = (e.0 + q.0, e.1 + q.1, e.2 + 1.0);
    }
    sum.into_iter().map(|(n, (x, y, k))| (n, (x / k, y / k))).collect()
}

fn mean(v: &[((f32, f32), (f32, f32))], side: impl Fn(&((f32, f32), (f32, f32))) -> (f32, f32)) -> (f32, f32) {
    let s = v.iter().map(side).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
    (s.0 / v.len() as f32, s.1 / v.len() as f32)
}

/// Best placement of the model on these pads, or `None` if they don't match.
pub fn fit(model: &Model, pads: &[PartPad]) -> Option<Placement> {
    let back = !pads.is_empty() && pads.iter().all(|p| p.back_smd);
    if model.pads.is_empty() {
        return Some(Placement { back, ..Placement::IDENTITY });
    }
    let from = by_number(model.pads.iter().map(|p| (p.number.as_str(), p.pos)));
    let to = by_number(pads.iter().map(|p| (p.number.as_str(), p.pos)));
    // Through-hole parts on the back can't be told apart by their pads: the top side is tried
    // first, and the back only if the top doesn't match.
    let sides: &[bool] = if back { &[true] } else { &[false, true] };
    sides
        .iter()
        .filter_map(|&back| {
            let pairs: Vec<_> = from
                .iter()
                .filter_map(|(n, &a)| Some(((a.0, if back { -a.1 } else { a.1 }), *to.get(n)?)))
                .collect();
            if pairs.is_empty() {
                return None;
            }
            let (ca, cb) = (mean(&pairs, |p| p.0), mean(&pairs, |p| p.1));
            let (dot, cross) = pairs.iter().fold((0.0f32, 0.0f32), |s, (a, b)| {
                let (a, b) = ((a.0 - ca.0, a.1 - ca.1), (b.0 - cb.0, b.1 - cb.1));
                (s.0 + a.0 * b.0 + a.1 * b.1, s.1 + a.0 * b.1 - a.1 * b.0)
            });
            let (sin, cos) = if dot.abs() + cross.abs() < 1e-6 { (0.0, 1.0) } else { cross.atan2(dot).sin_cos() };
            let shift = (cb.0 - (ca.0 * cos - ca.1 * sin), cb.1 - (ca.0 * sin + ca.1 * cos));
            let error = pairs.iter().fold(0.0f32, |m, (a, b)| {
                m.max((a.0 * cos - a.1 * sin + shift.0 - b.0).hypot(a.0 * sin + a.1 * cos + shift.1 - b.1))
            });
            Some(Placement { cos, sin, shift, back, error })
        })
        .find(|p| p.error <= model.tolerance)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models3d::RefPad;

    /// Three pads in an L: no rotation or mirror leaves them unchanged.
    const PADS: [(&str, f32, f32); 3] = [("1", 0.0, 0.0), ("2", 3.0, 0.0), ("3", 3.0, 1.0)];

    fn model() -> Model {
        let pads = PADS.iter().map(|p| RefPad { number: p.0.into(), pos: (p.1, p.2) }).collect();
        Model { vertices: vec![], pads, tolerance: 0.1, file: None }
    }

    fn part(angle: f32, mirror: bool, back_smd: bool) -> Vec<PartPad> {
        let (s, c) = angle.to_radians().sin_cos();
        PADS.iter()
            .map(|&(n, x, y)| {
                let y = if mirror { -y } else { y };
                PartPad { number: n.into(), pos: (x * c - y * s + 5.0, x * s + y * c - 2.0), back_smd }
            })
            .collect()
    }

    #[test]
    fn finds_rotation_shift_and_side() {
        for angle in [0.0, 45.0, 90.0, 180.0, 270.0] {
            // Front, surface-mount on the back, through-hole on the back.
            for (mirror, smd) in [(false, false), (true, true), (true, false)] {
                let pads = part(angle, mirror, smd);
                let at = fit(&model(), &pads).unwrap();
                assert_eq!(at.back, mirror, "angle {}", angle);
                for (p, q) in PADS.iter().zip(&pads) {
                    let r = at.apply((p.1, p.2));
                    assert!((r.0 - q.pos.0).hypot(r.1 - q.pos.1) < 1e-3, "angle {} mirror {}", angle, mirror);
                }
            }
        }
    }

    #[test]
    fn rejects_other_pads() {
        let mut pads = part(0.0, false, false);
        pads[2].pos.0 += 2.0;
        assert!(fit(&model(), &pads).is_none());
        pads.iter_mut().for_each(|p| p.number.push('x'));
        assert!(fit(&model(), &pads).is_none());
    }
}

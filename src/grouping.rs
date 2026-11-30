//! Groups: parts, annotations and board texts that are selected, moved and turned together.
//! Each of them stores its group in its `group_id` (0 = none), so groups are saved with the
//! project; a part's group applies to both the schematic and the board.

use crate::app::{App, Sel};
use crate::model::*;
use std::collections::{HashMap, HashSet};

/// Items connected to one another, as clusters: `touch(i, j)` says whether two items join.
fn clusters(n: usize, touch: impl Fn(usize, usize) -> bool) -> Vec<Vec<usize>> {
    let mut seen = vec![false; n];
    let mut out = vec![];
    for first in 0..n {
        if seen[first] {
            continue;
        }
        seen[first] = true;
        let mut c = vec![first];
        let mut k = 0;
        while k < c.len() {
            for j in 0..n {
                if !seen[j] && touch(c[k], j) {
                    seen[j] = true;
                    c.push(j);
                }
            }
            k += 1;
        }
        out.push(c);
    }
    out
}

impl Project {
    /// The group of a part, annotation or board text (0 = none, or something else).
    pub fn group_of(&self, s: Sel) -> u32 {
        match s {
            Sel::Comp(id) => self.find(id).map_or(0, |i| self.components[i].group_id),
            Sel::Note(i) => self.notes.get(i).map_or(0, |n| n.group_id),
            Sel::Text(i) => self.texts.get(i).map_or(0, |t| t.group_id),
            _ => 0,
        }
    }

    pub fn set_group(&mut self, s: Sel, g: u32) {
        let slot = match s {
            Sel::Comp(id) => self.find(id).map(|i| &mut self.components[i].group_id),
            Sel::Note(i) => self.notes.get_mut(i).map(|n| &mut n.group_id),
            Sel::Text(i) => self.texts.get_mut(i).map(|t| &mut t.group_id),
            _ => None,
        };
        if let Some(slot) = slot {
            *slot = g;
        }
    }

    /// Everything that can belong to a group.
    fn groupable(&self) -> impl Iterator<Item = Sel> + '_ {
        let parts = self.components.iter().map(|c| Sel::Comp(c.id));
        parts.chain((0..self.notes.len()).map(Sel::Note)).chain((0..self.texts.len()).map(Sel::Text))
    }

    /// What moves with `s`: its group, or just itself.
    pub fn group_mates(&self, s: Sel) -> Vec<Sel> {
        match self.group_of(s) {
            0 => vec![s],
            g => self.groupable().filter(|&m| self.group_of(m) == g).collect(),
        }
    }

    pub fn is_grouped(&self, s: Sel) -> bool {
        self.group_of(s) != 0
    }

    pub fn next_group_id(&self) -> u32 {
        self.groupable().map(|s| self.group_of(s)).max().unwrap_or(0) + 1
    }

    /// A group left with a single member (the others were deleted) is no group any more.
    pub fn drop_lone_groups(&mut self) {
        let mut n: HashMap<u32, Vec<Sel>> = HashMap::new();
        for s in self.groupable() {
            n.entry(self.group_of(s)).or_default().push(s);
        }
        for (g, members) in n {
            if g != 0 && members.len() < 2 {
                self.set_group(members[0], 0);
            }
        }
    }
}

impl App {
    /// `items` plus everything grouped with one of them.
    pub fn with_group_mates(&self, items: Vec<Sel>) -> Vec<Sel> {
        let mut v: Vec<Sel> = vec![];
        for s in items {
            if s == Sel::None || v.contains(&s) {
                continue;
            }
            v.push(s);
            for m in self.project.group_mates(s) {
                if !v.contains(&m) {
                    v.push(m);
                }
            }
        }
        v
    }

    /// The selected items that can belong to a group.
    fn selected_members(&self) -> Vec<Sel> {
        self.selection().into_iter().filter(|s| matches!(s, Sel::Comp(_) | Sel::Note(_) | Sel::Text(_))).collect()
    }

    pub fn can_group(&self) -> bool {
        let items = self.selected_members();
        let Some(&first) = items.first() else { return false };
        let mates = self.project.group_mates(first);
        // At least two items that are not all in the same group already.
        items.len() > 1 && items.iter().any(|s| !mates.contains(s))
    }

    pub fn can_ungroup(&self) -> bool {
        self.selection().iter().any(|&s| self.project.is_grouped(s))
    }

    /// Ctrl+G: put the selected parts and texts (and the groups they belong to) in one group.
    pub fn group_selected(&mut self) {
        if !self.can_group() {
            self.status = if self.can_ungroup() { "These are already grouped." } else { "Select at least two parts or texts to group them." }.into();
            return;
        }
        let items = self.with_group_mates(self.selected_members());
        self.checkpoint();
        let g = self.project.next_group_id();
        for &s in &items {
            self.project.set_group(s, g);
        }
        // Wires and tracks are not members: they drop out of the selection.
        self.status = format!("Grouped {} items: they now move together (Ctrl+Shift+G ungroups).", items.len());
        self.set_selection(items);
    }

    /// Ctrl+Shift+G: break up every group that has a selected member.
    pub fn ungroup_selected(&mut self) {
        if !self.can_ungroup() {
            self.status = "Nothing grouped is selected.".into();
            return;
        }
        let items = self.with_group_mates(self.selection());
        self.checkpoint();
        for &s in &items {
            self.project.set_group(s, 0);
        }
        self.set_selection(items);
        self.status = "Ungrouped: the items move separately again.".into();
    }

    /// Bounding box (x0, y0, x1, y1) of each group that has a selected member.
    pub fn selected_group_boxes(&self, board: bool) -> Vec<(f32, f32, f32, f32)> {
        let p = &self.project;
        let shown: HashSet<u32> = self.selection().iter().map(|&s| p.group_of(s)).filter(|&g| g != 0).collect();
        let float = |b: (i32, i32, i32, i32)| (b.0 as f32, b.1 as f32, b.2 as f32, b.3 as f32);
        let items: Vec<(u32, (f32, f32, f32, f32))> = if board {
            let parts = p.components.iter().filter(|c| c.has_fp()).map(|c| (c.group_id, c.pcb_bbox()));
            parts.chain(p.texts.iter().map(|t| (t.group_id, crate::font::bbox(t)))).collect()
        } else {
            let parts = p.components.iter().map(|c| (c.group_id, float(c.sch_bbox())));
            parts.chain(p.notes.iter().map(|n| (n.group_id, float(n.bbox())))).collect()
        };
        let mut boxes: HashMap<u32, (f32, f32, f32, f32)> = HashMap::new();
        for (g, b) in items.into_iter().filter(|(g, _)| shown.contains(g)) {
            let m = boxes.entry(g).or_insert(b);
            *m = (m.0.min(b.0), m.1.min(b.1), m.2.max(b.2), m.3.max(b.3));
        }
        boxes.into_values().collect()
    }

    /// The selection as it moves: group mates included.
    pub fn expand_selection(&mut self) {
        if self.can_ungroup() {
            let sel = self.selection();
            self.set_selection(sel);
        }
    }

    /// Put part `id` at `to` on the board, turned `turns` quarter turns; the rest of its
    /// group and the tracks between them keep their place relative to it.
    pub fn place_with_group(&mut self, id: u32, to: (f32, f32), turns: u8) {
        let Some(ci) = self.project.find(id) else { return };
        let from = self.project.components[ci].pcb_pos;
        let sel = self.project.group_mates(Sel::Comp(id));
        let ids: HashSet<u32> = sel.iter().filter_map(|s| if let Sel::Comp(i) = s { Some(*i) } else { None }).collect();
        let internal = self.internal_wiring(&sel, true);
        let mv = |q: (f32, f32)| {
            let mut d = (q.0 - from.0, q.1 - from.1);
            for _ in 0..turns {
                d = (-d.1, d.0);
            }
            (to.0 + d.0, to.1 + d.1)
        };
        for c in self.project.components.iter_mut().filter(|c| ids.contains(&c.id)) {
            c.pcb_pos = mv(c.pcb_pos);
            c.pcb_rot = (c.pcb_rot + turns) % 4;
        }
        let texts = sel.into_iter().filter(|s| matches!(s, Sel::Text(_)));
        for s in internal.into_iter().chain(texts) {
            match s {
                Sel::Text(i) => {
                    let t = &mut self.project.texts[i];
                    (t.pos, t.rot) = (mv(t.pos), (t.rot + turns) % 4);
                }
                Sel::Track(i) => {
                    let t = &mut self.project.tracks[i];
                    (t.a, t.b) = (mv(t.a), mv(t.b));
                }
                Sel::Via(i) => self.project.vias[i].pos = mv(self.project.vias[i].pos),
                _ => {}
            }
        }
    }

    /// Wiring that belongs to the moving groups only (it reaches their pins and no other
    /// part's), so it keeps its shape instead of stretching. `board` picks tracks and vias
    /// rather than schematic wires.
    pub fn internal_wiring(&self, sel: &[Sel], board: bool) -> Vec<Sel> {
        let moving: HashSet<u32> = sel.iter().filter_map(|s| if let Sel::Comp(id) = s { Some(*id) } else { None }).collect();
        let grouped: HashSet<u32> = moving.iter().copied().filter(|&id| self.project.is_grouped(Sel::Comp(id))).collect();
        if grouped.is_empty() {
            return vec![];
        }
        let p = &self.project;
        let mut out = vec![];
        if board {
            let nt = p.tracks.len();
            let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
            // Tracks first, then vias.
            let ends = |i: usize| if i < nt { vec![p.tracks[i].a, p.tracks[i].b] } else { vec![p.vias[i - nt].pos] };
            let touch = |i: usize, j: usize| {
                let same_layer = i >= nt || j >= nt || p.tracks[i].layer == p.tracks[j].layer;
                same_layer && ends(i).iter().any(|&a| ends(j).iter().any(|&b| near(a, b)))
            };
            for cl in clusters(nt + p.vias.len(), touch) {
                let (mut mine, mut other) = (false, false);
                for pad in &self.conn.pads {
                    let Some(c) = p.components.get(pad.ci) else { continue };
                    let reached = cl.iter().any(|&i| (i >= nt || pad.on(p.tracks[i].layer)) && ends(i).iter().any(|&q| pad.contains(q)));
                    if reached {
                        mine |= grouped.contains(&c.id);
                        other |= !moving.contains(&c.id);
                    }
                }
                if mine && !other {
                    out.extend(cl.iter().map(|&i| if i < nt { Sel::Track(i) } else { Sel::Via(i - nt) }));
                }
            }
        } else {
            let w = &p.wires;
            let touch = |i: usize, j: usize| {
                let (a, b) = (&w[i], &w[j]);
                on_segment(a.a, b.a, b.b) || on_segment(a.b, b.a, b.b) || on_segment(b.a, a.a, a.b) || on_segment(b.b, a.a, a.b)
            };
            for cl in clusters(w.len(), touch) {
                let (mut mine, mut other) = (false, false);
                for c in &p.components {
                    let reached = c.info().pins.iter().any(|pd| {
                        let q = c.pin_pos(pd);
                        cl.iter().any(|&i| on_segment(q, w[i].a, w[i].b))
                    });
                    if reached {
                        mine |= grouped.contains(&c.id);
                        other |= !moving.contains(&c.id);
                    }
                }
                if mine && !other {
                    out.extend(p.labels.iter().enumerate().filter(|(_, l)| cl.iter().any(|&i| on_segment(l.pos, w[i].a, w[i].b))).map(|(i, _)| Sel::Label(i)));
                    out.extend(cl.into_iter().map(Sel::Wire));
                }
            }
        }
        out.retain(|s| !sel.contains(s));
        out
    }
}

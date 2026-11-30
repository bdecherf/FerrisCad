//! Find a part by its reference (Ctrl+F): it is selected and brought to the centre of the view.

use crate::app::{App, Mode, Sel};
use crate::model::natural_key;
use eframe::egui::{self, Align2, Color32, Key, RichText, Vec2};

/// Zoom used at least when jumping to a part, so that it can be seen (board: pixels per mm).
const MIN_PCB_ZOOM: f32 = 18.0;
const MIN_SCH_ZOOM: f32 = 2.0;
const SHOWN: usize = 12;

#[derive(Default)]
pub struct FindState {
    pub open: bool,
    pub query: String,
    /// Put the cursor in the search field on the next frame.
    pub focus: bool,
}

impl App {
    pub fn open_find(&mut self) {
        // The 3D view has no selection: search the board.
        if self.mode == Mode::View3D {
            self.mode = Mode::Pcb;
        }
        self.find.open = true;
        self.find.focus = true;
    }

    /// Parts matching the text: the exact reference first, then references starting with it,
    /// then parts whose value contains it. On the board, only parts that have a footprint.
    pub fn find_matches(&self, query: &str) -> Vec<u32> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return vec![];
        }
        let board = self.mode != Mode::Schematic;
        let mut v: Vec<_> = self
            .project
            .components
            .iter()
            .filter(|c| !c.kind.is_power() && (!board || c.has_fp()))
            .filter_map(|c| {
                let r = c.reference.to_lowercase();
                let rank = if r == q {
                    0
                } else if r.starts_with(&q) {
                    1
                } else if c.value.to_lowercase().contains(&q) {
                    2
                } else {
                    return None;
                };
                Some((rank, natural_key(&c.reference), c.id))
            })
            .collect();
        v.sort();
        v.into_iter().map(|x| x.2).collect()
    }

    /// Select the part alone and centre the current view on it.
    pub fn go_to_part(&mut self, id: u32) {
        let Some(ci) = self.project.find(id) else { return };
        if self.mode == Mode::View3D {
            self.mode = Mode::Pcb;
        }
        let mode = self.mode;
        // A view never shown yet is fitted on its first frame, which would undo the centring.
        let rect = self.canvas_rect;
        let fit = if mode == Mode::Pcb { &mut self.fit_pcb } else { &mut self.fit_sch };
        if std::mem::take(fit) {
            self.fit_view(mode, rect);
        }
        let c = &self.project.components[ci];
        let (center, view, min_zoom) = if mode == Mode::Pcb {
            let b = c.pcb_bbox();
            (Vec2::new(b.0 + b.2, b.1 + b.3) / 2.0, &mut self.pcb_view, MIN_PCB_ZOOM)
        } else {
            let b = c.sch_bbox();
            (Vec2::new((b.0 + b.2) as f32, (b.1 + b.3) as f32) / 2.0, &mut self.sch_view, MIN_SCH_ZOOM)
        };
        view.zoom = view.zoom.max(min_zoom);
        view.offset = rect.size() / 2.0 - center * view.zoom;
        self.status = format!("{} · {}", c.reference, c.value);
        self.group.clear();
        self.highlight_net = None;
        self.sel = Sel::Comp(id);
    }

    pub fn find_window(&mut self, ctx: &egui::Context) {
        if !self.find.open {
            return;
        }
        let mut open = true;
        let mut chosen = None;
        let top = self.canvas_rect.center_top() + Vec2::new(0.0, 12.0);
        egui::Window::new("Find a part").open(&mut open).collapsible(false).resizable(false).pivot(Align2::CENTER_TOP).fixed_pos(top).show(ctx, |ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut self.find.query).hint_text("Reference (C25) or value").desired_width(260.0));
            if std::mem::take(&mut self.find.focus) {
                r.request_focus();
                // Select the previous search, so that typing replaces it.
                let mut state = egui::TextEdit::load_state(ui.ctx(), r.id).unwrap_or_default();
                let end = egui::text::CCursor::new(self.find.query.chars().count());
                state.cursor.set_char_range(Some(egui::text::CCursorRange::two(egui::text::CCursor::new(0), end)));
                state.store(ui.ctx(), r.id);
            }
            let found = self.find_matches(&self.find.query);
            if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                chosen = found.first().copied();
                if chosen.is_none() {
                    r.request_focus();
                }
            }
            for &id in found.iter().take(SHOWN) {
                let Some(ci) = self.project.find(id) else { continue };
                let c = &self.project.components[ci];
                if ui.selectable_label(false, format!("{}   {}", c.reference, c.value)).clicked() {
                    chosen = Some(id);
                }
            }
            let note = if found.len() > SHOWN {
                format!("{} more: keep typing.", found.len() - SHOWN)
            } else if found.is_empty() && !self.find.query.trim().is_empty() {
                "No such part here.".into()
            } else {
                "Enter goes to the first one · Esc closes".into()
            };
            ui.label(RichText::new(note).small().color(Color32::GRAY));
        });
        if let Some(id) = chosen {
            self.go_to_part(id);
        }
        self.find.open = open && chosen.is_none() && !ctx.input(|i| i.key_pressed(Key::Escape));
    }
}

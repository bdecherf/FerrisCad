//! The user's own 3D models: the `3dmodels` folder of the project, and how each file sits on its
//! parts. The models themselves are found by `models3d::providers::local`.

use crate::app::App;
use crate::model::*;
use crate::models3d::{self, providers::FOLDER, State};
use eframe::egui::{self, Color32, RichText};

fn small(t: impl Into<String>) -> egui::Label {
    egui::Label::new(RichText::new(t).small().color(Color32::GRAY)).wrap()
}

impl App {
    /// Folder for the user's models, next to the project file.
    fn models_folder(&self) -> Option<std::path::PathBuf> {
        self.spice_project_dir().map(|d| d.join(FOLDER))
    }

    /// In the 3D panel: where to put models, and a button to read them again.
    pub fn models_folder_ui(&mut self, ui: &mut egui::Ui) {
        match self.models_folder() {
            Some(d) => {
                ui.add(small(format!("Your own models (.wrl): {}", d.display())));
                ui.horizontal(|ui| {
                    if !d.is_dir() && ui.small_button("Create folder").clicked() {
                        if let Err(e) = std::fs::create_dir_all(&d) {
                            self.status = format!("Couldn't create {}: {}", d.display(), e);
                        }
                    }
                    if ui.small_button("Reload models").on_hover_text("Read the folder again after adding or changing a file").clicked() {
                        self.models3d.reload();
                    }
                });
            }
            None => {
                ui.add(small("Save the project to use your own models: they go in a 3dmodels folder next to it."));
            }
        }
    }

    /// In a part's properties: where its model comes from, and for the user's files how the
    /// model sits on the part.
    pub fn model3d_properties(&mut self, ui: &mut egui::Ui, id: u32) {
        let Some(ci) = self.project.find(id) else { return };
        let c = self.project.components[ci].clone();
        if !c.has_fp() {
            return;
        }
        egui::CollapsingHeader::new("3D model").id_salt("model3d").show(ui, |ui| {
            // Answers are only collected here and in the 3D view.
            self.models3d.poll();
            let dir = self.spice_project_dir();
            let query = models3d::Query::of(&c, dir.clone());
            let ctx = ui.ctx().clone();
            let state = self.models3d.get(&query, || {
                let ctx = ctx.clone();
                Box::new(move || ctx.request_repaint())
            });
            let wanted: Vec<String> = [query.lcsc.clone(), query.footprint.rsplit(':').next().unwrap_or("").to_string()]
                .into_iter()
                .filter(|n| !n.is_empty())
                .map(|n| format!("{}.wrl", n))
                .collect();
            let model = match &state {
                State::Loading => {
                    ui.add(small("Looking for a model…"));
                    return;
                }
                State::Failed(e) => {
                    ui.add(small(format!("Couldn't load the model. {}", e)));
                    None
                }
                State::Missing => {
                    ui.add(small("No model: the 3D view draws a simple shape."));
                    None
                }
                State::Ready { model, provider } => {
                    ui.add(small(format!("From {}.", provider)));
                    Some(model.clone())
                }
            };
            if model.as_ref().map_or(true, |m| m.file.is_none()) {
                let folder = self.models_folder().map_or("the 3dmodels folder next to the project".to_string(), |d| d.display().to_string());
                ui.add(small(format!("To use your own model, put a .wrl file named {} in {}.", wanted.join(" or "), folder)));
                self.models_folder_ui(ui);
                return;
            }
            let model = model.expect("checked above");
            let file = model.file.clone().unwrap_or_default();
            ui.add(small(format!("The settings below belong to {} and apply to every part that uses it.", file)));
            let mut adj = self.project.model_adjust.get(&file).cloned().unwrap_or_default();
            let before = adj.clone();
            let mut started = false;
            egui::Grid::new("model3d_adjust").num_columns(4).show(ui, |ui| {
                for (row, label, unit, speed, range) in [(0, "Move", "mm", 0.05, -200.0..=200.0), (1, "Turn", "°", 1.0, -360.0..=360.0)] {
                    ui.label(label);
                    for axis in 0..3 {
                        let v = if row == 0 { &mut adj.offset[axis] } else { &mut adj.turn[axis] };
                        let r = ui.add(egui::DragValue::new(v).speed(speed).range(range.clone()).max_decimals(2).suffix(format!(" {}", unit)).prefix(["x ", "y ", "z "][axis]));
                        started |= r.drag_started() || r.gained_focus();
                    }
                    ui.end_row();
                }
            });
            ui.horizontal(|ui| {
                ui.label("Size");
                let r = ui.add(egui::DragValue::new(&mut adj.size).speed(0.01).range(0.001..=1000.0).max_decimals(4).prefix("× "));
                started |= r.drag_started() || r.gained_focus();
                if ui.small_button("KiCad units").on_hover_text("The file is drawn in units of 0.1 inch, as KiCad's models are (× 1)").clicked() {
                    adj.size = 1.0;
                    started = true;
                }
                if ui.small_button("Millimetres").on_hover_text("The file is drawn in millimetres (× 0.3937)").clicked() {
                    adj.size = 1.0 / 2.54;
                    started = true;
                }
            });
            // A hint when the model dwarfs its pads, the usual sign of a file drawn in millimetres.
            let pads = crate::view3d::part_pads(&c);
            let (lo, hi) = pads.iter().fold(((f32::MAX, f32::MAX), (f32::MIN, f32::MIN)), |m, p| {
                ((m.0 .0.min(p.pos.0), m.0 .1.min(p.pos.1)), (m.1 .0.max(p.pos.0), m.1 .1.max(p.pos.1)))
            });
            let span = (hi.0 - lo.0).max(hi.1 - lo.1);
            if pads.len() >= 2 && span > 0.5 {
                let (mut x0, mut x1, mut y0, mut y1) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
                for v in &model.vertices {
                    let q = ModelAdjust { offset: [0.0; 3], ..adj.clone() }.apply(v.pos);
                    (x0, x1, y0, y1) = (x0.min(q[0]), x1.max(q[0]), y0.min(q[1]), y1.max(q[1]));
                }
                let size = (x1 - x0).max(y1 - y0);
                if size > 3.5 * span {
                    ui.add(small(format!(
                        "The model is {:.1} mm wide and the pads span {:.1} mm. If the file is in millimetres, click Millimetres.",
                        size, span
                    )));
                }
            }
            ui.horizontal(|ui| {
                // The model after its size and turn, to measure what to move.
                let moved = |a: &ModelAdjust| {
                    let a = ModelAdjust { offset: [0.0; 3], ..a.clone() };
                    let mut b = ([f32::MAX; 3], [f32::MIN; 3]);
                    for v in &model.vertices {
                        let p = a.apply(v.pos);
                        for k in 0..3 {
                            b.0[k] = b.0[k].min(p[k]);
                            b.1[k] = b.1[k].max(p[k]);
                        }
                    }
                    b
                };
                if ui.small_button("Center on pads").clicked() {
                    let pads = crate::view3d::part_pads(&c);
                    if !pads.is_empty() {
                        let n = pads.len() as f32;
                        let mid = pads.iter().fold((0.0, 0.0), |m, p| (m.0 + p.pos.0 / n, m.1 + p.pos.1 / n));
                        let b = moved(&adj);
                        adj.offset[0] = mid.0 - (b.0[0] + b.1[0]) / 2.0;
                        adj.offset[1] = mid.1 - (b.0[1] + b.1[1]) / 2.0;
                        started = true;
                    }
                }
                if ui.small_button("Put on the board").on_hover_text("Lower or raise the model until its lowest point is on the board").clicked() {
                    adj.offset[2] = -moved(&adj).0[2];
                    started = true;
                }
                if ui.small_button("Reset").clicked() {
                    adj = ModelAdjust::default();
                    started = true;
                }
            });
            // One undo step per drag, taken when it starts (before the first change).
            if started {
                self.checkpoint();
            }
            if adj != before {
                if adj == ModelAdjust::default() {
                    self.project.model_adjust.remove(&file);
                } else {
                    self.project.model_adjust.insert(file, adj);
                }
                self.dirty = true;
            }
        });
    }
}

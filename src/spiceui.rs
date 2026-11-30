//! The SPICE part of the interface: a part's simulation model, and the simulation window
//! with its results and graphs.

use crate::app::{App, Role};
use crate::checks::{Issue, Severity};
use crate::model::*;
use crate::spice::{self, Analysis, Deck, Library, ModelKind, Output, Places, Settings};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, RichText, Stroke, Vec2};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

const COLORS: [(u8, u8, u8); 8] = [(30, 90, 200), (210, 70, 40), (30, 140, 70), (150, 60, 180), (200, 130, 0), (0, 140, 160), (180, 40, 110), (100, 100, 110)];

/// A finished (or failed) run.
pub struct Run {
    /// State of the circuit it was made from.
    pub signature: u64,
    pub deck: Deck,
    pub result: Result<Output, String>,
}

pub struct SpiceState {
    pub open: bool,
    pub transient: bool,
    pub stop: String,
    pub step: String,
    pub power_off: bool,
    pub job: Option<(u64, Deck, Receiver<Result<Output, String>>)>,
    pub run: Option<Run>,
    /// Why the last attempt couldn't even start.
    pub error: String,
    /// The circuit changed since the run.
    pub stale: bool,
    /// Nets drawn on the graph.
    pub plotted: HashSet<String>,
    pub settings: Settings,
    /// The last model file read, for the properties panel.
    cache: Option<(PathBuf, Option<std::time::SystemTime>, Result<Library, String>)>,
    /// A "choose a model file" dialog: (part, answer).
    pick: Option<(u32, Receiver<Option<PathBuf>>)>,
    found: Option<(u32, Vec<(PathBuf, String)>)>,
}

impl Default for SpiceState {
    fn default() -> Self {
        SpiceState {
            open: false,
            transient: false,
            stop: "10m".into(),
            step: "10u".into(),
            power_off: true,
            job: None,
            run: None,
            error: String::new(),
            stale: false,
            plotted: HashSet::new(),
            settings: Settings::load(),
            cache: None,
            pick: None,
            found: None,
        }
    }
}

impl App {
    /// The folder that relative model paths start from.
    pub fn spice_project_dir(&self) -> Option<PathBuf> {
        let from = self.source.as_deref().filter(|s| !s.is_empty()).or(Some(self.path.as_str()).filter(|s| !s.is_empty()));
        match from {
            Some(s) => {
                let p = Path::new(s);
                if p.is_dir() {
                    Some(p.to_path_buf())
                } else {
                    p.parent().map(|d| d.to_path_buf()).filter(|d| !d.as_os_str().is_empty()).or_else(|| Some(PathBuf::from(".")))
                }
            }
            None => self.project_dir.clone(),
        }
    }

    pub fn spice_places(&self) -> Places {
        Places::new(self.spice_project_dir(), &self.spice.settings)
    }

    /// Start a simulation in the background.
    pub fn spice_start(&mut self) {
        if self.spice.job.is_some() {
            return;
        }
        if self.analysis_dirty {
            self.analyze();
            self.analysis_dirty = false;
        }
        self.spice.error.clear();
        self.spice.run = None;
        let analysis = if self.spice.transient {
            match (parse_si(&self.spice.stop), parse_si(&self.spice.step)) {
                (Some(stop), Some(step)) => Analysis::Tran { stop, step, power_off: self.spice.power_off },
                _ => {
                    self.spice.error = "Can't read the duration or the step (examples: 10m, 5u, 2).".into();
                    return;
                }
            }
        } else {
            Analysis::Op
        };
        let Some(exe) = spice::find_ngspice(&self.spice.settings) else {
            self.spice.error = "ngspice isn't installed (on Ubuntu: sudo apt install ngspice), or set its path under Settings below.".into();
            return;
        };
        let deck = match spice::build(&self.project, &self.nl, &self.spice_places(), analysis) {
            Ok(d) => d,
            Err(e) => {
                self.spice.error = e;
                return;
            }
        };
        let signature = spice::signature(&self.project, &self.nl);
        let names: Vec<String> = self.nl.nets.iter().map(|n| n.name.clone()).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        let (d, ctx) = (deck.clone(), self.ctx_handle());
        std::thread::spawn(move || {
            let _ = tx.send(spice::run(&exe, &d, analysis, &names));
            ctx.request_repaint();
        });
        self.spice.job = Some((signature, deck, rx));
    }

    pub fn poll_spice(&mut self) {
        if let Some((id, rx)) = &self.spice.pick {
            match rx.try_recv() {
                Ok(Some(path)) => {
                    let id = *id;
                    self.spice.pick = None;
                    let path = crate::filedlg::host_path(&path);
                    self.set_model_file(id, &path);
                }
                Ok(None) | Err(TryRecvError::Disconnected) => self.spice.pick = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let Some((_, _, rx)) = &self.spice.job else { return };
        let result = match rx.try_recv() {
            Ok(r) => r,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("The simulation stopped unexpectedly.".into()),
        };
        let Some((signature, deck, _)) = self.spice.job.take() else { return };
        self.status = match &result {
            Ok(_) => "SPICE simulation finished.".into(),
            Err(_) => "SPICE simulation failed: see Simulate.".into(),
        };
        if let Ok(o) = &result {
            // Show a few interesting nets on the graph the first time.
            if matches!(o.analysis, Analysis::Tran { .. }) && !self.nl.nets.iter().any(|n| self.spice.plotted.contains(&n.name)) {
                self.spice.plotted = self
                    .nl
                    .nets
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| o.net_v.get(*i).and_then(|v| v.as_ref()).map_or(false, |v| v.iter().any(|x| x.abs() > 1e-3)))
                    .take(4)
                    .map(|(_, n)| n.name.clone())
                    .collect();
            }
        }
        self.spice.run = Some(Run { signature, deck, result });
        self.analysis_dirty = true;
    }

    /// After the built-in analysis: show SPICE voltages while they match the circuit.
    pub fn spice_apply(&mut self) {
        let Some(run) = &self.spice.run else { return };
        self.spice.stale = run.signature != spice::signature(&self.project, &self.nl);
        if self.spice.stale {
            return;
        }
        if let Ok(o) = &run.result {
            if o.analysis == Analysis::Op {
                self.sim.net_v = o.net_v.iter().map(|v| v.as_ref().and_then(|v| v.first().copied())).collect();
                self.sim.ok = true;
                self.sim.message = "DC operating point from ngspice.".into();
                // The built-in notes and warnings would contradict these voltages.
                self.sim.notes.clear();
                self.sim.issues.clear();
            }
        }
    }

    /// Whether the voltages on screen come from ngspice.
    pub fn spice_shown(&self) -> bool {
        !self.spice.stale && self.spice.run.as_ref().map_or(false, |r| matches!(&r.result, Ok(o) if o.analysis == Analysis::Op))
    }

    pub fn spice_issues(&self) -> Vec<Issue> {
        let mut v = vec![];
        let Some(run) = self.spice.run.as_ref().filter(|_| !self.spice.stale) else { return v };
        if let Err(e) = &run.result {
            let short = e.lines().take(2).collect::<Vec<_>>().join(" ");
            v.push(Issue::new(Severity::Error, "SPICE", short));
        }
        for (id, why) in &run.deck.missing {
            if let Some(ci) = self.project.find(*id) {
                let c = &self.project.components[ci];
                v.push(
                    Issue::new(Severity::Warning, "SPICE", format!("{} was left out of the simulation: {}. The results ignore it.", c.reference, why))
                        .comp(*id)
                        .at_sch(c.pos),
                );
            }
        }
        v
    }

    /// The last results, for the AI assistant.
    pub fn spice_report(&self) -> String {
        let Some(run) = self.spice.run.as_ref().filter(|_| !self.spice.stale) else { return String::new() };
        let mut s = String::from("\nNGSPICE SIMULATION (last run, matches the current circuit):\n");
        match &run.result {
            Err(e) => s.push_str(&format!("FAILED:\n{}\n", e)),
            Ok(o) => {
                match o.analysis {
                    Analysis::Op => s.push_str("DC operating point.\n"),
                    Analysis::Tran { stop, step, power_off } => s.push_str(&format!(
                        "Transient, {} with step {}{}. Per net: first, min, max, last.\n",
                        fmt_si(stop, "s"),
                        fmt_si(step, "s"),
                        if power_off { ", starting powered off" } else { "" }
                    )),
                }
                for (i, v) in o.net_v.iter().enumerate() {
                    let (Some(v), Some(n)) = (v.as_ref().filter(|v| !v.is_empty()), self.nl.nets.get(i)) else { continue };
                    if o.analysis == Analysis::Op {
                        s.push_str(&format!("- {}: {}\n", n.name, fmt_si(v[0], "V")));
                    } else {
                        let (lo, hi) = range(v.iter().copied());
                        s.push_str(&format!(
                            "- {}: {}, {}, {}, {}\n",
                            n.name,
                            fmt_si(v[0], "V"),
                            fmt_si(lo, "V"),
                            fmt_si(hi, "V"),
                            fmt_si(v[v.len() - 1], "V")
                        ));
                    }
                }
            }
        }
        for (id, why) in &run.deck.missing {
            if let Some(ci) = self.project.find(*id) {
                s.push_str(&format!("- LEFT OUT: {} ({})\n", self.project.components[ci].reference, why));
            }
        }
        for n in &run.deck.notes {
            s.push_str(&format!("- assumption: {}\n", n));
        }
        s
    }

    // ------------------------------------------------------------ a part's model

    fn library(&mut self, path: &Path) -> Result<Library, String> {
        let stamp = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        match &self.spice.cache {
            Some((p, s, lib)) if p == path && *s == stamp => lib.clone(),
            _ => {
                let lib = spice::load_library(path);
                self.spice.cache = Some((path.to_path_buf(), stamp, lib.clone()));
                lib
            }
        }
    }

    fn set_model(&mut self, id: u32, model: Option<SimModel>) {
        self.checkpoint();
        if let Some(ci) = self.project.find(id) {
            self.project.components[ci].sim = model.map(Box::new);
        }
    }

    /// Point a part at a model file; the model and pins are guessed where that is unambiguous.
    pub fn set_model_file(&mut self, id: u32, path: &Path) {
        // Inside the project folder: store a relative path, so the project can be moved.
        let library = self
            .spice_project_dir()
            .and_then(|d| path.strip_prefix(&d).ok().map(|p| p.to_string_lossy().to_string()))
            .unwrap_or_else(|| path.to_string_lossy().to_string());
        let value = self.project.find(id).map(|ci| self.project.components[ci].value.clone()).unwrap_or_default();
        let name = match self.library(path) {
            Ok(lib) => lib
                .models
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(value.trim()))
                .or_else(|| lib.models.first().filter(|_| lib.models.len() == 1))
                .map(|m| m.name.clone())
                .unwrap_or_default(),
            Err(e) => {
                self.status = e;
                String::new()
            }
        };
        self.set_model(id, Some(SimModel { library, name, pins: String::new() }));
    }

    pub fn model_properties(&mut self, ui: &mut egui::Ui, id: u32) {
        let Some(ci) = self.project.find(id) else { return };
        let c = self.project.components[ci].clone();
        if c.kind.is_power() || c.info().pins.is_empty() {
            return;
        }
        let has_default = !matches!(c.kind, Kind::Generic);
        let title = match &c.sim {
            Some(s) if !s.name.is_empty() => format!("Simulation model: {}", s.name),
            Some(_) => "Simulation model: incomplete".into(),
            None if has_default => "Simulation model: built-in".into(),
            None => "Simulation model: none".into(),
        };
        egui::CollapsingHeader::new(title).id_salt("sim_model").show(ui, |ui| {
            let mut sm = c.sim.as_deref().cloned().unwrap_or_default();
            if c.sim.is_none() {
                ui.label(
                    RichText::new(if has_default { "A generic model is used by SPICE." } else { "SPICE leaves this part out until it has a model." })
                        .small()
                        .color(Color32::GRAY),
                );
            }
            ui.horizontal(|ui| {
                if ui.button("Choose file…").clicked() && self.spice.pick.is_none() {
                    let (tx, rx) = std::sync::mpsc::channel();
                    let dir = self.spice_project_dir();
                    let ctx = self.ctx_handle();
                    std::thread::spawn(move || {
                        let mut d = rfd::FileDialog::new()
                            .set_title("Choose a SPICE model file")
                            .add_filter("SPICE models", &["lib", "mod", "sub", "cir", "spice", "sp", "mdl", "LIB", "MOD", "SUB"])
                            .add_filter("All files", &["*"]);
                        if let Some(dir) = dir {
                            d = d.set_directory(dir);
                        }
                        let _ = tx.send(d.pick_file());
                        ctx.request_repaint();
                    });
                    self.spice.pick = Some((id, rx));
                }
                if ui.button("Find by name").on_hover_text("Search your model folders for a model named like the part's value").clicked() {
                    let hits = self.spice_places().search(&c.value);
                    self.spice.found = Some((id, hits));
                }
                if c.sim.is_some() && ui.button("Remove").clicked() {
                    self.set_model(id, None);
                }
            });
            if let Some((fid, hits)) = self.spice.found.clone() {
                if fid == id {
                    if hits.is_empty() {
                        ui.label(RichText::new(format!("No model called \"{}\" in your folders.", c.value)).small());
                    }
                    for (path, name) in hits.iter().take(8) {
                        let file = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        if ui.button(format!("Use {} from {}", name, file)).on_hover_text(path.display().to_string()).clicked() {
                            self.set_model_file(id, path);
                            if let Some(s) = self.project.find(id).and_then(|ci| self.project.components[ci].sim.as_mut()) {
                                s.name = name.clone();
                            }
                            self.spice.found = None;
                        }
                    }
                }
            }
            ui.horizontal(|ui| {
                ui.label("File");
                let r = ui.add(egui::TextEdit::singleline(&mut sm.library).hint_text("spice/part.lib").desired_width(ui.available_width()));
                if r.gained_focus() {
                    self.undo.push(self.project.clone());
                }
                if r.changed() {
                    self.dirty = true;
                    self.analysis_dirty = true;
                    if let Some(ci) = self.project.find(id) {
                        self.project.components[ci].sim = (!sm.library.is_empty()).then(|| Box::new(sm.clone()));
                    }
                }
            });
            if sm.library.trim().is_empty() {
                return;
            }
            let Some(path) = self.spice_places().find(&sm.library) else {
                ui.colored_label(Color32::from_rgb(190, 40, 40), "File not found.");
                return;
            };
            ui.label(RichText::new(path.display().to_string()).small().color(Color32::GRAY));
            let lib = match self.library(&path) {
                Ok(l) => l,
                Err(e) => {
                    ui.colored_label(Color32::from_rgb(190, 40, 40), e);
                    return;
                }
            };
            let mut changed = false;
            ui.horizontal(|ui| {
                ui.label("Model");
                egui::ComboBox::from_id_salt("sim_name").selected_text(if sm.name.is_empty() { "choose…" } else { &sm.name }).show_ui(ui, |ui| {
                    for m in &lib.models {
                        if ui.selectable_label(m.name == sm.name, &m.name).clicked() && m.name != sm.name {
                            sm.name = m.name.clone();
                            sm.pins.clear();
                            changed = true;
                        }
                    }
                });
            });
            if let Some(def) = lib.models.iter().find(|m| m.name.eq_ignore_ascii_case(&sm.name)) {
                let names = def.pins();
                let mut map = spice::map_pins(&c, def, &sm.pins);
                ui.label(RichText::new(if matches!(def.kind, ModelKind::Subckt(_)) { "Model pins → part pins (check them against the datasheet)" } else { "Model pins → part pins" }).small());
                let pins = c.info().pins.clone();
                let text = |i: usize| format!("{} {}", spice::pin_number(&c, i), pins[i].name);
                let mut edited = false;
                egui::Grid::new("sim_pins").num_columns(2).show(ui, |ui| {
                    for (j, name) in names.iter().enumerate() {
                        ui.monospace(name);
                        let shown = map[j].map(text).unwrap_or_else(|| "not matched".into());
                        egui::ComboBox::from_id_salt(("sim_pin", j)).selected_text(shown).show_ui(ui, |ui| {
                            for i in 0..pins.len() {
                                if ui.selectable_label(map[j] == Some(i), text(i)).clicked() {
                                    map[j] = Some(i);
                                    edited = true;
                                }
                            }
                        });
                        ui.end_row();
                    }
                });
                if edited {
                    sm.pins = map
                        .iter()
                        .enumerate()
                        .filter_map(|(j, m)| m.map(|i| format!("{}={}", spice::pin_number(&c, i), names[j])))
                        .collect::<Vec<_>>()
                        .join(" ");
                    changed = true;
                }
            }
            if changed {
                self.set_model(id, Some(sm));
            }
        });
    }

    // ------------------------------------------------------------ the window

    pub fn spice_window(&mut self, ctx: &egui::Context) {
        if !self.spice.open {
            return;
        }
        let mut open = true;
        let mut run = false;
        let mut ask = false;
        egui::Window::new("SPICE simulation (ngspice)").open(&mut open).default_width(620.0).default_height(520.0).vscroll(true).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.spice.transient, false, "DC operating point");
                ui.radio_value(&mut self.spice.transient, true, "Over time (transient)");
            });
            if self.spice.transient {
                ui.horizontal(|ui| {
                    ui.label("Duration (s)");
                    ui.add(egui::TextEdit::singleline(&mut self.spice.stop).desired_width(60.0));
                    ui.label("Step (s)");
                    ui.add(egui::TextEdit::singleline(&mut self.spice.step).desired_width(60.0));
                    ui.checkbox(&mut self.spice.power_off, "Start powered off").on_hover_text("Capacitors start empty and inductors without current, as when you switch the power on");
                });
            }
            ui.horizontal(|ui| {
                let busy = self.spice.job.is_some();
                run = ui.add_enabled(!busy, egui::Button::new("▶ Run")).clicked();
                if busy {
                    ui.spinner();
                    ui.label("Simulating…");
                }
                if self.spice.run.is_some() && !self.spice.stale {
                    ask = ui.button("💬 Ask the AI about the results").clicked();
                }
            });
            let red = Color32::from_rgb(180, 40, 40);
            if !self.spice.error.is_empty() {
                ui.colored_label(red, &self.spice.error);
            }
            if let Some(r) = &self.spice.run {
                ui.separator();
                if self.spice.stale {
                    ui.colored_label(Color32::from_rgb(180, 110, 0), "The circuit changed since this run: press Run again.");
                }
                if !r.deck.missing.is_empty() {
                    ui.colored_label(red, "Left out of the simulation (the results ignore these parts):");
                    for (id, why) in &r.deck.missing {
                        if let Some(ci) = self.project.find(*id) {
                            ui.label(format!("• {}: {}", self.project.components[ci].reference, why));
                        }
                    }
                }
                match &r.result {
                    Err(e) => {
                        ui.add(egui::Label::new(RichText::new(e).color(red)).selectable(true));
                    }
                    Ok(o) if o.analysis == Analysis::Op => {
                        ui.label("DC voltages (also shown on the schematic while the circuit is unchanged):");
                        egui::Grid::new("op_v").num_columns(2).striped(true).show(ui, |ui| {
                            for (i, v) in o.net_v.iter().enumerate() {
                                if let (Some(v), Some(n)) = (v.as_ref().and_then(|v| v.first()), self.nl.nets.get(i)) {
                                    ui.label(&n.name);
                                    ui.monospace(fmt_si(*v, "V"));
                                    ui.end_row();
                                }
                            }
                        });
                    }
                    Ok(o) => {
                        // Net numbers only mean something while the circuit is unchanged.
                        if !self.spice.stale {
                            ui.horizontal_wrapped(|ui| {
                                for (i, v) in o.net_v.iter().enumerate() {
                                    let Some(n) = self.nl.nets.get(i).filter(|_| v.is_some()) else { continue };
                                    let mut on = self.spice.plotted.contains(&n.name);
                                    let col = COLORS[i % COLORS.len()];
                                    if ui.checkbox(&mut on, RichText::new(&n.name).color(Color32::from_rgb(col.0, col.1, col.2))).changed() {
                                        if on {
                                            self.spice.plotted.insert(n.name.clone());
                                        } else {
                                            self.spice.plotted.remove(&n.name);
                                        }
                                    }
                                }
                            });
                            let traces: Vec<(usize, &str, &Vec<f64>)> = o
                                .net_v
                                .iter()
                                .enumerate()
                                .filter_map(|(i, v)| {
                                    let n = self.nl.nets.get(i)?;
                                    self.spice.plotted.contains(&n.name).then_some((i, n.name.as_str(), v.as_ref()?))
                                })
                                .collect();
                            graph(ui, &o.time, &traces);
                        }
                    }
                }
                if !r.deck.notes.is_empty() {
                    ui.collapsing(format!("Assumptions ({})", r.deck.notes.len()), |ui| {
                        for n in &r.deck.notes {
                            ui.label(format!("• {}", n));
                        }
                    });
                }
                ui.collapsing("Netlist sent to ngspice", |ui| {
                    if ui.button("Copy").clicked() {
                        ui.output_mut(|o| o.copied_text = r.deck.text.clone());
                    }
                    egui::ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(&r.deck.text).monospace()).selectable(true));
                    });
                });
            }
            ui.collapsing("Settings", |ui| {
                let found = spice::find_ngspice(&self.spice.settings);
                ui.label(match &found {
                    Some(p) => format!("ngspice: {}", p.display()),
                    None => "ngspice: not found".into(),
                });
                let mut changed = false;
                ui.horizontal(|ui| {
                    ui.label("Path");
                    changed |= ui.add(egui::TextEdit::singleline(&mut self.spice.settings.ngspice).hint_text("found automatically").desired_width(360.0)).lost_focus();
                });
                ui.label("Model files are looked for in the path you give, then <project>/spice, your spice folder, then:");
                let mut remove = None;
                for (i, f) in self.spice.settings.folders.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        changed |= ui.add(egui::TextEdit::singleline(f).desired_width(360.0)).lost_focus();
                        if ui.small_button("✖").clicked() {
                            remove = Some(i);
                        }
                    });
                }
                if let Some(i) = remove {
                    self.spice.settings.folders.remove(i);
                    changed = true;
                }
                if ui.button("Add a folder").clicked() {
                    self.spice.settings.folders.push(String::new());
                }
                if let Some(d) = crate::ai::config_dir() {
                    ui.label(RichText::new(format!("Your spice folder: {}", d.join("spice").display())).small().color(Color32::GRAY));
                }
                if changed {
                    if let Err(e) = self.spice.settings.save() {
                        self.status = format!("Couldn't save the simulation settings: {}", e);
                    }
                }
            });
        });
        self.spice.open = open;
        if run {
            self.spice_start();
        }
        if ask {
            self.push_msg(Role::Note, "Sending the simulation results to the assistant.".into());
            self.ask_ai("Look at the ngspice simulation results: does the circuit behave as expected? If not, why, and how do I fix it?".into());
        }
    }
}

fn range(v: impl Iterator<Item = f64>) -> (f64, f64) {
    v.fold((f64::MAX, f64::MIN), |m, x| (m.0.min(x), m.1.max(x)))
}

/// Voltage against time.
fn graph(ui: &mut egui::Ui, time: &[f64], traces: &[(usize, &str, &Vec<f64>)]) {
    let (resp, painter) = ui.allocate_painter(Vec2::new(ui.available_width().max(300.0), 260.0), egui::Sense::hover());
    let r = resp.rect;
    painter.rect(r, 4.0, Color32::WHITE, Stroke::new(1.0_f32, Color32::from_gray(200)));
    if traces.is_empty() || time.len() < 2 {
        painter.text(r.center(), Align2::CENTER_CENTER, "Tick a net to draw it.", FontId::proportional(13.0), Color32::GRAY);
        return;
    }
    let plot = Rect::from_min_max(r.min + Vec2::new(62.0, 10.0), r.max - Vec2::new(12.0, 22.0));
    let (t0, t1) = (time[0], time[time.len() - 1]);
    let (mut lo, mut hi) = range(traces.iter().flat_map(|t| t.2.iter().copied()));
    if hi - lo < 1e-9 {
        lo -= 0.5;
        hi += 0.5;
    }
    let pad = (hi - lo) * 0.06;
    let (lo, hi) = (lo - pad, hi + pad);
    let x = |t: f64| plot.left() + ((t - t0) / (t1 - t0).max(1e-15)) as f32 * plot.width();
    let y = |v: f64| plot.bottom() - ((v - lo) / (hi - lo)) as f32 * plot.height();
    let grid = Stroke::new(1.0_f32, Color32::from_gray(232));
    let font = FontId::proportional(11.0);
    for k in 0..=4 {
        let f = k as f64 / 4.0;
        let v = lo + (hi - lo) * f;
        painter.line_segment([Pos2::new(plot.left(), y(v)), Pos2::new(plot.right(), y(v))], grid);
        painter.text(Pos2::new(plot.left() - 5.0, y(v)), Align2::RIGHT_CENTER, fmt_si(v, "V"), font.clone(), Color32::GRAY);
        let t = t0 + (t1 - t0) * f;
        painter.line_segment([Pos2::new(x(t), plot.top()), Pos2::new(x(t), plot.bottom())], grid);
        let align = if k == 4 { Align2::RIGHT_TOP } else { Align2::CENTER_TOP };
        painter.text(Pos2::new(x(t), plot.bottom() + 4.0), align, fmt_si(t, "s"), font.clone(), Color32::GRAY);
    }
    for (i, _, v) in traces {
        let c = COLORS[i % COLORS.len()];
        let pts: Vec<Pos2> = time.iter().zip(v.iter()).map(|(&t, &v)| Pos2::new(x(t), y(v))).collect();
        painter.add(egui::Shape::line(pts, Stroke::new(1.6_f32, Color32::from_rgb(c.0, c.1, c.2))));
    }
    if let Some(p) = resp.hover_pos().filter(|p| plot.contains(*p)) {
        let t = t0 + (t1 - t0) * ((p.x - plot.left()) / plot.width()) as f64;
        let k = time.partition_point(|&x| x < t).min(time.len() - 1);
        painter.line_segment([Pos2::new(p.x, plot.top()), Pos2::new(p.x, plot.bottom())], Stroke::new(1.0_f32, Color32::from_gray(150)));
        let mut text = format!("t = {}", fmt_si(time[k], "s"));
        for (_, name, v) in traces {
            if let Some(v) = v.get(k) {
                text.push_str(&format!("\n{}: {}", name, fmt_si(*v, "V")));
            }
        }
        resp.clone().on_hover_text_at_pointer(text);
    }
}

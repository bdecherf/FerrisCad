//! SPICE simulation with ngspice: reading model files, writing the netlist, running the engine
//! and reading its results.
//!
//! Model files come from other people, and ngspice can execute commands. So a model file is
//! never handed to ngspice: it is read here, only circuit definitions are kept, and those are
//! copied into the netlist.

use crate::checks::ground_net;
use crate::model::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MAX_FILE: u64 = 8_000_000;
const MAX_POINTS: f64 = 100_000.0;
const TIMEOUT: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------- settings and search

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Path of the ngspice program; empty = find it.
    pub ngspice: String,
    /// Extra folders holding model files.
    pub folders: Vec<String>,
}

impl Settings {
    fn path() -> Option<PathBuf> {
        crate::ai::config_dir().map(|d| d.join("spice.json"))
    }
    pub fn load() -> Self {
        Self::path().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
    pub fn save(&self) -> Result<(), String> {
        let p = Self::path().ok_or("no settings folder")?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(p, serde_json::to_string_pretty(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }
}

/// Where model files are looked for.
#[derive(Clone, Debug, Default)]
pub struct Places {
    pub project: Option<PathBuf>,
    /// The user's own library (the `spice` folder in the settings folder).
    pub user: Option<PathBuf>,
    pub extra: Vec<PathBuf>,
}

impl Places {
    pub fn new(project: Option<PathBuf>, settings: &Settings) -> Places {
        Places {
            project,
            user: crate::ai::config_dir().map(|d| d.join("spice")),
            extra: settings.folders.iter().filter(|f| !f.trim().is_empty()).map(|f| PathBuf::from(f.trim())).collect(),
        }
    }

    /// Expand `${KIPRJMOD}`, `${KICAD9_SYMBOL_DIR}` and environment variables.
    pub fn expand(&self, s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find('$') {
            out.push_str(&rest[..i]);
            let tail = &rest[i + 1..];
            let close = match tail.chars().next() {
                Some('{') => Some('}'),
                Some('(') => Some(')'),
                _ => None,
            };
            let Some((end, close)) = close.and_then(|c| tail.find(c).map(|e| (e, c))) else {
                out.push('$');
                rest = tail;
                continue;
            };
            let name = &tail[1..end];
            let value = if name == "KIPRJMOD" {
                self.project.as_ref().map(|p| p.display().to_string())
            } else {
                std::env::var(name).ok().or_else(|| kicad_dir(name))
            };
            match value {
                Some(v) => out.push_str(&v),
                None => {
                    let _ = write!(out, "${}{}{}", &tail[..1], name, close);
                }
            }
            rest = &tail[end + 1..];
        }
        out.push_str(rest);
        out
    }

    /// The first file matching a `Sim.Library` entry.
    pub fn find(&self, library: &str) -> Option<PathBuf> {
        let path = PathBuf::from(self.expand(library.trim()));
        if path.as_os_str().is_empty() {
            return None;
        }
        if path.is_absolute() {
            if path.is_file() {
                return Some(path);
            }
        } else if let Some(p) = &self.project {
            if p.join(&path).is_file() {
                return Some(p.join(&path));
            }
        }
        let name = path.file_name()?;
        let folders = self.project.iter().map(|p| p.join("spice")).chain(self.user.clone()).chain(self.extra.clone());
        for d in folders {
            if path.is_relative() && d.join(&path).is_file() {
                return Some(d.join(&path));
            }
            if d.join(name).is_file() {
                return Some(d.join(name));
            }
        }
        None
    }

    /// Models called `wanted` in the project, user and extra folders.
    pub fn search(&self, wanted: &str) -> Vec<(PathBuf, String)> {
        let wanted = wanted.trim();
        let mut found = vec![];
        if wanted.is_empty() {
            return found;
        }
        let mut budget = 3000usize;
        let roots = self.project.iter().map(|p| p.join("spice")).chain(self.user.clone()).chain(self.extra.clone());
        let mut stack: Vec<(PathBuf, u8)> = roots.map(|r| (r, 0)).collect();
        stack.reverse();
        while let Some((dir, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            entries.sort();
            for p in entries {
                if p.is_dir() {
                    if depth < 4 {
                        stack.push((p, depth + 1));
                    }
                } else if is_model_file(&p) && budget > 0 {
                    budget -= 1;
                    if let Ok(lib) = load_library(&p) {
                        for m in lib.models.iter().filter(|m| m.name.eq_ignore_ascii_case(wanted)) {
                            found.push((p.clone(), m.name.clone()));
                        }
                    }
                }
            }
        }
        found
    }
}

fn kicad_dir(var: &str) -> Option<String> {
    if !(var.starts_with("KICAD") && var.ends_with("_SYMBOL_DIR")) {
        return None;
    }
    ["/usr/share/kicad/symbols", "/snap/kicad/current/usr/share/kicad/symbols", "/usr/local/share/kicad/symbols"]
        .iter()
        .find(|d| Path::new(d).is_dir())
        .map(|d| d.to_string())
}

pub fn is_model_file(p: &Path) -> bool {
    p.extension().map_or(false, |e| ["lib", "mod", "sub", "cir", "spice", "sp", "mdl"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

// ---------------------------------------------------------------- model files

#[derive(Clone, Debug, PartialEq)]
pub enum ModelKind {
    /// `.subckt`: its node names in order.
    Subckt(Vec<String>),
    /// `.model`: its type in lower case (d, npn, nmos…).
    Device(String),
}

#[derive(Clone, Debug)]
pub struct ModelDef {
    pub name: String,
    pub kind: ModelKind,
}

impl ModelDef {
    /// The model's pins, in SPICE order.
    pub fn pins(&self) -> Vec<String> {
        let v: &[&str] = match &self.kind {
            ModelKind::Subckt(n) => return n.clone(),
            ModelKind::Device(t) => match t.as_str() {
                "d" => &["A", "K"],
                "npn" | "pnp" => &["C", "B", "E"],
                "nmos" | "pmos" | "vdmos" | "njf" | "pjf" => &["D", "G", "S"],
                "r" | "res" | "c" | "cap" | "l" | "ind" => &["1", "2"],
                _ => &[],
            },
        };
        v.iter().map(|s| s.to_string()).collect()
    }
}

/// The circuit definitions of a model file (and of the files it includes).
#[derive(Clone, Debug, Default)]
pub struct Library {
    pub models: Vec<ModelDef>,
    /// The lines to copy into a netlist.
    pub lines: Vec<String>,
}

pub fn load_library(path: &Path) -> Result<Library, String> {
    let mut lib = Library::default();
    read_into(path, None, &mut lib, &mut HashSet::new(), 0)?;
    if lib.models.is_empty() {
        return Err(format!("{} contains no .model or .subckt definition.", file_name(path)));
    }
    Ok(lib)
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string())
}

/// Join continuation lines and drop comments. Refuses lines ngspice would run as commands.
fn logical_lines(text: &str, file: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = vec![];
    // A lone carriage return also ends a line.
    for raw in text.split(|c| c == '\n' || c == '\r') {
        let line = raw.trim();
        if line.starts_with("*#") {
            return Err(unsafe_file(file));
        }
        if line.is_empty() || line.starts_with('*') || line.starts_with(';') || line.starts_with("//") {
            continue;
        }
        let line = line.split(';').next().unwrap_or("");
        let line = line.split(" $").next().unwrap_or("").trim_end();
        if let Some(more) = line.strip_prefix('+') {
            if let Some(last) = out.last_mut() {
                last.push(' ');
                last.push_str(more.trim());
            }
        } else if !line.is_empty() {
            out.push(line.to_string());
        }
    }
    Ok(out)
}

fn unsafe_file(file: &str) -> String {
    format!("{} was refused: it contains commands that could run programs on your computer.", file)
}

fn read_into(path: &Path, section: Option<&str>, lib: &mut Library, seen: &mut HashSet<(PathBuf, String)>, depth: u8) -> Result<(), String> {
    let name = file_name(path);
    if depth > 8 {
        return Err(format!("{}: files include each other too deeply.", name));
    }
    let key = (path.canonicalize().unwrap_or_else(|_| path.to_path_buf()), section.unwrap_or("").to_lowercase());
    if !seen.insert(key) {
        return Ok(());
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("can't read {}: {}", name, e))?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return Err(format!("{} is not a model file (or is larger than 8 MB).", name));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("can't read {}: {}", name, e))?;
    let text = String::from_utf8_lossy(&bytes);
    if text.to_lowercase().contains("**$encrypted") || text.contains("$CDNENCSTART") {
        return Err(format!("{} is encrypted; ngspice can't read it.", name));
    }
    // Nesting inside .subckt, and the .lib section being read.
    let mut inside = 0usize;
    let mut control = false;
    let mut cur_section: Option<String> = None;
    let mut found_section = false;
    for line in logical_lines(&text, &name)? {
        let low = line.to_lowercase();
        let mut words = low.split_whitespace();
        let first = words.next().unwrap_or("");
        if matches!(first, "shell" | "system") || [".control", ".endc", "d_process", "d_cosim"].iter().any(|w| low.contains(w)) {
            control = true;
        }
        if control {
            return Err(unsafe_file(&name));
        }
        let args: Vec<&str> = line.split_whitespace().skip(1).collect();
        // `.lib name` … `.endl` delimit a section; `.lib file name` includes one.
        if first == ".lib" && args.len() == 1 && !looks_like_path(args[0]) {
            cur_section = Some(unquote(args[0]).to_lowercase());
            continue;
        }
        if first == ".endl" {
            cur_section = None;
            continue;
        }
        let wanted = match (&cur_section, section) {
            (None, None) => true,
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => false,
        };
        if !wanted {
            continue;
        }
        found_section = true;
        match first {
            ".include" | ".inc" | ".lib" => {
                let rest = line[first.len()..].trim();
                let (file, sec) = split_include(rest, first == ".lib");
                let file = PathBuf::from(file);
                let file = if file.is_absolute() { file } else { path.parent().unwrap_or(Path::new(".")).join(file) };
                read_into(&file, sec.as_deref(), lib, seen, depth + 1)?;
            }
            ".subckt" => {
                if inside == 0 {
                    let sub = args.first().ok_or(format!("{}: .subckt without a name.", name))?;
                    let nodes = args[1..]
                        .iter()
                        .take_while(|a| !a.contains('=') && !a.eq_ignore_ascii_case("params:") && !a.eq_ignore_ascii_case("params"))
                        .map(|s| s.to_string())
                        .collect();
                    lib.models.push(ModelDef { name: sub.to_string(), kind: ModelKind::Subckt(nodes) });
                }
                inside += 1;
                lib.lines.push(line);
            }
            ".ends" => {
                if inside > 0 {
                    inside -= 1;
                    lib.lines.push(line);
                }
            }
            ".model" => {
                if inside == 0 {
                    if let (Some(m), Some(t)) = (args.first(), args.get(1)) {
                        // The type may be glued to its parameters: `D(IS=…)`.
                        let t: String = t.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
                        let (m, t) = match m.split_once('(') {
                            Some((m, _)) => (m, t),
                            None => (*m, t),
                        };
                        lib.models.push(ModelDef { name: m.to_string(), kind: ModelKind::Device(t.to_lowercase()) });
                    }
                }
                lib.lines.push(line);
            }
            ".param" | ".func" | ".global" | ".if" | ".elseif" | ".else" | ".endif" => lib.lines.push(line),
            // Analyses, options, output requests: ours are the only ones.
            d if d.starts_with('.') => {}
            // Parts only belong inside a subcircuit; loose ones would join the user's circuit.
            _ => {
                if inside > 0 {
                    lib.lines.push(line);
                }
            }
        }
    }
    if inside > 0 {
        return Err(format!("{}: a .subckt is missing its .ends.", name));
    }
    if let Some(s) = section {
        if !found_section {
            return Err(format!("{} has no section called {}.", name, s));
        }
    }
    Ok(())
}

fn unquote(s: &str) -> &str {
    s.trim_matches(|c| c == '"' || c == '\'')
}

fn looks_like_path(s: &str) -> bool {
    s.starts_with('"') || s.starts_with('\'') || s.contains('/') || s.contains('\\') || s.contains('.')
}

fn split_include(rest: &str, with_section: bool) -> (String, Option<String>) {
    if let Some(q) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
        if let Some(end) = rest[1..].find(q) {
            let file = rest[1..1 + end].to_string();
            let sec = rest[end + 2..].split_whitespace().next().map(|s| s.to_string());
            return (file, sec.filter(|_| with_section));
        }
    }
    if with_section {
        let mut w = rest.split_whitespace();
        let file = w.next().unwrap_or("").to_string();
        return (file, w.next().map(|s| s.to_string()));
    }
    (rest.to_string(), None)
}

// ---------------------------------------------------------------- pins

/// The number of a symbol pin, as written to KiCad.
pub fn pin_number(c: &Component, i: usize) -> String {
    let inf = c.info();
    let n = match &c.custom {
        Some(cu) => cu.pins.get(i).map(|p| p.number.clone()).unwrap_or_default(),
        None => inf.pins.get(i).map(|p| p.pad.clone()).unwrap_or_default(),
    };
    if n.is_empty() {
        (i + 1).to_string()
    } else {
        n
    }
}

/// `Sim.Pins` ("symbol_pin=model_pin …") as pairs.
pub fn parse_pin_map(s: &str) -> Vec<(String, String)> {
    s.split_whitespace().filter_map(|w| w.split_once('=')).map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

/// For each model pin, the symbol pin (index) wired to it.
pub fn map_pins(c: &Component, def: &ModelDef, pin_map: &str) -> Vec<Option<usize>> {
    let model = def.pins();
    let count = c.info().pins.len();
    let index_of = |number: &str| (0..count).find(|&i| pin_number(c, i) == number);
    let pairs = parse_pin_map(pin_map);
    if !pairs.is_empty() {
        return model
            .iter()
            .enumerate()
            .map(|(j, name)| {
                // A pin name wins over a position.
                pairs
                    .iter()
                    .find(|(_, m)| m.eq_ignore_ascii_case(name))
                    .or_else(|| pairs.iter().find(|(_, m)| m.parse() == Ok(j + 1) && !model.iter().any(|n| n.eq_ignore_ascii_case(m))))
                    .and_then(|(s, _)| index_of(s))
            })
            .collect();
    }
    if let ModelKind::Device(_) = def.kind {
        // Built-in parts know which of their pins is which.
        let roles: &[&str] = match c.kind {
            Kind::Diode | Kind::Led => &["A", "K"],
            Kind::Npn => &["B", "C", "E"],
            Kind::Pnp => &["B", "E", "C"],
            Kind::Nmos => &["G", "D", "S"],
            Kind::Resistor | Kind::Capacitor | Kind::CapPolarized | Kind::Inductor => &["1", "2"],
            _ => &[],
        };
        return model
            .iter()
            .map(|name| {
                roles
                    .iter()
                    .position(|r| r == name)
                    .or_else(|| (0..count).find(|&i| c.info().pins[i].name.eq_ignore_ascii_case(name)))
            })
            .collect();
    }
    // A subcircuit without a map: pins with the same names…
    let by_name: Vec<Option<usize>> =
        model.iter().map(|n| (0..count).find(|&i| c.info().pins[i].name.eq_ignore_ascii_case(n))).collect();
    if by_name.iter().all(|m| m.is_some()) {
        return by_name;
    }
    // …or, for imported symbols, numbered order as KiCad does. A built-in symbol's numbering
    // says nothing about a chip's model, and a wrong guess gives believable wrong results.
    if c.kind != Kind::Generic {
        return vec![None; model.len()];
    }
    (0..model.len()).map(|j| index_of(&(j + 1).to_string())).collect()
}

// ---------------------------------------------------------------- netlist

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Analysis {
    /// DC operating point.
    Op,
    /// Voltages over time. `power_off`: start with every capacitor empty.
    Tran { stop: f64, step: f64, power_off: bool },
}

#[derive(Clone, Debug, Default)]
pub struct Deck {
    pub text: String,
    /// SPICE node of each net that takes part in the simulation.
    pub nodes: Vec<Option<String>>,
    /// Parts left out, and why.
    pub missing: Vec<(u32, String)>,
    /// Assumptions made.
    pub notes: Vec<String>,
}

/// Changes whenever something that affects the simulation changes.
pub fn signature(p: &Project, nl: &Netlist) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (ci, c) in p.components.iter().enumerate() {
        (c.id, &c.reference, &c.value, format!("{:?}", c.kind)).hash(&mut h);
        if let Some(s) = &c.sim {
            (&s.library, &s.name, &s.pins).hash(&mut h);
        }
        for i in 0..c.info().pins.len() {
            nl.net_of(ci, i).hash(&mut h);
        }
    }
    for n in &nl.nets {
        n.name.hash(&mut h);
    }
    h.finish()
}

fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(24).collect()
}

fn num(v: f64) -> String {
    format!("{:e}", v)
}

fn led_vf(value: &str) -> f64 {
    let v = value.to_lowercase();
    if let Some(x) = parse_si(&v).filter(|x| *x > 0.5 && *x < 5.0) {
        return x;
    }
    if v.contains("blue") || v.contains("white") || v.contains("uv") {
        3.0
    } else if v.contains("green") {
        2.1
    } else if v.contains("yellow") || v.contains("orange") {
        2.0
    } else if v.contains("ir") {
        1.3
    } else {
        1.9
    }
}

pub fn build(p: &Project, nl: &Netlist, places: &Places, analysis: Analysis) -> Result<Deck, String> {
    let gnd = ground_net(nl)
        .or_else(|| p.components.iter().enumerate().find(|(_, c)| c.kind == Kind::Battery).and_then(|(ci, _)| nl.net_of(ci, 1)))
        .ok_or("No ground: add a GND symbol so voltages have a reference.")?;
    let mut deck = Deck { nodes: vec![None; nl.nets.len()], ..Default::default() };
    deck.nodes[gnd] = Some("0".into());
    let mut elements = String::new();
    let mut models = String::new();
    let mut libraries: BTreeMap<PathBuf, Result<Library, String>> = BTreeMap::new();
    let mut used: HashSet<PathBuf> = HashSet::new();
    let mut count = 0usize;

    for (ci, c) in p.components.iter().enumerate() {
        let pins = c.info().pins.len();
        if c.kind.is_power() || pins == 0 {
            continue;
        }
        // The node of a pin; a pin on no net gets a node of its own.
        let mut nodes = deck.nodes.clone();
        let mut node = |i: usize| -> String {
            match nl.net_of(ci, i) {
                Some(n) => nodes[n].get_or_insert_with(|| format!("n{}", n)).clone(),
                None => format!("open{}_{}", ci, i),
            }
        };
        let tag = format!("{}_{}", ci, clean(&c.reference));
        let v = |n: &str| if n == "0" { "0".to_string() } else { format!("v({})", n) };
        let mut line = String::new();
        let mut model = String::new();

        if let Some(sm) = c.sim.as_deref().filter(|s| !s.library.trim().is_empty()) {
            // A model chosen by the user: never replace it silently by a default one.
            let made = (|| -> Result<String, String> {
                let path = places.find(&sm.library).ok_or(format!("model file {} not found", sm.library))?;
                let lib = libraries.entry(path.clone()).or_insert_with(|| load_library(&path)).as_ref().map_err(|e| e.clone())?;
                let def = lib
                    .models
                    .iter()
                    .find(|m| m.name.eq_ignore_ascii_case(sm.name.trim()))
                    .ok_or(format!("{} has no model called \"{}\"", sm.library, sm.name))?;
                let map = map_pins(c, def, &sm.pins);
                let names = def.pins();
                if names.is_empty() {
                    return Err(format!("this type of model ({}) isn't supported", def.name));
                }
                let mut ns = vec![];
                for (j, m) in map.iter().enumerate() {
                    let i = m.ok_or(format!("pin {} of model {} isn't matched to a symbol pin", names[j], def.name))?;
                    ns.push(node(i));
                }
                let text = match &def.kind {
                    ModelKind::Subckt(_) => format!("X{} {} {}", tag, ns.join(" "), def.name),
                    ModelKind::Device(t) => match t.as_str() {
                        "d" => format!("D{} {} {}", tag, ns.join(" "), def.name),
                        "npn" | "pnp" => format!("Q{} {} {}", tag, ns.join(" "), def.name),
                        "njf" | "pjf" => format!("J{} {} {}", tag, ns.join(" "), def.name),
                        // A plain MOSFET has a fourth terminal, tied to the source.
                        "nmos" | "pmos" => format!("M{} {} {} {}", tag, ns.join(" "), ns[2], def.name),
                        "vdmos" => format!("M{} {} {}", tag, ns.join(" "), def.name),
                        _ => {
                            let letter = t.chars().next().unwrap_or('r').to_ascii_uppercase();
                            let value = parse_si(&c.value).ok_or(format!("can't read the value \"{}\"", c.value))?;
                            format!("{}{} {} {} {}", letter, tag, ns.join(" "), num(value), def.name)
                        }
                    },
                };
                used.insert(path);
                Ok(text)
            })();
            match made {
                Ok(t) => line = t,
                Err(why) => {
                    deck.missing.push((c.id, why));
                    continue;
                }
            }
        } else {
            let two = |a: &mut dyn FnMut(usize) -> String| (a(0), a(1));
            let need = |n: usize| pins >= n;
            let mut value_or = |fallback: f64| match parse_si(&c.value).filter(|v| *v >= 0.0) {
                Some(v) => v,
                None => {
                    deck.notes.push(format!("Can't read the value of {} (\"{}\"); using {}.", c.reference, c.value, fmt_si(fallback, "")));
                    fallback
                }
            };
            match c.kind {
                Kind::Resistor if need(2) => {
                    let (a, b) = two(&mut node);
                    line = format!("R{} {} {} {}", tag, a, b, num(value_or(1000.0).max(1e-3)));
                }
                Kind::Capacitor | Kind::CapPolarized if need(2) => {
                    let (a, b) = two(&mut node);
                    line = format!("C{} {} {} {}", tag, a, b, num(value_or(100e-9).max(1e-15)));
                }
                Kind::Inductor if need(2) => {
                    let (a, b) = two(&mut node);
                    // A little winding resistance.
                    line = format!("L{} {} mid{} {}\nRw{} mid{} {} 0.05", tag, a, ci, num(value_or(10e-6).max(1e-12)), tag, ci, b);
                }
                Kind::Switch if need(2) => {
                    let (a, b) = two(&mut node);
                    if switch_closed(&c.value) {
                        line = format!("R{} {} {} 0.02", tag, a, b);
                    }
                }
                Kind::Diode | Kind::Led if need(2) => {
                    let (a, b) = two(&mut node);
                    let (vf, n) = if c.kind == Kind::Led { (led_vf(&c.value), 2.0) } else { (0.7, 1.8) };
                    let is = 0.01 / (vf / (n * 0.025_85f64)).exp();
                    line = format!("D{} {} {} dflt{}", tag, a, b, ci);
                    model = format!(".model dflt{} D(IS={} N={})", ci, num(is), n);
                    deck.notes.push(format!("{}: generic {} model.", c.reference, if c.kind == Kind::Led { "LED" } else { "diode" }));
                }
                Kind::Npn | Kind::Pnp if need(3) => {
                    let pnp = c.kind == Kind::Pnp;
                    let (b, top, bottom) = (node(0), node(1), node(2));
                    let (col, em) = if pnp { (bottom, top) } else { (top, bottom) };
                    line = format!("Q{} {} {} {} dflt{}", tag, col, b, em, ci);
                    model = format!(".model dflt{} {}(IS=1e-14 BF=100 BR=1)", ci, if pnp { "PNP" } else { "NPN" });
                    deck.notes.push(format!("{}: generic transistor model.", c.reference));
                }
                Kind::Nmos if need(3) => {
                    let (g, d, s) = (node(0), node(1), node(2));
                    line = format!("M{} {} {} {} {} dflt{}", tag, d, g, s, s, ci);
                    model = format!(".model dflt{} NMOS(LEVEL=1 VTO=2 KP=0.2 LAMBDA=0.01)", ci);
                    deck.notes.push(format!("{}: generic MOSFET model.", c.reference));
                }
                Kind::OpAmp if need(5) => {
                    let (im, ip, out, vp, vm) = (node(0), node(1), node(2), node(3), node(4));
                    let swing = format!("max(({}-{})/2-0.05, 1e-3)", v(&vp), v(&vm));
                    line = format!(
                        "B{tag} amp{ci} 0 V = ({p}+{m})/2 + {swing}*tanh(1e5*({a}-{b})/{swing})\nRo{tag} amp{ci} {out} 10",
                        p = v(&vp),
                        m = v(&vm),
                        a = v(&ip),
                        b = v(&im),
                    );
                    deck.notes.push(format!("{}: ideal op-amp model (no bandwidth limit).", c.reference));
                }
                Kind::Regulator if need(3) => {
                    let (inp, out, g) = (node(0), node(1), node(2));
                    let vreg = reg_voltage(&c.value).unwrap_or(5.0);
                    let vin = format!("({}-{})", v(&inp), v(&g));
                    line = format!(
                        "B{tag} reg{ci} {g} V = max(min({}, {vin}-1.2), 0)\nVs{tag} reg{ci} {out} 0\nBi{tag} {inp} {g} I = max(i(Vs{tag}), 0) + 0.005*max(min({vin}, 1), 0)",
                        num(vreg),
                    );
                    deck.notes.push(format!("{}: ideal {} regulator model.", c.reference, fmt_si(vreg, "V")));
                }
                Kind::Mcu8 if need(8) => {
                    let (vcc, g) = (node(7), node(3));
                    if vcc != g {
                        line = format!("R{} {} {} 1000", tag, vcc, g);
                    }
                    deck.notes.push(format!("{}: only the supply current is modelled, not the firmware or the pins.", c.reference));
                }
                Kind::Battery if need(2) => {
                    let (a, b) = two(&mut node);
                    if a != b {
                        line = format!("V{} {} {} DC {}", tag, a, b, num(parse_si(&c.value).unwrap_or(9.0)));
                    }
                }
                Kind::Connector2 => {}
                _ => {
                    deck.missing.push((c.id, "no simulation model".into()));
                    continue;
                }
            }
        }
        deck.nodes = nodes;
        if !line.is_empty() {
            count += 1;
            let _ = writeln!(elements, "{}", line);
        }
        if !model.is_empty() {
            let _ = writeln!(models, "{}", model);
        }
    }
    // Power rails that nothing in the schematic produces become ideal supplies.
    for (ni, net) in nl.nets.iter().enumerate() {
        if ni == gnd {
            continue;
        }
        let Some(name) = net.power.iter().find(|n| *n != "GND") else { continue };
        let driven = net.pins.iter().any(|&(ci, pi)| {
            let c = &p.components[ci];
            !c.kind.is_power() && c.info().pins[pi].ptype == PinType::PowerOut
        });
        if driven {
            continue;
        }
        if let (Some(v), Some(node)) = (parse_si(name), deck.nodes[ni].clone()) {
            let _ = writeln!(elements, "Vrail{} {} 0 DC {}", ni, node, num(v));
            deck.notes.push(format!("{} has no source in the schematic, so an ideal {} supply was assumed.", name, name));
        }
    }
    if count == 0 {
        return Err("No part of this schematic can be simulated yet.".into());
    }
    let directive = match analysis {
        Analysis::Op => ".op".to_string(),
        Analysis::Tran { stop, step, power_off } => {
            if !(stop > 0.0 && step > 0.0 && step < stop) {
                return Err("The time step must be positive and shorter than the duration.".into());
            }
            if stop / step > MAX_POINTS {
                return Err(format!("Too many time points: use a step of at least {}.", fmt_si(stop / MAX_POINTS, "s")));
            }
            format!(".tran {} {}{}", num(step), num(stop), if power_off { " uic" } else { "" })
        }
    };
    let mut text = String::from("FerrisCad circuit\n* nets\n");
    for (i, n) in deck.nodes.iter().enumerate() {
        if let Some(n) = n {
            let name: String = nl.nets[i].name.chars().filter(|c| !c.is_control()).collect();
            let _ = writeln!(text, "* {} = {}", n, name);
        }
    }
    for path in &used {
        if let Some(Ok(lib)) = libraries.get(path) {
            let _ = writeln!(text, "* from {}", file_name(path).replace(|c: char| c.is_control(), " "));
            for l in &lib.lines {
                let _ = writeln!(text, "{}", l);
            }
        }
    }
    let _ = write!(text, "* parts\n{}{}", elements, models);
    // A very large resistor to ground keeps isolated nodes solvable.
    let _ = write!(text, ".options rshunt=1e9\n{}\n.end\n", directive);
    deck.text = text;
    Ok(deck)
}

// ---------------------------------------------------------------- running ngspice

pub fn find_ngspice(settings: &Settings) -> Option<PathBuf> {
    if !settings.ngspice.trim().is_empty() {
        let p = PathBuf::from(settings.ngspice.trim());
        return p.is_file().then_some(p);
    }
    if let Some(p) = std::env::var_os("FERRISCAD_NGSPICE").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let exe = if cfg!(windows) { "ngspice_con.exe" } else { "ngspice" };
    std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).map(|d| d.join(exe)).find(|p| p.is_file()))
}

#[derive(Clone, Debug)]
pub struct Output {
    pub analysis: Analysis,
    /// Times (s); a single 0 for the operating point.
    pub time: Vec<f64>,
    /// Voltage of each net at each time.
    pub net_v: Vec<Option<Vec<f64>>>,
}

/// Variable names and one row per point of an ASCII raw file.
fn parse_raw(text: &str) -> Option<(Vec<String>, Vec<Vec<f64>>)> {
    let mut lines = text.lines();
    let mut count = 0usize;
    for l in lines.by_ref() {
        if let Some(n) = l.strip_prefix("No. Variables:") {
            count = n.trim().parse().ok()?;
        }
        if l.starts_with("Variables:") {
            break;
        }
    }
    let names: Vec<String> = lines.by_ref().take(count).filter_map(|l| l.split_whitespace().nth(1)).map(|s| s.to_lowercase()).collect();
    if names.len() != count || count == 0 || !lines.next()?.starts_with("Values:") {
        return None;
    }
    let mut words = lines.flat_map(|l| l.split_whitespace());
    let mut rows = vec![];
    while words.next().is_some() {
        let row: Vec<f64> = words.by_ref().take(count).filter_map(|w| w.parse().ok()).collect();
        if row.len() != count {
            break;
        }
        rows.push(row);
    }
    Some((names, rows))
}

/// ngspice's messages, with node and element names put back into the user's words.
fn explain(log: &str, deck: &Deck, nl_names: &[String]) -> String {
    let mut by_node: HashMap<String, &str> = HashMap::new();
    for (i, n) in deck.nodes.iter().enumerate() {
        if let (Some(n), Some(name)) = (n, nl_names.get(i)) {
            by_node.insert(n.clone(), name);
        }
    }
    let mut lines: Vec<String> = vec![];
    for l in log.lines() {
        let low = l.to_lowercase();
        let interesting = ["error", "singular", "timestep too small", "unknown", "can't find", "could not", "undefined", "too few"]
            .iter()
            .any(|k| low.contains(k));
        if !interesting || low.contains("spinit") {
            continue;
        }
        let mut s = l.trim().to_string();
        for w in l.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            if let Some(name) = by_node.get(w).filter(|_| w != "0") {
                s = s.replace(w, &format!("{} (net {})", w, name));
            }
        }
        if !lines.contains(&s) {
            lines.push(s);
        }
        if lines.len() >= 12 {
            break;
        }
    }
    let all = log.to_lowercase();
    let hint = if all.contains("singular matrix") {
        "Likely cause: two voltage sources fighting, a shorted supply, or a part connected to nothing."
    } else if all.contains("timestep too small") {
        "Likely cause: the circuit switches too abruptly for the solver. Try a smaller time step, or check the model."
    } else if all.contains("unknown subckt") || all.contains("unable to find definition") || all.contains("could not find") {
        "Likely cause: a model file is missing a definition it relies on, or uses another simulator's syntax."
    } else {
        "A model written for PSpice or LTspice may need changes to work with ngspice."
    };
    format!("ngspice could not simulate this circuit.\n{}\n\n{}", hint, lines.join("\n"))
}

/// Run ngspice on a netlist (blocking; call it from a background thread).
pub fn run(exe: &Path, deck: &Deck, analysis: Analysis, net_names: &[String]) -> Result<Output, String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static RUN: AtomicU32 = AtomicU32::new(0);
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("ferriscad-spice-{}-{}-{}", std::process::id(), RUN.fetch_add(1, Ordering::Relaxed), stamp));
    // A new, empty folder: ngspice must not pick up start-up files from anywhere else.
    std::fs::create_dir(&dir).map_err(|e| format!("can't create a working folder: {}", e))?;
    let result = run_in(&dir, exe, deck, analysis, net_names);
    let _ = std::fs::remove_dir_all(&dir);
    result
}

fn run_in(dir: &Path, exe: &Path, deck: &Deck, analysis: Analysis, net_names: &[String]) -> Result<Output, String> {
    let io = |e: std::io::Error| e.to_string();
    std::fs::write(dir.join("circuit.cir"), &deck.text).map_err(io)?;
    let log = std::fs::File::create(dir.join("log.txt")).map_err(io)?;
    let mut child = std::process::Command::new(exe)
        // No user start-up file; accept the PSpice syntax most makers' models use.
        .args(["-b", "-n", "-D", "ngbehavior=psa", "-r", "out.raw", "circuit.cir"])
        .current_dir(dir)
        .env("SPICE_ASCIIRAWFILE", "1")
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().map_err(io)?)
        .stderr(log)
        .spawn()
        .map_err(|e| format!("couldn't start ngspice ({}): {}", exe.display(), e))?;
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().map_err(io)? {
            break s;
        }
        let big = std::fs::metadata(dir.join("log.txt")).map_or(false, |m| m.len() > 20_000_000)
            || std::fs::metadata(dir.join("out.raw")).map_or(false, |m| m.len() > 200_000_000);
        if start.elapsed() > TIMEOUT || big {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("The simulation was stopped after {} s: it takes too long or produces too much data.", start.elapsed().as_secs()));
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    let log = String::from_utf8_lossy(&std::fs::read(dir.join("log.txt")).unwrap_or_default()).to_string();
    let aborted = log.contains("simulation(s) aborted") || log.contains("DC solution failed");
    let raw = std::fs::read(dir.join("out.raw")).ok().map(|b| String::from_utf8_lossy(&b).to_string());
    let parsed = raw.as_deref().and_then(parse_raw).filter(|(_, rows)| !rows.is_empty());
    let Some((names, rows)) = parsed.filter(|_| status.success() && !aborted) else {
        return Err(explain(&log, deck, net_names));
    };
    let time = match names.iter().position(|n| n == "time") {
        Some(t) => rows.iter().map(|r| r[t]).collect(),
        None => vec![0.0; rows.len()],
    };
    let net_v = deck
        .nodes
        .iter()
        .map(|n| {
            let n = n.as_ref()?;
            if n == "0" {
                return Some(vec![0.0; rows.len()]);
            }
            let k = names.iter().position(|x| *x == format!("v({})", n))?;
            Some(rows.iter().map(|r| r[k]).collect())
        })
        .collect();
    Ok(Output { analysis, time, net_v })
}

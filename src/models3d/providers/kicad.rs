//! The official KiCad libraries (CC-BY-SA 4.0 with the design exception). A footprint names its
//! model; the VRML file is downloaded from a release that still ships VRML, and cached.

use crate::kicad::{self, Sx};
use crate::models3d::{formats::wrl, Error, Model, Provider, Query, RefPad, Vertex};
use crate::online;

/// Release of `kicad-packages3D` the models come from. Later ones only ship STEP.
const RELEASE: &str = "9.0.8";
const MODELS_RAW: &str = "https://gitlab.com/kicad/libraries/kicad-packages3D/-/raw/";
/// VRML models are drawn in units of 0.1 inch.
const WRL_UNIT_MM: f32 = 2.54;
/// Pad distance accepted for a library footprint, and for the approximate built-in ones.
const EXACT: f32 = 0.3;
const BUILTIN: f32 = 1.1;

/// FerrisCad's built-in footprints and the closest KiCad ones.
const BUILTINS: [(&str, &str); 11] = [
    ("R_0805", "Resistor_SMD:R_0805_2012Metric"),
    ("C_0805", "Capacitor_SMD:C_0805_2012Metric"),
    ("CP_Radial_D5mm", "Capacitor_THT:CP_Radial_D5.0mm_P2.50mm"),
    ("L_1210", "Inductor_SMD:L_1210_3225Metric"),
    ("D_SOD-123", "Diode_SMD:D_SOD-123"),
    ("LED_D5.0mm", "LED_THT:LED_D5.0mm"),
    ("SOT-23", "Package_TO_SOT_SMD:SOT-23"),
    ("SOIC-8", "Package_SO:SOIC-8_3.9x4.9mm_P1.27mm"),
    ("TO-220", "Package_TO_SOT_THT:TO-220-3_Vertical"),
    ("PinHeader_1x02", "Connector_PinHeader_2.54mm:PinHeader_1x02_P2.54mm_Vertical"),
    ("SW_Push_6mm", "Button_Switch_THT:SW_PUSH_6mm"),
];

pub struct KiCad;

/// A name that is safe as one component of a cache path and a URL.
fn safe(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', ':', '\0'])
}

/// `Library`, `Name` and the accepted pad distance for a footprint name.
fn resolve(footprint: &str) -> Option<(&str, &str, f32)> {
    let short = footprint.strip_prefix("FerrisCad:").unwrap_or(footprint);
    let (id, tolerance) = match BUILTINS.iter().find(|b| b.0 == short) {
        Some(b) => (b.1, BUILTIN),
        None => (footprint, EXACT),
    };
    let (lib, name) = id.split_once(':')?;
    (safe(lib) && safe(name)).then_some((lib, name, tolerance))
}

fn fetch(cache: &str, url: &str) -> Result<String, Error> {
    online::cached(cache, url).map_err(|e| if e == online::NOT_FOUND { Error::NotFound } else { Error::Unavailable(e) })
}

fn xyz(model: &Sx, field: &str, default: f32) -> [f32; 3] {
    match model.get(field).and_then(|f| f.get("xyz")) {
        Some(v) => [v.num(1), v.num(2), v.num(3)],
        None => [default; 3],
    }
}

/// Turn by `degrees` in the plane of axes `a` and `b`.
fn turn(v: &mut [f32; 3], a: usize, b: usize, degrees: f32) {
    let (s, c) = degrees.to_radians().sin_cos();
    (v[a], v[b]) = (v[a] * c - v[b] * s, v[a] * s + v[b] * c);
}

/// Apply a footprint's `(model …)` settings and convert to the common frame (y down).
fn place(vertices: &mut [Vertex], model: &Sx) {
    let (offset, scale, rotate) = (xyz(model, "offset", 0.0), xyz(model, "scale", 1.0), xyz(model, "rotate", 0.0));
    // KiCad turns clockwise: about X first, then Y, then Z.
    let rotation = |v: &mut [f32; 3]| {
        turn(v, 1, 2, -rotate[0]);
        turn(v, 2, 0, -rotate[1]);
        turn(v, 0, 1, -rotate[2]);
    };
    for v in vertices {
        v.pos = std::array::from_fn(|i| v.pos[i] * WRL_UNIT_MM * scale[i]);
        rotation(&mut v.pos);
        v.pos = std::array::from_fn(|i| v.pos[i] + offset[i]);
        v.pos[1] = -v.pos[1];
        rotation(&mut v.normal);
        v.normal[1] = -v.normal[1];
    }
}

impl Provider for KiCad {
    fn name(&self) -> &'static str {
        "KiCad library"
    }

    fn license(&self) -> &'static str {
        "KiCad 3D models: CC-BY-SA 4.0, with an exception for use in your designs."
    }

    fn find(&self, query: &Query) -> Result<Model, Error> {
        let (lib, name, tolerance) = resolve(&query.footprint).ok_or(Error::NotFound)?;
        let url = format!("{}{}.pretty/{}.kicad_mod", online::FP_RAW, online::enc(lib), online::enc(name));
        let text = fetch(&format!("footprints/{}.pretty/{}.kicad_mod", lib, name), &url)?;
        let fp = kicad::parse_sx(&text).map_err(Error::Unavailable)?;
        let mut vertices = vec![];
        for m in fp.all("model").filter(|m| m.get("hide").map_or(!m.has_atom("hide"), |h| h.arg(1) == "no")) {
            // "${KICAD10_3DMODEL_DIR}/Lib.3dshapes/Name.step": keep the last two parts.
            let mut parts = m.arg(1).rsplit(['/', '\\']);
            let (Some(file), Some(dir)) = (parts.next(), parts.next()) else { continue };
            let Some((stem, _)) = file.rsplit_once('.') else { continue };
            if !safe(stem) || !safe(dir) {
                continue;
            }
            let url = format!("{}{}/{}/{}.wrl", MODELS_RAW, RELEASE, online::enc(dir), online::enc(stem));
            let wrl_text = match fetch(&format!("3dmodels/{}/{}/{}.wrl", RELEASE, dir, stem), &url) {
                Ok(t) => t,
                Err(Error::NotFound) => continue,
                Err(e) => return Err(e),
            };
            let mut v = wrl::read(&wrl_text).map_err(Error::Unavailable)?;
            place(&mut v, m);
            vertices.extend(v);
        }
        if vertices.is_empty() {
            return Err(Error::NotFound);
        }
        let pads = kicad::footprint_geometry(&fp, 0.0, &|_| String::new()).0;
        let pads = pads.into_iter().map(|p| RefPad { number: p.number, pos: p.pos }).collect();
        Ok(Model { vertices, pads, tolerance, file: None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn footprint_names_stay_inside_the_cache() {
        assert!(resolve("R_0805").is_some());
        assert!(resolve("FerrisCad:SOT-23").is_some());
        assert!(resolve("Resistor_SMD:R_0603_1608Metric").is_some());
        for bad in ["", "Battery_Holder", "..:x", "a:../../etc", "a/b:c", "a:b\\c"] {
            assert!(resolve(bad).is_none(), "{}", bad);
        }
    }
}

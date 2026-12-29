//! The user's own models: VRML files in the `3dmodels` folder of the project. They are looked
//! for by LCSC number (`C8445.wrl`), then by footprint name (`PinHeader_1x02_P2.54mm_Vertical.wrl`),
//! ignoring case, and win over the library models.
//!
//! A user's file knows nothing about the pads, so the part's origin is the file's origin; the
//! offset, turn and size the user gives it (see `ModelAdjust`) fix what doesn't line up.

use crate::models3d::{formats::wrl, Error, Model, Provider, Query};
use std::path::Path;

/// Name of the folder, inside the project's.
pub const FOLDER: &str = "3dmodels";
/// VRML files for KiCad are drawn in units of 0.1 inch; other sizes are set per file.
const WRL_UNIT_MM: f32 = 2.54;
const MAX_BYTES: u64 = 40 * 1024 * 1024;

pub struct Local;

/// A name that is safe to compare with file names.
fn usable(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\', '\0'])
}

/// The user's file for a part, if there is one.
fn find_file(dir: &Path, query: &Query) -> Option<std::path::PathBuf> {
    let short = query.footprint.rsplit(':').next().unwrap_or("");
    let files: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let stem = path.file_stem()?.to_str()?.to_string();
            path.extension()?.to_str()?.eq_ignore_ascii_case("wrl").then_some((stem, path))
        })
        .collect();
    [query.lcsc.as_str(), short]
        .into_iter()
        .filter(|c| usable(c))
        .find_map(|c| files.iter().find(|(stem, _)| stem.eq_ignore_ascii_case(c)).map(|(_, p)| p.clone()))
}

impl Provider for Local {
    fn name(&self) -> &'static str {
        "your 3dmodels folder"
    }

    fn license(&self) -> &'static str {
        "Models in your 3dmodels folder: check their licence before sharing the project."
    }

    fn find(&self, query: &Query) -> Result<Model, Error> {
        let dir = query.dir.as_ref().ok_or(Error::NotFound)?.join(FOLDER);
        let path = find_file(&dir, query).ok_or(Error::NotFound)?;
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let bad = |e: String| Error::Unavailable(format!("{}: {}", name, e));
        if std::fs::metadata(&path).map_err(|e| bad(e.to_string()))?.len() > MAX_BYTES {
            return Err(bad("the file is too large".into()));
        }
        let bytes = std::fs::read(&path).map_err(|e| bad(e.to_string()))?;
        let mut vertices = wrl::read(&String::from_utf8_lossy(&bytes)).map_err(bad)?;
        // To the common frame: millimetres, y down.
        for v in &mut vertices {
            v.pos = v.pos.map(|c| c * WRL_UNIT_MM);
            v.pos[1] = -v.pos[1];
            v.normal[1] = -v.normal[1];
        }
        Ok(Model { vertices, pads: vec![], tolerance: 0.0, file: Some(name) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WRL: &str = "#VRML V2.0 utf8\nShape { geometry IndexedFaceSet { coordIndex [0 1 2 -1] coord Coordinate { point [0 0 0 1 0 0 0 1 1] } } }";

    fn folder(files: &[&str]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ferriscad-local-{}-{:?}", std::process::id(), std::thread::current().id()));
        let models = dir.join(FOLDER);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&models).unwrap();
        for f in files {
            std::fs::write(models.join(f), WRL).unwrap();
        }
        dir
    }

    fn query(dir: &Path, footprint: &str, lcsc: &str) -> Query {
        Query { footprint: footprint.into(), lcsc: lcsc.into(), dir: Some(dir.to_path_buf()) }
    }

    #[test]
    fn finds_by_part_number_then_footprint_ignoring_case() {
        let dir = folder(&["c8445.WRL", "PinHeader_1x02.wrl", "notes.txt"]);
        let by_number = Local.find(&query(&dir, "Lib:Other", "C8445")).unwrap();
        assert_eq!(by_number.file.as_deref(), Some("c8445.WRL"));
        let by_footprint = Local.find(&query(&dir, "Connector:pinheader_1x02", "C1")).unwrap();
        assert_eq!(by_footprint.file.as_deref(), Some("PinHeader_1x02.wrl"));
        // The part number wins over the footprint name.
        let both = Local.find(&query(&dir, "Connector:PinHeader_1x02", "C8445")).unwrap();
        assert_eq!(both.file.as_deref(), Some("c8445.WRL"));
        // Millimetres, y down: the point (0, 1, 1) of the file.
        assert!(by_number.vertices.iter().any(|v| (v.pos[1] + 2.54).abs() < 1e-4 && (v.pos[2] - 2.54).abs() < 1e-4));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn nothing_found_is_not_an_error() {
        let dir = folder(&["a.wrl"]);
        assert!(matches!(Local.find(&query(&dir, "Lib:b", "")), Err(Error::NotFound)));
        assert!(matches!(Local.find(&query(&dir, "", "")), Err(Error::NotFound)));
        assert!(matches!(Local.find(&Query { dir: None, ..query(&dir, "Lib:a", "") }), Err(Error::NotFound)));
        // Names with a path in them never match.
        assert!(matches!(Local.find(&query(&dir, "Lib:../a", "")), Err(Error::NotFound)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_damaged_file_is_reported() {
        let dir = folder(&[]);
        std::fs::write(dir.join(FOLDER).join("bad.wrl"), "<html>").unwrap();
        assert!(matches!(Local.find(&query(&dir, "Lib:bad", "")), Err(Error::Unavailable(_))));
        let _ = std::fs::remove_dir_all(dir);
    }
}

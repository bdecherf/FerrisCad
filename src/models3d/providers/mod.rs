//! The model sources, in the order they are asked.

mod kicad;

use super::Provider;

/// Every provider. A new source is added here; put the preferred one first.
pub fn all() -> Vec<Box<dyn Provider>> {
    vec![Box::new(kicad::KiCad)]
}

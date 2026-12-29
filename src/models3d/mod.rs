//! Real 3D models of the parts, from interchangeable providers.
//!
//! ```text
//!  view3d ──> Store ──(worker thread)──> providers, in order ──> Model (mesh + pads)
//!    │                                      └─ kicad ──> formats::wrl
//!    └──> align (model pads -> part pads) ──> render3d (OpenGL, depth buffer)
//! ```
//!
//! Only a provider knows where models come from. To add one, implement [`Provider`] in
//! `providers/`, add a mesh reader in `formats/` if it needs a new format, and list it in
//! [`providers::all`]. Nothing else changes: searching in the background, remembering the
//! results, placing the model on the part and drawing it are shared.

pub mod align;
pub mod formats;
pub mod providers;
mod store;

pub use store::{search, State, Store};

/// What a provider may use to identify a part. Everything a provider reads must be in here:
/// two parts with the same query share one model.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Query {
    /// Footprint name, usually `Library:Name`.
    pub footprint: String,
    /// LCSC / JLCPCB part number, empty if unknown.
    pub lcsc: String,
    /// Folder of the project, where the user's own models are.
    pub dir: Option<std::path::PathBuf>,
}

impl Query {
    pub fn of(c: &crate::model::Component, dir: Option<std::path::PathBuf>) -> Query {
        Query { footprint: c.info().footprint, lcsc: c.lcsc.trim().to_string(), dir }
    }
}

/// A coloured vertex of a model.
#[derive(Clone, Copy, Debug)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub color: [u8; 4],
}

/// A pad of the footprint a model was made for, used to line the model up with the part.
#[derive(Clone, Debug)]
pub struct RefPad {
    pub number: String,
    pub pos: (f32, f32),
}

/// A model in the common frame every provider must deliver, whatever its source uses:
/// millimetres, x to the right, **y down** (like the board), z away from the board, with
/// z = 0 on the board surface. The part is on the top side.
#[derive(Debug)]
pub struct Model {
    /// Triangles, three vertices each.
    pub vertices: Vec<Vertex>,
    /// Pads in the same x / y frame. Empty = the origin is the part's origin.
    pub pads: Vec<RefPad>,
    /// Largest distance (mm) accepted between a model pad and the part's pad once aligned.
    pub tolerance: f32,
    /// Name of the user's file the model was read from; the settings the user gives it (offset,
    /// turn, size) are kept under this name. `None` for models that line up by themselves.
    pub file: Option<String>,
}

impl Model {
    pub fn triangles(&self) -> usize {
        self.vertices.len() / 3
    }
}

/// Why a provider gave no model.
#[derive(Debug)]
pub enum Error {
    /// This provider has nothing for the part: try the next one.
    NotFound,
    /// It may have it, but couldn't deliver (no network, damaged file...): worth retrying.
    Unavailable(String),
}

/// A source of 3D models. Called from a worker thread, so it may block on the network.
pub trait Provider: Send + Sync {
    /// Shown to the user.
    fn name(&self) -> &'static str;
    /// Licence or credit line for the models.
    fn license(&self) -> &'static str;
    /// The model for a part. Providers cache their own downloads.
    fn find(&self, query: &Query) -> Result<Model, Error>;
}

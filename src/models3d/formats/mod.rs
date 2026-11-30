//! Readers of 3D file formats, shared by the providers. A reader returns triangles in the
//! file's own units and axes; the provider converts them to the common frame.

pub mod wrl;

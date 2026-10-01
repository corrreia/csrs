//! How csrs describes and builds plugins, shared by the host (which compiles
//! plugins on the server) and the `csrs` CLI (which builds and tests them on a
//! developer's machine), so both produce the same thing.

pub mod manifest;
pub mod package;

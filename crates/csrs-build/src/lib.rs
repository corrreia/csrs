//! How csrs reads and builds plugins. The core reads plugins ([`plugin`],
//! [`manifest`]); the supervisor (which compiles plugins on the server) and
//! the `csrs` CLI (which builds and tests them on a developer's machine) also
//! build them (feature `build`: [`package`], [`cargo`]), so both produce the
//! same thing.

pub mod manifest;
pub mod plugin;

#[cfg(feature = "build")]
pub mod cargo;
#[cfg(feature = "build")]
pub mod package;

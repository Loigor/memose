//! The commands the frontend calls, one module per area. `lib.rs` registers them by name.

mod llm;
mod media;
mod notes;
mod pins;
mod settings;
mod speech;
mod sync;
mod windows;

// Globs, because each command also has a hidden macro that `generate_handler!` looks up here.
pub use llm::*;
pub use media::*;
pub use notes::*;
pub use pins::*;
pub use settings::*;
pub use speech::*;
pub use sync::*;
pub use windows::*;

#[cfg(feature = "renderer")]
pub mod audio;
pub mod config;
pub mod core;
#[cfg(feature = "renderer")]
pub mod render;
#[cfg(feature = "renderer")]
pub mod tui;

// The renderer can insert the analyzed score directly into its ECS world.
#[cfg(feature = "renderer")]
impl bevy::prelude::Resource for core::midi::MidiSong {}

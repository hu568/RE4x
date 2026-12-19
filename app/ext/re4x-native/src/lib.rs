//! RE4x SD Enhance native core.
//!
//! A TSX app (NSH) with this Rust nshm in `ext/`: the Rust side validates parameters,
//! runs the engine/ffmpeg pipelines, watches tasks, owns temp/log files and the
//! Windows dialogs. TSX only talks to the typed `Re4x` module below.

pub mod api;
pub mod api_types;
pub mod cache;
pub mod dialogs;
pub mod engine;
pub mod ffmpeg;
pub mod logging;
pub mod models;
pub mod naming;
pub mod params;
pub mod paths;
pub mod pipeline;
pub mod process;
pub mod system;
pub mod task;

use nsh_core::prelude::*;

/// What the TSX app imports from `re4x-native`.
#[native_module("re4x-native")]
fn native(registry: &mut Registry) {
    registry.module::<api::Re4x>();
}


//! Modular annotation subsystem for PDFs and images.

pub mod bbox;
pub mod bubble;
pub mod clipboard;
pub mod color;
pub mod geometry;
pub mod history;
pub mod hit_test;
pub mod image_store;
pub mod interaction;
pub mod model;
pub mod paths;
pub mod pdf_sync;
pub mod plate;
pub mod rasterize;
pub mod render;
pub mod state;
pub mod tool;
pub mod ui;

pub use state::{AnnotationMessage, AnnotationState};

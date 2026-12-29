//! The integration tests of the audio crate, built as one test binary: every file is a module.

#[macro_use]
mod common;

mod analysis;
mod caf;
mod decode;
mod device;
mod dsp;
mod gapless;
mod library;
mod native_formats;
mod speed;
mod transport;

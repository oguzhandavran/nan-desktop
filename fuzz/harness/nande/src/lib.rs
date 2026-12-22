//! nande's module tree as a library, so the cargo-fuzz targets can call
//! `nande::fuzz` (built by build.rs from nande/src/main.rs). Compiled only
//! with `--cfg fuzzing`, which cargo-fuzz sets.
#![allow(warnings, clippy::all)]

include!(concat!(env!("OUT_DIR"), "/root.rs"));

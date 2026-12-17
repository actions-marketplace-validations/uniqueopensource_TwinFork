//! Only for reproducible, isolated test processes. Never use for key generation.
pub const LIBRARY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/clock.bin"));

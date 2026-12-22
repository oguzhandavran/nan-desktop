#![no_main]
// nande::fuzz::config_toml: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nande_harness::fuzz::config_toml(data));

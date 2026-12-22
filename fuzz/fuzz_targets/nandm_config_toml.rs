#![no_main]
// nandm::fuzz::config_toml: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nandm_harness::fuzz::config_toml(data));

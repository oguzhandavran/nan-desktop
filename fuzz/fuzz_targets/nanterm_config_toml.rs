#![no_main]
// nanterm::fuzz::config_toml: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nanterm_harness::fuzz::config_toml(data));

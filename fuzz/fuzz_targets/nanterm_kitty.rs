#![no_main]
// nanterm::fuzz::kitty: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nanterm_harness::fuzz::kitty(data));

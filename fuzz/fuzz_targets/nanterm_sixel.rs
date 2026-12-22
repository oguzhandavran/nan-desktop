#![no_main]
// nanterm::fuzz::sixel: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nanterm_harness::fuzz::sixel(data));

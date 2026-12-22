#![no_main]
// nanterm::fuzz::graphics_stream: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nanterm_harness::fuzz::graphics_stream(data));

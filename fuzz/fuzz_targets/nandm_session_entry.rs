#![no_main]
// nandm::fuzz::session_entry: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nandm_harness::fuzz::session_entry(data));

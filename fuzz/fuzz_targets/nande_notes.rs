#![no_main]
// nande::fuzz::notes: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nande_harness::fuzz::notes(data));

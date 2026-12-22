#![no_main]
// nande::fuzz::desktop_entry: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nande_harness::fuzz::desktop_entry(data));

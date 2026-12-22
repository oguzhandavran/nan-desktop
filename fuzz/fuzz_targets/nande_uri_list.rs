#![no_main]
// nande::fuzz::uri_list: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nande_harness::fuzz::uri_list(data));

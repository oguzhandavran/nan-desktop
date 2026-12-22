#![no_main]
// nande::fuzz::daily_epub: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nande_harness::fuzz::daily_epub(data));

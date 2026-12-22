#![no_main]
// nande::fuzz::reminders: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nande_harness::fuzz::reminders(data));

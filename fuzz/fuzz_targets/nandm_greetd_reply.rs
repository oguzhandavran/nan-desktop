#![no_main]
// nandm::fuzz::greetd_reply: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nandm_harness::fuzz::greetd_reply(data));

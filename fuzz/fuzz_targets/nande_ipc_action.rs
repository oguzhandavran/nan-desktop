#![no_main]
// nande::fuzz::ipc_action: must not panic on any input.
libfuzzer_sys::fuzz_target!(|data: &[u8]| nande_harness::fuzz::ipc_action(data));

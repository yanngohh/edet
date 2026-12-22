#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| edet_fuzz::pass_bytes(data));

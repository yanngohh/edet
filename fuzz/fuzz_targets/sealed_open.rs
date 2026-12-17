#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| edet_fuzz::sealed_open(data));

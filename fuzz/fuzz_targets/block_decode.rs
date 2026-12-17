#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| edet_fuzz::block_decode(data));

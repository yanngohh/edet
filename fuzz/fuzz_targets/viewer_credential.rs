#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| edet_fuzz::viewer_credential(data));

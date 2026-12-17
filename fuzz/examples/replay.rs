//! Run one target over files, on a stable compiler and with a backtrace: how a
//! crash a fuzz run saved is read (`just fuzz-replay TARGET FILE...`).
//! `EDET_FUZZ_TRACE=1` prints each step of `apply_sequence` and `apply_structured`
//! and its answer.

fn main() {
    let mut args = std::env::args().skip(1);
    let target = args.next().expect("a target name");
    let body = edet_fuzz::TARGETS
        .iter()
        .find(|t| t.0 == target)
        .unwrap_or_else(|| {
            panic!("{target} is not a target: {:?}", edet_fuzz::TARGETS.iter().map(|t| t.0).collect::<Vec<_>>())
        })
        .1;
    let files: Vec<String> = args.collect();
    assert!(!files.is_empty(), "no file to run {target} over");
    for file in files {
        let bytes = std::fs::read(&file).unwrap_or_else(|e| panic!("{file}: {e}"));
        body(&bytes);
        println!("{target} {file}: ok ({} bytes)", bytes.len());
    }
}

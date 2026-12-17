//! Write the seed inputs under `fuzz/seeds/` (`just fuzz-seeds`).

fn main() {
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("seeds");
    let written = edet_fuzz::seeds::write_all(&root).expect("seeds written");
    println!("{written} seeds under {}", root.display());
}

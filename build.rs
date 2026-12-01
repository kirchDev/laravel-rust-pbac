fn main() {
    // `migrations!` embeds the directory at compile time; without this, Cargo would not notice a
    // migration file being added.
    println!("cargo::rerun-if-changed=database/migrations");
}

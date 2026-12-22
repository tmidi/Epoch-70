fn main() {
    // `sqlx::migrate!` embeds the migrations, and stable Rust does not otherwise
    // rebuild when a file is added to the directory.
    println!("cargo:rerun-if-changed=migrations");
}

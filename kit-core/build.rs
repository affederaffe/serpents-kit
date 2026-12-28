fn main() {
    // `embed_migrations!` cannot tell cargo that a new migration was added.
    println!("cargo:rerun-if-changed=migrations");
}

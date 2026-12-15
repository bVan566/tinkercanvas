// Tells applications where the engine's shared Slint components and Windows
// application manifest are: `DEP_TINKERCANVAS_ENGINE_UI` and `..._MANIFEST`.
fn main() {
    let dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    println!("cargo:ui={}", dir.join("ui").display());
    println!("cargo:manifest={}", dir.join("assets").join("app.manifest").display());
}

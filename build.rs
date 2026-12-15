use std::collections::HashMap;
use std::path::PathBuf;

fn main() {
    // The engine's shared Slint components are imported as "@engine/...".
    let ui = PathBuf::from(std::env::var("DEP_TINKERCANVAS_ENGINE_UI").expect("engine UI path"));
    let config = slint_build::CompilerConfiguration::new().with_library_paths(HashMap::from([("engine".into(), ui)]));
    slint_build::compile_with_config("ui/widgets.slint", config).expect("Slint UI failed to compile");

    // Declares Windows 10/11 compatibility (required for layered child windows)
    // and per-monitor DPI awareness.
    let manifest = std::env::var("DEP_TINKERCANVAS_ENGINE_MANIFEST").expect("engine manifest path");
    println!("cargo:rerun-if-changed={manifest}");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{manifest}");
}

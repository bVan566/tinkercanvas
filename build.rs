use std::collections::HashMap;
use std::path::{Path, PathBuf};

fn main() {
    // The engine's shared Slint components are imported as "@engine/...".
    let ui = PathBuf::from(std::env::var("DEP_TINKERCANVAS_ENGINE_UI").expect("engine UI path"));
    let config = slint_build::CompilerConfiguration::new().with_library_paths(HashMap::from([("engine".into(), ui)]));
    slint_build::compile_with_config("ui/widgets.slint", config).expect("Slint UI failed to compile");

    // Declares Windows 10/11 compatibility (required for layered child windows)
    // and per-monitor DPI awareness.
    let manifest = std::env::var("DEP_TINKERCANVAS_ENGINE_MANIFEST").expect("engine manifest path");
    println!("cargo:rerun-if-changed={manifest}");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{manifest}");

    // The program file's icon (the tray's three bars in the default accent) and
    // its name and version, for Explorer, the Start menu, Task Manager and
    // Settings > Apps > Startup. Needs the Windows SDK's resource compiler.
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let Some(rc) = resource_compiler() else {
        println!("cargo:warning=Windows SDK resource compiler not found; the program file has no icon");
        return;
    };
    std::fs::write(out.join("tinkercanvas.ico"), ico(&[16, 20, 24, 32, 40, 48, 64, 256])).unwrap();
    std::fs::write(out.join("tinkercanvas.rc"), resources("tinkercanvas.ico", "TinkerCanvas", "tinkercanvas")).unwrap();
    let ok = std::process::Command::new(rc)
        .current_dir(&out)
        .args(["/nologo", "/fo", "tinkercanvas.res", "tinkercanvas.rc"])
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        println!("cargo:rustc-link-arg-bin=tinkercanvas={}", out.join("tinkercanvas.res").display());
    } else {
        println!("cargo:warning=resource compiler failed; the program file has no icon");
    }
}

/// An icon and a version resource.
fn resources(icon: &str, product: &str, file: &str) -> String {
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let numbers = version.split(['.', '-']).take(3).collect::<Vec<_>>().join(",");
    format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "bVan!"
      VALUE "FileDescription", "{product}"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "{file}"
      VALUE "LegalCopyright", "Copyright (c) 2026 bVan!. MIT License."
      VALUE "OriginalFilename", "{file}.exe"
      VALUE "ProductName", "{product}"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    )
}

/// The newest x64 rc.exe in the Windows 10/11 SDK.
fn resource_compiler() -> Option<PathBuf> {
    let bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let mut versions: Vec<_> = std::fs::read_dir(bin).ok()?.flatten().map(|e| e.path()).collect();
    versions.sort();
    versions.into_iter().rev().map(|v| v.join(r"x64\rc.exe")).find(|rc| rc.exists())
}

/// The tray's three bars (see the engine's `tray::draw_icon`), smoothed, in
/// the default accent, as straight-alpha BGRA.
fn bars(size: u32) -> Vec<[u8; 4]> {
    const SAMPLES: u32 = 4;
    const ACCENT: [u8; 3] = [0x6c, 0xb6, 0xff];
    let bars = [(3.0, 12.0), (7.0, 8.0), (11.0, 14.0)]; // top, right edge, in 16ths
    let u = size as f32 / 16.0;
    let mut out = Vec::with_capacity((size * size) as usize);
    for py in 0..size {
        for px in 0..size {
            let mut cover = 0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let x = (px as f32 + (sx as f32 + 0.5) / SAMPLES as f32) / u;
                    let y = (py as f32 + (sy as f32 + 0.5) / SAMPLES as f32) / u;
                    cover += bars
                        .iter()
                        .any(|&(top, right): &(f32, f32)| (top..top + 2.5).contains(&y) && (2.0..right).contains(&x))
                        as u32;
                }
            }
            let a = (cover * 255 / (SAMPLES * SAMPLES)) as u8;
            out.push([ACCENT[2], ACCENT[1], ACCENT[0], a]);
        }
    }
    out
}

/// An .ico with one 32-bit image per size.
fn ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| bitmap(s)).collect();
    let mut file = Vec::new();
    file.extend([0u16, 1, sizes.len() as u16].iter().flat_map(|v| v.to_le_bytes()));
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (s, image) in sizes.iter().zip(&images) {
        let side = if *s >= 256 { 0 } else { *s as u8 };
        file.extend([side, side, 0, 0]);
        file.extend(1u16.to_le_bytes());
        file.extend(32u16.to_le_bytes());
        file.extend((image.len() as u32).to_le_bytes());
        file.extend(offset.to_le_bytes());
        offset += image.len() as u32;
    }
    images.iter().for_each(|i| file.extend(i));
    file
}

/// A bottom-up BGRA bitmap with an empty AND mask.
fn bitmap(size: u32) -> Vec<u8> {
    let pixels = bars(size);
    let mut b = Vec::new();
    for v in [40u32, size, size * 2] {
        b.extend(v.to_le_bytes());
    }
    b.extend(1u16.to_le_bytes());
    b.extend(32u16.to_le_bytes());
    b.extend([0u8; 24]);
    for row in pixels.chunks(size as usize).rev() {
        row.iter().for_each(|p| b.extend(p));
    }
    let mask_row = (size.div_ceil(32) * 4) as usize;
    b.extend(vec![0u8; mask_row * size as usize]);
    b
}

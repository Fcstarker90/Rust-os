//! Rasterize `shell_ui/assets/svg/{colored,fluent}/*.svg` to exact
//! 1:1 PNG sizes in `shell_ui/assets/icons/{name}-{size}.png` using
//! resvg (real antialiased vector rendering -- never PIL drawing).
//!
//! Colored app icons (hand-authored Fluent-style SVGs with gradients)
//! are rasterized at 48/32/24/16 px. Monochrome Fluent UI System
//! Icons (MIT, microsoft/fluentui-system-icons) are recolored from
//! their dark `#212121` source to light `#E8EAF0` for the dark theme
//! and rasterized at 24/16 px. Slint never scales icons at runtime:
//! every `@image-url` in ui/main.slint references the exact pixel size
//! the widget displays.
//!
//! Run from repo root:  cargo run --offline --release --manifest-path tools/icon_raster/Cargo.toml

use std::fs;
use std::path::Path;

const OUT_DIR: &str = "shell_ui/assets/icons";

fn rasterize(svg: &str, name: &str, size: u32) -> Result<(), String> {
    let tree = usvg::Tree::from_str(svg, &usvg::Options::default())
        .map_err(|e| format!("{name}: parse: {e}"))?;
    let src = tree.size();
    if src.width() <= 0.0 || src.height() <= 0.0 {
        return Err(format!("{name}: bad source size {src:?}"));
    }
    let scale = size as f32 / src.width();
    let mut pixmap =
        tiny_skia::Pixmap::new(size, size).ok_or_else(|| format!("{name}: pixmap alloc"))?;
    let transform = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let png = pixmap.encode_png().map_err(|e| format!("{name}: png: {e}"))?;
    let path = format!("{OUT_DIR}/{name}-{size}.png");
    fs::write(&path, &png).map_err(|e| format!("{path}: {e}"))?;
    Ok(())
}

fn run_dir(dir: &str, sizes: &[u32], recolor: bool) -> Result<usize, String> {
    let mut made = 0;
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| format!("{dir}: {e}"))?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "svg"))
        .collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .ok_or_else(|| format!("{path:?}: bad name"))?
            .to_string();
        let mut svg = fs::read_to_string(&path).map_err(|e| format!("{path:?}: {e}"))?;
        if recolor {
            // Genuine Fluent paths stay untouched except the dark-theme
            // foreground swap (source icons are drawn in #212121).
            svg = svg.replace("#212121", "#E8EAF0");
        }
        for &size in sizes {
            rasterize(&svg, &name, size)?;
            made += 1;
            println!("icon -> {name}-{size}.png");
        }
    }
    Ok(made)
}

fn main() -> Result<(), String> {
    let root = std::env::current_dir().map_err(|e| format!("cwd: {e}"))?;
    let svg_dir = root.join("shell_ui/assets/svg");
    if !svg_dir.is_dir() {
        return Err(format!("run from repo root (missing {})", svg_dir.display()));
    }
    fs::create_dir_all(OUT_DIR).map_err(|e| format!("{OUT_DIR}: {e}"))?;
    let mut total = 0;
    // Colored: 48 desktop / 52 dock Large / 44 dock Standard /
    // 36 dock Compact / 32 Start / 24 / 22 Start-btn / 16 chrome.
    total += run_dir(
        &svg_dir.join("colored").to_string_lossy(),
        &[52, 48, 44, 36, 32, 24, 22, 16],
        false,
    )?;
    // Fluent monochrome: 32 Start / 24 / 16 chrome / 14 search capsule.
    total += run_dir(
        &svg_dir.join("fluent").to_string_lossy(),
        &[32, 24, 16, 14],
        true,
    )?;
    println!("done: {total} icons");
    let _ = Path::new(OUT_DIR);
    Ok(())
}

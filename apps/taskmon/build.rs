//! The icon and version resource (`hypertask.rc`), and the locale files.
//!
//! `locales/<code>.json` (interface translations, `{"<id>": "text"}`) embedded as `LOCALES: &[(code, json)]`, sorted by
//! code, as rustyfiles' rf-app does. Files starting with "_" are not locales.

fn main() {
    // Rust-OS port: skip the Windows .rc/icon resource embedding
    // (embed-resource needs the SDK resource compiler, absent here);
    // locales still embed exactly as upstream.
    locales();
}

/// The icon and the name Windows shows for the program, as rustyfiles' rf-app embeds its own. The .rc says 0.1.0 as
/// a placeholder: the crate's version is written into a copy in OUT_DIR.
fn resources() {
    println!("cargo:rerun-if-changed=hypertask.rc");
    println!("cargo:rerun-if-changed=assets/hypertask.ico");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ver = std::env::var("CARGO_PKG_VERSION").unwrap();
    let nums: Vec<u32> = ver.split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect();
    let commas = format!(
        "{},{},{},0",
        nums.first().unwrap_or(&0),
        nums.get(1).unwrap_or(&0),
        nums.get(2).unwrap_or(&0)
    );
    let assets = out.join("assets");
    let _ = std::fs::create_dir_all(&assets);
    std::fs::copy(dir.join("assets/hypertask.ico"), assets.join("hypertask.ico")).expect("copy the icon");
    let text = std::fs::read_to_string(dir.join("hypertask.rc"))
        .expect("read hypertask.rc")
        .replace("0,1,0,0", &commas)
        .replace("\"0.1.0\"", &format!("\"{ver}\""));
    let copy = out.join("hypertask.rc");
    std::fs::write(&copy, text).expect("write hypertask.rc");
    embed_resource::compile(&copy, embed_resource::NONE)
        .manifest_optional()
        .expect("embed the resources");
}

fn locales() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("locales");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut found: Vec<(String, std::path::PathBuf)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| {
            let code = p.file_stem()?.to_str()?.to_string();
            (!code.starts_with('_')).then_some((code, p))
        })
        .collect();
    found.sort();
    let mut out = String::from("pub static LOCALES: &[(&str, &str)] = &[\n");
    for (code, path) in &found {
        println!("cargo:rerun-if-changed={}", path.display());
        out.push_str(&format!("    ({code:?}, include_str!({:?})),\n", path.display().to_string()));
    }
    out.push_str("];\n");
    let dest = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("locales.rs");
    std::fs::write(dest, out).unwrap();
}

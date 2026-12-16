use std::{env, fs, path::PathBuf};

fn emit_shipped_shaders() {
    println!("cargo:rerun-if-changed=shaders-076.txt");
    let mut names: Vec<String> = include_str!("shaders-076.txt").lines().map(str::to_owned).collect();
    names.sort();
    names.dedup();

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let mut code = String::from("pub(crate) const SHIPPED_SHADERS: &[&str] = &[\n");
    for name in &names {
        code.push_str(&format!("    {name:?},\n"));
    }
    code.push_str("];\n");
    fs::write(out_dir.join("shipped_shaders.rs"), code).unwrap();
}

fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    // Release identity checked by scripts/build-release.ps1 (see apps/larp/build.rs).
    println!("cargo:rerun-if-env-changed=VODKA_BUILD_ID");
    let id = env::var("VODKA_BUILD_ID").ok().filter(|v| !v.is_empty());
    println!("cargo:rustc-env=VODKA_BUILD_ID={}", id.as_deref().unwrap_or("dev"));
    emit_shipped_shaders();
    tauri_build::build();
}

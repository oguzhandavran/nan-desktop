// Shared by the harness build scripts (include!d): turn a binary crate's
// main.rs into a library root. Every `mod x;` gets an absolute #[path] so
// the module files compile unchanged, `crate::` still means the crate
// root, and the `fuzz` module becomes public for the fuzz targets.

fn generate(main_rs: &str) {
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let main = manifest.join(main_rs).canonicalize().expect("main.rs of the crate under test");
    let dir = main.parent().unwrap().to_path_buf();
    println!("cargo:rerun-if-changed={}", main.display());
    let text = std::fs::read_to_string(&main).unwrap();
    let mut out = String::new();
    for line in text.lines() {
        let t = line.trim_start();
        // inner attributes and docs are only allowed at the very top of a file
        if t.starts_with("//!") || t.starts_with("#![") {
            continue;
        }
        let module = t.strip_prefix("pub ").unwrap_or(t).strip_prefix("mod ").and_then(|r| r.strip_suffix(';'));
        match module {
            Some(name) if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => {
                let file = dir.join(format!("{name}.rs"));
                let path = if file.exists() { file } else { dir.join(name).join("mod.rs") };
                println!("cargo:rerun-if-changed={}", path.display());
                let vis = if name == "fuzz" { "pub " } else { "" };
                out.push_str(&format!("#[path = {:?}]\n{vis}mod {name};\n", path.display().to_string()));
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    let dest = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("root.rs");
    std::fs::write(dest, out).unwrap();
}

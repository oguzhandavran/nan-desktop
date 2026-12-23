// Shared by the harness build scripts (include!d): turn a binary crate's
// main.rs into a library root. Every `mod x;` gets an absolute #[path] so
// the module files compile unchanged, `crate::` still means the crate
// root, and the `fuzz` module becomes public for the fuzz targets.
//
// A file loaded through #[path] counts as a mod.rs file, so its own
// `mod y;` would be looked up next to it instead of in its folder
// (src/editor.rs -> src/y.rs, not src/editor/y.rs). Module files that
// declare submodules are therefore copied to OUT_DIR with the same
// absolute #[path] rewrite, recursively.

fn generate(main_rs: &str) {
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let main = manifest.join(main_rs).canonicalize().expect("main.rs of the crate under test");
    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let dir = main.parent().unwrap().to_path_buf();
    let out = rewrite(&main, &dir, &out_dir, "", true);
    std::fs::write(out_dir.join("root.rs"), out).unwrap();
}

/// `file`'s text with every `mod x;` pointing at an absolute path; `child_dir`
/// is where its submodules live; `prefix` names the copies in OUT_DIR.
fn rewrite(
    file: &std::path::Path,
    child_dir: &std::path::Path,
    out_dir: &std::path::Path,
    prefix: &str,
    root: bool,
) -> String {
    println!("cargo:rerun-if-changed={}", file.display());
    let text = std::fs::read_to_string(file).unwrap();
    let mut out = String::new();
    for line in text.lines() {
        let t = line.trim_start();
        // inner attributes and docs are only allowed at the very top of a
        // file; the root is include!d, so they go there
        if root && (t.starts_with("//!") || t.starts_with("#![")) {
            continue;
        }
        let (vis, rest) = match t.strip_prefix("pub ") {
            Some(r) => ("pub ", r),
            None => ("", t),
        };
        let module = rest.strip_prefix("mod ").and_then(|r| r.strip_suffix(';'));
        match module {
            Some(name) if name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => {
                let flat = child_dir.join(format!("{name}.rs"));
                let (path, grand_dir) = if flat.exists() {
                    (flat, child_dir.join(name))
                } else {
                    (child_dir.join(name).join("mod.rs"), child_dir.join(name))
                };
                let src = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                let has_children = src.lines().any(|l| {
                    let l = l.trim_start();
                    let l = l.strip_prefix("pub ").unwrap_or(l);
                    l.starts_with("mod ") && l.ends_with(';')
                });
                let target = if has_children {
                    let copy_name = format!("{prefix}{name}");
                    let body = rewrite(&path, &grand_dir, out_dir, &format!("{copy_name}__"), false);
                    let copy = out_dir.join(format!("{copy_name}.rs"));
                    std::fs::write(&copy, body).unwrap();
                    copy
                } else {
                    println!("cargo:rerun-if-changed={}", path.display());
                    path
                };
                let vis = if root { if name == "fuzz" { "pub " } else { "" } } else { vis };
                out.push_str(&format!("#[path = {:?}]\n{vis}mod {name};\n", target.display().to_string()));
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

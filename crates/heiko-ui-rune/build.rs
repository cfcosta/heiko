use std::{
    env,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

fn main() {
    let manifest_dir = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set"),
    );
    let src_dir = manifest_dir.join("../../client/default/src");
    println!("cargo:rerun-if-changed=../../client/default/src");

    let mut entries: Vec<(String, String)> = fs::read_dir(&src_dir)
        .unwrap_or_else(|err| {
            panic!("failed to read {}: {err}", src_dir.display())
        })
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if !path.is_file()
                || path.extension().and_then(|e| e.to_str()) != Some("luau")
            {
                return None;
            }
            let file_name = path.file_name()?.to_str()?.to_owned();
            let stem = path.file_stem()?.to_str()?.to_owned();
            Some((stem, file_name))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    assert!(
        !entries.is_empty(),
        "no .luau files found in {}",
        src_dir.display()
    );

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set"));
    let out_file = out_dir.join("embedded_client_ui.rs");
    let mut file = fs::File::create(&out_file).unwrap_or_else(|err| {
        panic!("failed to create {}: {err}", out_file.display())
    });

    writeln!(
        file,
        "/// Compile-time embedded `client/default/src/*.luau` modules keyed by stem."
    )
    .unwrap();
    writeln!(
        file,
        "pub fn embedded_client_modules() -> std::collections::BTreeMap<String, String> {{"
    )
    .unwrap();
    writeln!(
        file,
        "    let mut modules = std::collections::BTreeMap::new();"
    )
    .unwrap();

    for (stem, file_name) in &entries {
        let rel = Path::new("../../client/default/src").join(file_name);
        println!("cargo:rerun-if-changed={}", rel.display());
        writeln!(
            file,
            "    modules.insert({stem:?}.to_owned(), include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/../../client/default/src/{file_name}\")).to_owned());"
        )
        .unwrap();
    }

    writeln!(file, "    modules").unwrap();
    writeln!(file, "}}").unwrap();
}

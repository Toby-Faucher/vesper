//! On Windows, puts the app icon into Vesper.exe (package/windows/vesper.rc). Verified by CI only.
//! Writes `twemoji.rs` into OUT_DIR: every Twemoji picture in `assets/twemoji` (`scripts/fetch-twemoji.sh --desktop`),
//! sorted by file name, as `include_bytes!`. Without the folder the list is empty and the app draws emoji as text.

fn twemoji() {
    // The folder is always there (assets/README.md), so a first fetch is seen without a build script run every time.
    println!("cargo:rerun-if-changed=assets");
    let dir = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"))
        .join("assets/twemoji");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map(|d| {
            d.filter_map(|e| e.ok()?.file_name().into_string().ok())
                .filter_map(|n| n.strip_suffix(".png").map(str::to_string))
                // Only the names Twemoji uses: hex code points joined by `-`.
                .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let mut out = String::from(
        "/// Twemoji 72 px pictures by file name (code points in hex, joined by `-`), sorted.\n\
         pub static TWEMOJI: &[(&str, &[u8])] = &[\n",
    );
    for n in &names {
        out.push_str(&format!(
            "    (\"{n}\", include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/assets/twemoji/{n}.png\"))),\n"
        ));
    }
    out.push_str("];\n");
    let to = std::path::Path::new(&std::env::var("OUT_DIR").expect("out dir")).join("twemoji.rs");
    std::fs::write(to, out).expect("write twemoji.rs");
}

fn main() {
    twemoji();
    println!("cargo:rerun-if-changed=package/windows/vesper.rc");
    println!("cargo:rerun-if-changed=package/windows/vesper.ico");
    #[cfg(windows)]
    if let Err(e) = embed_resource::compile("package/windows/vesper.rc", embed_resource::NONE)
        .manifest_required()
    {
        panic!("the icon resource did not compile: {e}");
    }
}

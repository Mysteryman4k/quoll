fn main() {
    // The installer shows its own version as Quoll's, so the two must be the same.
    let quoll = std::fs::read_to_string("../Cargo.toml").expect("Quoll's Cargo.toml");
    let version = quoll
        .lines()
        .find_map(|line| line.strip_prefix("version = "));
    let version = version.expect("Quoll has a version").trim_matches('"');
    assert_eq!(version, env!("CARGO_PKG_VERSION"), "raise both versions");
    println!("cargo:rerun-if-changed=../Cargo.toml");
    // The browser is packed inside the installer, so it must be built first.
    let quoll =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/release/quoll.exe");
    let quoll = std::env::var("QUOLL_EXE").map_or(quoll, Into::into);
    assert!(quoll.exists(), "build Quoll first: cargo build --release");
    println!("cargo:rustc-env=QUOLL_EXE={}", quoll.display());
    println!("cargo:rerun-if-env-changed=QUOLL_EXE");
    println!("cargo:rerun-if-changed={}", quoll.display());
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon("../assets/quoll.ico");
    resource.set("ProductName", "Quoll");
    resource.set("FileDescription", "Quoll Setup");
    resource.compile().expect("the icon could not be added");
}

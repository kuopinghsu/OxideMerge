//! Embeds the version details that Explorer shows in the file properties.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../Cargo.toml");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest = std::fs::read_to_string("../Cargo.toml").expect("OxideMerge's Cargo.toml");
    let version = manifest
        .lines()
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
        .expect("the version of OxideMerge");
    let mut number = 0;
    for part in version.split('.').chain(std::iter::repeat("0")).take(4) {
        number = number << 16 | part.parse::<u64>().unwrap_or(0);
    }
    let mut resource = winresource::WindowsResource::new();
    resource.set("ProductName", "OxideMerge");
    resource.set("FileDescription", "OxideMerge for the command line");
    resource.set("OriginalFilename", "oxidemerge.com");
    resource.set("LegalCopyright", "MIT License");
    resource.set("FileVersion", version);
    resource.set("ProductVersion", version);
    resource.set_version_info(winresource::VersionInfo::FILEVERSION, number);
    resource.set_version_info(winresource::VersionInfo::PRODUCTVERSION, number);
    // Checking for Windows from another system has no resource compiler.
    if let Err(err) = resource.compile() {
        println!("cargo:warning=The version details were not embedded: {err}");
    }
}

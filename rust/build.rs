mod build_bridge;
#[path = "windows/icon.rs"]
mod icon;

fn main() {
    build_bridge::prepare();
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=windows/icon.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let dir = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let ico = std::fs::File::create(dir.join("selector.ico")).unwrap();
    icon::write(ico).expect("build application icon");
    let rc = dir.join("selector.rc");
    let version = env!("CARGO_PKG_VERSION");
    let revision = env!("CARGO_PKG_VERSION_PRE")
        .rsplit('.')
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or_default();
    let numeric = format!(
        "{},{},{},{}",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
        revision
    );
    let (description, name) = if std::env::var_os("CARGO_FEATURE_WINDOWED").is_some() {
        ("MCA Selector", "MCA Selector.exe")
    } else {
        ("MCA Selector CLI", "mca-selector-cli.exe")
    };
    let flags = if env!("CARGO_PKG_VERSION_PRE").is_empty() {
        0
    } else {
        2
    };
    std::fs::write(
        &rc,
        format!(
            r#"
1 ICON "selector.ico"
1 VERSIONINFO
    FILEVERSION {numeric}
    PRODUCTVERSION {numeric}
    FILEFLAGSMASK 0x3fL
    FILEFLAGS {flags}
    FILEOS 0x40004L
    FILETYPE 1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "ProductName", "MCA Selector\0"
            VALUE "FileDescription", "{description}\0"
            VALUE "OriginalFilename", "{name}\0"
            VALUE "FileVersion", "{version}\0"
            VALUE "ProductVersion", "{version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#
        ),
    )
    .expect("write Windows resource script");
    embed_resource::compile_for(
        rc,
        ["mca-selector"],
        embed_resource::ParamsIncludeDirs([dir]),
    )
    .manifest_required()
    .expect("compile Windows resources");
}

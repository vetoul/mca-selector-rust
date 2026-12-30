//! Optional ahead-of-time compilation of the small Groovy protocol adapter.
//! No Java installation or reference JAR is needed for ordinary Cargo builds.
use sha2::{Digest, Sha256};
use std::{env, fmt::Write, fs, path::PathBuf, process::Command};

const REFERENCE: &str = "8e35eaa6a5119ce711b53530c22aaac531332e8fdffda2357d16eb6f52327267";
#[path = "src/bridge_files.rs"]
mod files;

pub fn prepare() {
    println!("cargo:rustc-check-cfg=cfg(precompiled_groovy)");
    println!("cargo:rerun-if-changed=build_bridge.rs");
    println!("cargo:rerun-if-changed=src/bridge.groovy");
    println!("cargo:rerun-if-changed=src/bridge_path.groovy");
    println!("cargo:rerun-if-changed=src/bridge_files.rs");
    println!("cargo:rerun-if-changed=src/web_color.groovy");
    println!("cargo:rerun-if-changed=src/bridge_loader.groovy");
    println!("cargo:rerun-if-env-changed=MCA_SELECTOR_BRIDGE_JAR");
    let Some(path) = env::var_os("MCA_SELECTOR_BRIDGE_JAR").map(PathBuf::from) else {
        return;
    };
    assert!(
        path.is_absolute(),
        "MCA_SELECTOR_BRIDGE_JAR must be absolute"
    );
    println!("cargo:rerun-if-changed={}", path.display());
    println!("cargo:rerun-if-env-changed=JAVA_HOME");

    // Compile only against the pinned 2.9 distribution. Pass the exact bytes
    // checked here to Java, never a user path or a list of classpath entries.
    let reference = fs::read(path).expect("read MCA_SELECTOR_BRIDGE_JAR");
    let mut hash = String::with_capacity(64);
    for byte in Sha256::digest(&reference) {
        write!(hash, "{byte:02x}").unwrap();
    }
    assert_eq!(hash, REFERENCE, "Expected MCA Selector 2.9");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let work = tempfile::tempdir_in(&out).expect("create Groovy compilation directory");
    fs::write(work.path().join("reference.jar"), reference).unwrap();
    fs::write(work.path().join("bridge.groovy"), files::SOURCE).unwrap();
    let classes = work.path().join("classes");
    fs::create_dir(&classes).unwrap();
    let java = env::var_os("JAVA_HOME")
        .map(|home| PathBuf::from(home).join("bin").join("java"))
        .unwrap_or_else(|| PathBuf::from("java"));
    let status = Command::new(java)
        .current_dir(work.path())
        .args([
            "-Dgroovy.target.bytecode=21",
            "-cp",
            "reference.jar",
            "groovy.ui.GroovyMain",
            "-e",
            include_str!("src/bridge_loader.groovy"),
        ])
        .status()
        .expect("run Java 21+ to compile the Groovy adapter");
    assert!(status.success(), "Groovy adapter compilation failed");
    // Catch accidental closure classes and incompatible bytecode before
    // embedding the worker and its helpers.
    assert_eq!(
        fs::read_dir(&classes).unwrap().count(),
        files::CLASS_FILES.len()
    );
    for class in files::CLASS_FILES {
        let bytes = fs::read(classes.join(class)).unwrap();
        assert!(bytes.starts_with(&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 65]));
        fs::write(out.join(class), bytes).unwrap();
    }
    println!("cargo:rustc-cfg=precompiled_groovy");
}

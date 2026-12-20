use std::env;

fn main() {
    let vars = [
        ("SLV_VERSION", "777.77.77"),
        ("SLV_COMMIT_DATE", ""),
        ("SLV_FULL_COMMIT", ""),
        ("SLV_RELEASE_URL", ""),
    ];

    println!("cargo:rerun-if-changed=build.rs");
    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());
    let rustc_version = std::process::Command::new(rustc)
        .arg("--version")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().replace("rustc ", ""))
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=SLV_RUST_VERSION={rustc_version}");
    for (name, default) in vars {
        println!("cargo:rerun-if-env-changed={name}");
        let value = env::var(name).unwrap_or_else(|_| default.to_string());
        println!("cargo:rustc-env={name}={value}");
    }
}

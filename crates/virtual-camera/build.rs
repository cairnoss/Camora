fn main() {
    println!("cargo:rerun-if-changed=native/camera.cpp");
    println!("cargo:rerun-if-changed=native/camera.def");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc")
    {
        return;
    }
    let output =
        std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo build directory"));
    let compiler = cc::Build::new().cpp(true).static_crt(true).get_compiler();
    let status = compiler
        .to_command()
        .current_dir(&output)
        .args(["/nologo", "/std:c++20", "/EHsc", "/MT", "/LD", "/O2", "/W4"])
        .arg(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("native/camera.cpp"))
        .args([
            "/Fe:CamoraVirtualCamera.dll",
            "/link",
            "mfplat.lib",
            "mf.lib",
            "mfuuid.lib",
            "ole32.lib",
            "ksuser.lib",
        ])
        .arg(format!(
            "/DEF:{}/native/camera.def",
            env!("CARGO_MANIFEST_DIR")
        ))
        .status()
        .expect("run the MSVC compiler for Camora's Media Foundation camera");
    assert!(
        status.success(),
        "failed to build Camora's Media Foundation camera"
    );
}

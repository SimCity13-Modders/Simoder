//! Compile the Windows SDK's D3D9 COM adapter for the optional automation host.

/// Keep the native renderer adapter out of production builds without the automation feature.
fn main() {
    #[cfg(feature = "game-automation")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=src/d3d9_frame.c");
        cc::Build::new()
            .file("src/d3d9_frame.c")
            .warnings_into_errors(true)
            .compile("simoder_d3d9_frame");
    }
}

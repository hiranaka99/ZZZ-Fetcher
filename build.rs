fn main() {
    println!("cargo:rerun-if-changed=resources/windows.rc");
    println!("cargo:rerun-if-changed=resources/zzz-fetcher.manifest");
    println!("cargo:rerun-if-changed=resources/app-icon.ico");

    // Check the target, not the build host, so cross-compiled Windows executables
    // receive the same mandatory elevation and DPI-awareness manifest.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_resource::compile(
            "resources/windows.rc",
            embed_resource::ParamsIncludeDirs(&["resources"]),
        )
        .manifest_required()
        .expect("Windows resources are required; install the Windows SDK resource compiler");
    }
}

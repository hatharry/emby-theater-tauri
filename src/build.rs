fn build_gst_text_fix() {
    // Builds the webkittextfix GStreamer tracer (see gst/webkittextfix.c) into
    // gst/build/, where tauri.conf.json picks it up as a bundle resource. Must
    // run before tauri_build, which validates that resources exist.
    let src = "gst/webkittextfix.c";
    let out_dir = std::path::Path::new("gst/build");
    let out = out_dir.join("libgstwebkittextfix.so");
    println!("cargo:rerun-if-changed={src}");

    let gst = pkg_config::Config::new()
        .atleast_version("1.20")
        .cargo_metadata(false)
        .probe("gstreamer-1.0")
        .expect(
            "gstreamer-1.0 development files are required (libgstreamer1.0-dev / gstreamer1-devel)",
        );

    std::fs::create_dir_all(out_dir).expect("create gst/build");
    let compiler = cc::Build::new().get_compiler();
    let mut cmd = compiler.to_command();
    cmd.args(["-O2", "-Wall", "-fPIC", "-shared", src, "-o"])
        .arg(&out);
    for inc in &gst.include_paths {
        cmd.arg("-I").arg(inc);
    }
    for dir in &gst.link_paths {
        cmd.arg("-L").arg(dir);
    }
    for lib in &gst.libs {
        cmd.arg(format!("-l{lib}"));
    }
    let status = cmd
        .status()
        .expect("failed to run C compiler for webkittextfix");
    assert!(status.success(), "building gst/webkittextfix.c failed");
}

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        build_gst_text_fix();
    }
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        // Generate ACL permissions (allow-<command>) so the remote Emby URL
        // can invoke these app commands via a capability's `remote` context.
        tauri_build::AppManifest::new().commands(&[
            "discover_servers",
            "wake_on_lan",
            "quit_app",
            "shutdown_system",
            "restart_system",
            "set_layout_mode",
            "cec_poll",
            "cec_set_hdmi_port",
            "cec_devices",
            "cec_set_device",
            "cec_enabled",
            "cec_set_enabled",
        ]),
    ))
    .expect("failed to run tauri-build");
}

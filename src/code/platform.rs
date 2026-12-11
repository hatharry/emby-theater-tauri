//! Hardware detection and the WebKitGTK crash workarounds it selects.

use std::fs;
use std::sync::atomic::AtomicBool;

/// True when the machine has an NVIDIA GPU (vendor 0x10de on the PCI bus, or
/// the proprietary driver loaded). The WebKitGTK crash workarounds below are
/// needed there; on Intel/AMD hardware acceleration works fine and forcing
/// SHM/CPU rendering would only slow things down. Raspberry Pi needs its own
/// workaround (see `is_raspberry_pi`).
pub(crate) fn has_nvidia_gpu() -> bool {
    if fs::metadata("/proc/driver/nvidia/version").is_ok() {
        return true;
    }
    match fs::read_dir("/sys/bus/pci/devices") {
        Ok(devs) => devs.flatten().any(|d| {
            fs::read_to_string(d.path().join("vendor"))
                .map(|v| v.trim().eq_ignore_ascii_case("0x10de"))
                .unwrap_or(false)
        }),
        Err(_) => false,
    }
}

/// True on a Raspberry Pi (device-tree compatible string). Used to select
/// the Pi device profile and the GStreamer feature-rank fix for the broken
/// vc4 stateless HEVC decoder (see lib.rs setup).
pub(crate) fn is_raspberry_pi() -> bool {
    fs::read_to_string("/proc/device-tree/compatible")
        .map(|c| c.contains("raspberrypi"))
        .unwrap_or(false)
}

/// WebKitGTK never prerolls a direct-play file whose embedded text subtitle
/// track has its first cue beyond the demuxer's read-ahead window: its
/// WebKitTextCombiner links the WebVTT encoder only when the first subtitle
/// *buffer* arrives, so the GAP events that would preroll the text sink are
/// dropped and the <video> spins forever (any codec; common with signs-only
/// tracks and long cold opens). The bundled `webkittextfix` GStreamer tracer
/// (gst/webkittextfix.c) performs that link on the pad's CAPS event instead.
/// Loading it only needs the plugin dir + GST_TRACERS in the web process's
/// environment, so this must run before the webview spawns. Respects
/// EMBY_THEATER_NO_TEXTFIX=1 as an opt-out.
pub(crate) fn apply_gst_text_fix(resource_dir: &std::path::Path) {
    if std::env::var_os("EMBY_THEATER_NO_TEXTFIX").is_some() {
        return;
    }
    let plugin_dir = resource_dir.join("gstreamer");
    if !plugin_dir.join("libgstwebkittextfix.so").is_file() {
        return;
    }
    // GStreamer reads GST_PLUGIN_PATH_1_0 *instead of* (not in addition to)
    // GST_PLUGIN_PATH when it is present, and the AppImage's linuxdeploy AppRun
    // always sets the _1_0 form — so prepend to whichever spellings exist to be
    // sure the scan happens anywhere our child web process looks.
    for var in ["GST_PLUGIN_PATH_1_0", "GST_PLUGIN_PATH"] {
        let mut paths = vec![plugin_dir.as_os_str().to_os_string()];
        if let Some(existing) = std::env::var_os(var) {
            paths.extend(std::env::split_paths(&existing).map(|p| p.into_os_string()));
        }
        if let Ok(joined) = std::env::join_paths(paths) {
            std::env::set_var(var, joined);
        }
    }
    let tracers = match std::env::var("GST_TRACERS") {
        Ok(existing) if existing.split(';').any(|t| t.starts_with("webkittextfix")) => existing,
        Ok(existing) if !existing.is_empty() => format!("{existing};webkittextfix"),
        _ => "webkittextfix".to_string(),
    };
    std::env::set_var("GST_TRACERS", tracers);
}

/// Running from an AppImage (AppRun exports APPDIR): applies two host fixes.
///
/// 1) The bundled glib is pinned to the build image's (Ubuntu 24.04,
///    glib 2.80), but GIO still scans the HOST's module directory, where
///    gvfs modules built against a newer glib fail with "undefined symbol:
///    g_variant_builder_init_static" on distros like Ubuntu 26.04. Pointing
///    GIO_MODULE_DIR at the AppDir's own modules (which linuxdeploy's gtk
///    hook already populated) replaces the default search path, so host
///    modules are never loaded. Must run before GTK initialization — GIO
///    scans the module dirs while GTK loads its modules, which happens
///    inside Builder::run, before the setup hook.
///
/// 2) Preload host copies of bundle-shadowed libraries (see
///    apply_bundle_preloads) and let go of linuxdeploy's forced X11
///    backend on Wayland sessions (see apply_native_wayland_backend). All
///    of this must happen before the webview spawns so every WebKit helper
///    process inherits the environment.
pub(crate) fn apply_appimage_workarounds() {
    let Some(appdir) = std::env::var_os("APPDIR") else {
        return;
    };
    let appdir = std::path::PathBuf::from(&appdir);
    for arch in ["x86_64-linux-gnu", "aarch64-linux-gnu"] {
        let modules = appdir.join("usr/lib").join(arch).join("gio/modules");
        if modules.is_dir() && std::env::var_os("GIO_MODULE_DIR").is_none() {
            std::env::set_var("GIO_MODULE_DIR", modules);
            break;
        }
    }
    apply_bundle_preloads(&appdir);
    apply_native_wayland_backend();
}

/// linuxdeploy's AppRun gtk hook unconditionally exports GDK_BACKEND=x11
/// (the tauri#8541 bundled-gtk-era workaround). On this host that choice
/// costs frame rate: video is relayed through XWayland and every scanout
/// copy taxes weak CPUs — a Fedora 45 Celeron J3455 ran the same stream
/// ~8% below real time under X11 (visibly choppy) and at full speed on the
/// native Wayland backend. With the preload above making Wayland EGL work
/// with the bundled libraries, the force is no longer needed: drop it
/// whenever a compositor is registered, so GTK picks Wayland. Set
/// EMBY_THEATER_FORCE_X11=1 to keep the X11 path on misbehaving
/// compositors (no WAYLAND_DISPLAY means plain X11 anyway, nothing to do).
fn apply_native_wayland_backend() {
    if should_drop_x11_force(
        std::env::var_os("EMBY_THEATER_FORCE_X11").is_some(),
        std::env::var_os("WAYLAND_DISPLAY").is_some(),
        std::env::var("GDK_BACKEND").ok().as_deref(),
    ) {
        std::env::remove_var("GDK_BACKEND");
    }
}

fn should_drop_x11_force(
    force_x11: bool,
    wayland_display: bool,
    gdk_backend: Option<&str>,
) -> bool {
    !force_x11 && wayland_display && gdk_backend == Some("x11")
}

/// Libraries that exist both in the bundle and on the host and must be
/// forced to the host copy, group by group (a group applies only when the
/// bundle ships it and the host resolves all of it; a user-set
/// LD_PRELOAD always wins — we do not second-guess it):
///
/// - `libwayland-egl` / `libwayland-client`: Mesa GL drivers on the host
///   dlopen/link these to register their Wayland EGL platform. The AppImage
///   bundles Ubuntu-build copies (pulled in as libwebkit2gtk dependencies
///   by linuxdeploy), and on hosts whose Mesa was built against a newer
///   libwayland (verified Fedora 45) the mixed load leaves glvnd with NO
///   usable EGL display, so WebKit's WebProcess aborts with "Could not
///   create default EGL display: EGL_BAD_PARAMETER" and the page renders
///   white (WebKit respawns it a few times, then gives up). Preloading the
///   host copies makes the bundled webview and host Mesa share one
///   libwayland — exactly the combination the distro's own browser runs.
///
/// - `libva` / `libva-drm`: the bundled VA-API runtime searches Debian DRI
///   driver directories (`/usr/lib/x86_64-linux-gnu/dri`) that do not exist
///   on RPM distros, so the bundled vaapi/va plugins open no driver and
///   register (or decode) nothing — playback silently drops to software.
///   Preloading the host libva restores the distro driver lookup.
fn apply_bundle_preloads(appdir: &std::path::Path) {
    const GROUPS: [&[&str]; 2] = [
        &["libwayland-egl.so.1", "libwayland-client.so.0"],
        &["libva.so.2", "libva-drm.so.2"],
    ];
    if std::env::var_os("LD_PRELOAD").is_some() {
        return;
    }
    let mut preload = Vec::new();
    for group in GROUPS {
        if !group
            .iter()
            .any(|l| appdir.join("usr/lib").join(l).is_file())
        {
            continue; // bundle does not ship this group: nothing to shadow
        }
        let paths: Vec<String> = group
            .iter()
            .filter_map(|l| resolve_host_library(l))
            .collect();
        if paths.len() == group.len() {
            preload.extend(paths); // host has them all: favour them
        }
    }
    if !preload.is_empty() {
        std::env::set_var("LD_PRELOAD", preload.join(":"));
    }
}

/// Locate a library in the host's default loader paths (NOT the AppImage's
/// LD_LIBRARY_PATH): glibc's cache via `ldconfig -p`, then the usual system
/// directories.
fn resolve_host_library(lib: &str) -> Option<String> {
    if let Some(path) = ldconfig_lookup(lib) {
        return Some(path);
    }
    let candidates = [
        "/usr/lib64",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/usr/lib/arm-linux-gnueabihf",
        "/usr/lib",
    ];
    candidates
        .iter()
        .map(|d| format!("{d}/{lib}"))
        .find(|p| std::path::Path::new(p).is_file())
}

/// Parse `ldconfig -p` for `<lib> (libc6[,...]) => /abs/path` lines and
/// return the first path that exists. Never trust the cache blindly.
fn ldconfig_lookup(lib: &str) -> Option<String> {
    let out = std::process::Command::new("ldconfig")
        .arg("-p")
        .output()
        .or_else(|_| {
            std::process::Command::new("/sbin/ldconfig")
                .arg("-p")
                .output()
        })
        .ok()?;
    if !out.status.success() {
        return None;
    }
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let line = line.trim_start();
        let Some(rest) = line.strip_prefix(lib).filter(|r| r.starts_with(' ')) else {
            continue;
        };
        if let Some((_, path)) = rest.split_once("=>") {
            let path = path.trim();
            if std::path::Path::new(path).is_file() {
                return Some(path.to_string());
            }
        }
    }
    None
}

/// WebKitGTK + NVIDIA: the first accelerated-compositing trigger on a page
/// (e.g. the TV client's page-transition animation when a menu item is
/// clicked) segfaults the UI process on a null AcceleratedBackingStore —
/// "segfault at 48" (bugs.webkit.org #321683, block/buzz #3654). The crash is
/// only ever reachable in the TV layout, whose transitions animate; the
/// desktop layout does not trigger it.
/// WEBKIT_DMABUF_RENDERER_FORCE_SHM routes the renderer through shared memory
/// and keeps the backing store valid (unlike the old
/// WEBKIT_DISABLE_DMABUF_RENDERER, which empties the transport set and causes
/// exactly this crash). Ubuntu's libwebkit2gtk additionally ships a
/// disable-nvidia-dmabuf patch that bails out before the SHM mode is added, so
/// its own opt-out (WEBKIT_FORCE_DMABUF_RENDERER) must be set alongside for
/// FORCE_SHM to take effect. WEBKIT_SKIA_ENABLE_CPU_RENDERING keeps Skia off
/// the NVIDIA GL path entirely, which also avoids the driver's GPU-worker
/// teardown segfault on exit.
///
/// Must be called before the webview spawns so all helper processes inherit
/// the environment; respects pre-set values.
pub(crate) fn apply_webkit_nvidia_workarounds() {
    for (var, value) in [
        ("WEBKIT_DMABUF_RENDERER_FORCE_SHM", "1"),
        ("WEBKIT_FORCE_DMABUF_RENDERER", "1"),
        ("WEBKIT_SKIA_ENABLE_CPU_RENDERING", "1"),
    ] {
        if std::env::var_os(var).is_none() {
            std::env::set_var(var, value);
        }
    }
}

/// Whether the TV layout is active; read by the load-changed handler to
/// re-apply the hidden cursor after each page load (WebKit installs its own
/// default cursor on the webview window when a new page is created).
#[cfg(target_os = "linux")]
pub(crate) fn tv_mode() -> &'static AtomicBool {
    static TV: AtomicBool = AtomicBool::new(false);
    &TV
}

/// WebKitGTK draws the pointer for the webview's own GDK window, so hiding
/// the cursor on the toplevel window leaves the arrow over the page. Set an
/// empty cursor on the webview widget's window directly.
#[cfg(target_os = "linux")]
pub(crate) fn set_webview_cursor(webview: &webkit2gtk::WebView, visible: bool) {
    use gtk::prelude::*;
    let Some(win) = webview.window() else {
        return;
    };
    if visible {
        win.set_cursor(None);
        return;
    }
    let display = win.display();
    let blank = gtk::gdk::Cursor::from_name(&display, "none").or_else(|| {
        // No "none" cursor in the theme: build a 1x1 fully transparent one.
        let bytes = gtk::glib::Bytes::from(&[0u8; 4][..]);
        let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_bytes(
            &bytes,
            gtk::gdk_pixbuf::Colorspace::Rgb,
            true,
            8,
            1,
            1,
            4,
        );
        Some(gtk::gdk::Cursor::from_pixbuf(&display, &pixbuf, 0, 0))
    });
    win.set_cursor(blank.as_ref());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x11_force_dropped_only_on_wayland_sessions() {
        assert!(should_drop_x11_force(false, true, Some("x11")));
        // Escape hatch wins over autodetection.
        assert!(!should_drop_x11_force(true, true, Some("x11")));
        // Plain X11 desktops: leave the (harmless) force alone.
        assert!(!should_drop_x11_force(false, false, Some("x11")));
        // Nothing forced, or a non-x11 force: never strip or invent.
        assert!(!should_drop_x11_force(false, true, None));
        assert!(!should_drop_x11_force(false, true, Some("broadway")));
    }
}

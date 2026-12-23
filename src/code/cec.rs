//! HDMI-CEC support: runs `cec-client` (from cec-utils/libcec) as a playback
//! device, queues the UI commands the TV forwards from its remote, and probes
//! adapters for the settings page. The reader can also be switched off there,
//! which hands the adapter over to another CEC client (e.g. a TV-remote key
//! mapper) running on the same machine.

use std::collections::VecDeque;
use std::fs;
use std::io::{BufRead, BufReader};
use std::process::Stdio;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// CEC keypress queue: filled by the reader thread, drained by the page's
/// inputmanager plugin (cec_poll).
fn cec_queue() -> &'static Mutex<VecDeque<String>> {
    static QUEUE: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
    QUEUE.get_or_init(Default::default)
}

/// Map a CEC UI command code to the client's inputmanager command name
/// (same mapping as the official Emby Theater cec/command-map.js).
fn cec_command(code: u8) -> Option<&'static str> {
    Some(match code {
        0x00 | 0x2B => "select",
        0x01 => "up",
        0x02 => "down",
        0x03 => "left",
        0x04 => "right",
        0x09 => "menu",
        0x0A => "settings",
        0x0C => "favorites",
        0x0D | 0x1D => "back",
        0x10 => "channelup",
        0x11 => "channeldown",
        0x24 => "previous",
        0x25 => "next",
        0x37 => "pageup",
        0x38 => "pagedown",
        0x41 => "volumeup",
        0x42 => "volumedown",
        0x43 => "togglemute",
        0x44 => "play",
        0x45 => "stop",
        0x46 => "pause",
        0x47 => "record",
        0x48 => "rewind",
        0x49 => "fastforward",
        0x4B => "next",
        0x4C => "previous",
        0x53 => "guide",
        0x61 => "playpause",
        _ => return None,
    })
}

/// Whether HDMI-CEC is on. Starts true (the historical behaviour) and is
/// overwritten from the persisted setting before the reader thread starts, so
/// a disabled setting never lets cec-client claim the adapter at launch.
fn cec_enabled() -> &'static Mutex<bool> {
    static ENABLED: OnceLock<Mutex<bool>> = OnceLock::new();
    ENABLED.get_or_init(|| Mutex::new(true))
}

/// Paired with the `cec_enabled` mutex: notified whenever CEC is switched on or
/// off, or the adapter/port changes, so the reader loop reacts at once instead
/// of waiting out a park or its retry backoff.
fn cec_wake() -> &'static Condvar {
    static WAKE: OnceLock<Condvar> = OnceLock::new();
    WAKE.get_or_init(Condvar::new)
}

/// The HDMI port (physical address first octet) the user selected on the
/// plugin's settings page; None = auto.
fn cec_hdmi_port() -> &'static Mutex<Option<String>> {
    static PORT: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    PORT.get_or_init(Default::default)
}

/// The running cec-client, so a port change can kill it and make the reader
/// loop respawn it with the new -p argument.
fn cec_child() -> &'static Mutex<Option<std::process::Child>> {
    static CHILD: OnceLock<Mutex<Option<std::process::Child>>> = OnceLock::new();
    CHILD.get_or_init(Default::default)
}

/// The CEC adapter (a /dev/cecN path) the user picked on the plugin's
/// settings page; None = auto (probe for the connected one).
fn cec_device() -> &'static Mutex<Option<String>> {
    static DEVICE: OnceLock<Mutex<Option<String>>> = OnceLock::new();
    DEVICE.get_or_init(Default::default)
}

/// Whether HDMI-CEC is currently on, for the settings page.
pub(crate) fn enabled() -> bool {
    *cec_enabled().lock().unwrap_or_else(|e| e.into_inner())
}

/// Kill the running cec-client, if any; the reader loop reaps it once its
/// stdout closes.
fn kill_child() {
    if let Some(child) = cec_child()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
    {
        let _ = child.kill();
    }
}

/// Switch the native CEC reader on or off (the settings page's HDMI-CEC
/// picker). Switching off kills cec-client, which frees the adapter for
/// another CEC client, and drops the keypresses queued so far.
pub(crate) fn set_enabled(on: bool) {
    let mut g = cec_enabled().lock().unwrap_or_else(|e| e.into_inner());
    if *g == on {
        return;
    }
    *g = on;
    if !on {
        // Both run while holding the enabled lock, which reader_loop also holds
        // across spawning and storing its child, so a disable landing mid-spawn
        // kills that child instead of racing past it. Clearing the queue here
        // (same enabled -> queue order as queue_key) leaves nothing to fire
        // when CEC is switched back on.
        cec_queue()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        kill_child();
    }
    cec_wake().notify_all();
}

/// Called by the CEC plugin settings page (and at startup) with the chosen
/// adapter (""/None = auto). Restarts cec-client on change.
pub(crate) fn set_device(device: Option<String>) {
    let device = device.filter(|d| !d.is_empty());
    let changed = {
        let mut g = cec_device().lock().unwrap_or_else(|e| e.into_inner());
        let changed = *g != device;
        *g = device;
        changed
    };
    if changed {
        kill_child();
        cec_wake().notify_all();
    }
}

/// Called by the CEC plugin (at startup and when the settings page saves) with
/// the configured HDMI port (""/None = auto). Restarts cec-client on change.
pub(crate) fn set_hdmi_port(port: Option<String>) {
    let port = port.filter(|p| !p.is_empty());
    let changed = {
        let mut g = cec_hdmi_port().lock().unwrap_or_else(|e| e.into_inner());
        let changed = *g != port;
        *g = port;
        changed
    };
    if changed {
        kill_child();
        cec_wake().notify_all();
    }
}

/// The CEC adapters present as /dev/cecN, in index order. On a Raspberry Pi 4
/// there is one per HDMI output (cec0 = HDMI0, cec1 = HDMI1); only the one the
/// TV is plugged into is usable.
fn cec_adapters() -> Vec<String> {
    let mut v = Vec::new();
    if let Ok(rd) = fs::read_dir("/dev") {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.len() > 3
                && name.starts_with("cec")
                && name[3..].chars().all(|c| c.is_ascii_digit())
            {
                v.push(format!("/dev/{}", name));
            }
        }
    }
    v.sort();
    v
}

/// Outcome of probing one CEC adapter with a short-lived monitor client.
enum CecProbe {
    /// Opens and reports a real physical address: the TV is on this adapter.
    Connected,
    /// Opens but the driver reports f.f.f.f: nothing is plugged in here.
    Disconnected,
    /// Another client (usually our own reader) holds the adapter: it is in
    /// use, which for display purposes counts as connected.
    Busy,
}

/// Probe one adapter. A monitor client on a disconnected adapter logs
/// "physical address is invalid" (the vc4 driver reports f.f.f.f); one on a
/// busy adapter logs "could not open a connection"; the connected adapter logs
/// neither. Monitor mode does not claim a logical address or send keys, so
/// probing is side-effect-free.
fn probe_cec_adapter(dev: &str) -> CecProbe {
    let child = std::process::Command::new("cec-client")
        .args(["-m", "-d", "15", dev])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(_) => return CecProbe::Disconnected,
    };
    std::thread::sleep(Duration::from_millis(1200));
    let _ = child.kill();
    match child.wait_with_output() {
        Ok(out) => {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            if text.contains("physical address is invalid") {
                CecProbe::Disconnected
            } else if text.contains("could not open") {
                CecProbe::Busy
            } else {
                CecProbe::Connected
            }
        }
        Err(_) => CecProbe::Disconnected,
    }
}

/// List the CEC adapters for the settings page: every /dev/cecN with a flag
/// for whether it is usable (connected, or held by our running client).
pub(crate) fn devices() -> Vec<serde_json::Value> {
    cec_adapters()
        .into_iter()
        .map(|path| {
            let usable = !matches!(probe_cec_adapter(&path), CecProbe::Disconnected);
            serde_json::json!({ "path": path, "connected": usable })
        })
        .collect()
}

/// Pick the adapter to talk to in auto mode. With a single adapter (or none
/// enumerable) return None and let cec-client autodetect; with several, probe
/// each and use the connected one.
fn pick_cec_adapter() -> Option<String> {
    let adapters = cec_adapters();
    if adapters.len() <= 1 {
        return None;
    }
    adapters
        .into_iter()
        .find(|d| matches!(probe_cec_adapter(d), CecProbe::Connected))
}

/// Block until HDMI-CEC is switched on, so a disabled reader never holds the
/// adapter. `set_enabled` notifies while it still owns the flag, so the park
/// cannot miss a switch-on.
fn wait_until_enabled() {
    let mut g = cec_enabled().lock().unwrap_or_else(|e| e.into_inner());
    while !*g {
        g = cec_wake().wait(g).unwrap_or_else(|e| e.into_inner());
    }
}

/// Back off for `dur`, returning at once if HDMI-CEC was switched off (the
/// caller parks next) or if a settings change wants a quicker retry.
fn sleep_enabled(dur: Duration) {
    let g = cec_enabled().lock().unwrap_or_else(|e| e.into_inner());
    if *g {
        let _ = cec_wake().wait_timeout(g, dur);
    }
}

/// Queue a decoded keypress for the page plugin. Holds the enabled lock across
/// the push (same enabled -> queue order as `set_enabled`), so a concurrent
/// disable either clears the key after it lands or keeps it out entirely;
/// nothing is left queued across a switch-off.
fn queue_key(cmd: &str) {
    let g = cec_enabled().lock().unwrap_or_else(|e| e.into_inner());
    if *g {
        cec_queue()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(cmd.to_string());
    }
}

/// Run cec-client as a playback device and queue the UI commands the TV
/// forwards from its remote. Restarts the client if it exits and retries
/// periodically when no adapter is present, so plugging one in later works
/// without relaunching. Parks while HDMI-CEC is switched off on the settings
/// page, which leaves the adapter free for another CEC client.
pub(crate) fn reader_loop() {
    loop {
        wait_until_enabled();
        let port = cec_hdmi_port()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let device = cec_device()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut builder = std::process::Command::new("cec-client");
        builder
            // -t takes a device-type letter (p=playback); the logical-address
            // name "playback1" is not valid here and libcec silently falls back
            // to a recording device.
            .args(["-t", "p", "-d", "15", "-o", "EmbyTheater"])
            .stdin(Stdio::piped()) // kept open: EOF would make cec-client exit
            .stderr(Stdio::null())
            .stdout(Stdio::piped());
        // The adapter chosen on the settings page wins; auto probes instead.
        match device.or_else(pick_cec_adapter) {
            Some(dev) => builder.arg(dev),
            None => &mut builder,
        };
        if let Some(p) = &port {
            // Physical address N.0.0.0 = the TV's HDMI input N.
            builder.arg("-p").arg(p);
        }
        // Take the enabled lock before spawning and keep it until the child is
        // stored: a disable arriving in between then kills this child (see
        // `set_enabled`) instead of killing the previous one and leaving this
        // one holding the adapter until the next change.
        let enabled = cec_enabled().lock().unwrap_or_else(|e| e.into_inner());
        if !*enabled {
            continue;
        }
        match builder.spawn() {
            Ok(mut child) => {
                let started = Instant::now();
                let stdin = child.stdin.take();
                let out = child.stdout.take();
                *cec_child().lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
                drop(enabled);
                if let Some(out) = out {
                    for line in BufReader::new(out).lines() {
                        let Ok(line) = line else { break };
                        if let Some(cmd) = parse_cec_line(&line) {
                            queue_key(cmd);
                        }
                    }
                }
                let _ = stdin;
                // Reap the child (dropping a Child does not wait, which would
                // leave a zombie behind on every restart).
                if let Some(mut child) =
                    cec_child().lock().unwrap_or_else(|e| e.into_inner()).take()
                {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                // Exited almost immediately: no adapter -> back off; otherwise
                // (e.g. killed for a port change) restart quickly.
                let backoff = started.elapsed() < Duration::from_secs(3);
                sleep_enabled(Duration::from_secs(if backoff { 30 } else { 2 }));
            }
            Err(_) => {
                drop(enabled);
                sleep_enabled(Duration::from_secs(30));
            }
        }
    }
}

/// Extract the inputmanager command from a cec-client output line. Handles
/// both the decoded form (`... 'User Control Pressed' (0x44)`) and the raw
/// traffic form (`>> 10:44:00` = <init:dest>:<opcode 44=press>:<keycode>).
pub(crate) fn parse_cec_line(line: &str) -> Option<&'static str> {
    if let Some(pos) = line.find("'User Control Pressed' (0x") {
        let rest = &line[pos + 26..];
        let code = u8::from_str_radix(rest.get(..2)?, 16).ok()?;
        return cec_command(code);
    }
    if let Some(pos) = line.find(">> ") {
        let mut it = line[pos + 3..].split(':');
        let route = it.next()?.trim();
        // First byte is (initiator << 4) | destination; remote keys come from
        // the TV (0x0_) or an audio system (0x5_).
        if !matches!(route.as_bytes().first(), Some(b'0') | Some(b'5')) {
            return None;
        }
        if it.next()?.trim().eq_ignore_ascii_case("44") {
            let code = u8::from_str_radix(it.next()?.trim(), 16).ok()?;
            return cec_command(code);
        }
    }
    None
}

/// Drain queued CEC keypresses for the page plugin. Nothing accumulates while
/// HDMI-CEC is switched off — `queue_key` holds keys back and `set_enabled`
/// clears the queue — so this needs no enabled check of its own.
pub(crate) fn poll() -> Vec<String> {
    let mut q = cec_queue().lock().unwrap_or_else(|e| e.into_inner());
    q.drain(..).collect()
}

#[cfg(test)]
mod tests {
    use super::{cec_child, poll, queue_key, reader_loop, set_device, set_enabled, Duration};

    /// Poll `check` every 50 ms for up to `millis`, returning whether it held.
    fn within(millis: u64, mut check: impl FnMut() -> bool) -> bool {
        for _ in 0..(millis / 50).max(1) {
            if check() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// The setting exists so another CEC client can own the adapter, so
    /// switching off has to release the running `cec-client` — not just stop
    /// feeding keys. Drives the real reader loop against a stand-in
    /// cec-client that logs its pid and then sleeps, holding the adapter.
    #[test]
    #[cfg(unix)]
    fn switch_off_releases_the_adapter_and_the_keypresses() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("embytheater-cec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Every stand-in launch appends its pid here.
        let log = dir.join("calls");
        std::fs::write(&log, "").unwrap();
        // `exec` so the logged pid is the one a kill() reaches, and no key
        // lines: the queue is driven by hand below.
        let fake = dir.join("cec-client");
        std::fs::write(
            &fake,
            format!("#!/bin/sh\necho $$ >>'{}'\nexec sleep 60\n", log.display()),
        )
        .unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

        let path = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{}", dir.display(), path));
        // Name an adapter so the loop never falls back to probing for one,
        // which would launch extra stand-ins.
        set_device(Some("/dev/cec-test".to_string()));
        set_enabled(true);

        let running = || cec_child().lock().unwrap().is_some();
        let starts = || match std::fs::read_to_string(&log) {
            Ok(txt) => txt.lines().count(),
            Err(_) => 0,
        };

        std::thread::spawn(reader_loop);
        assert!(
            within(5_000, running),
            "the reader never started cec-client"
        );

        // Off: the client dies, nothing is respawned, and keys arriving late are
        // dropped instead of sitting in the queue to fire on the next switch-on.
        set_enabled(false);
        assert!(
            within(5_000, || !running()),
            "cec-client survived the switch-off"
        );
        queue_key("play");
        assert!(poll().is_empty(), "a disabled reader must not queue keys");
        assert!(
            !within(1_000, running),
            "cec-client was restarted while off"
        );
        assert_eq!(starts(), 1, "cec-client was started again while off");

        // Back on: the parked reader wakes up and takes the adapter again.
        set_enabled(true);
        assert!(
            within(5_000, || starts() == 2),
            "the reader did not restart cec-client"
        );
        assert!(running(), "the restarted client is not tracked");
        queue_key("play");
        assert_eq!(poll(), ["play".to_string()], "keys must flow again");

        set_enabled(false); // park the reader so no stand-in outlives the test
        set_device(None);
        std::env::set_var("PATH", path);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

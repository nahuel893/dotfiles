//! Tests that run the real binary (built by cargo for integration tests).

use std::process::Command;

fn flyout() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_flyout"));
    c.env_remove("LD_PRELOAD");
    c
}

/// gtk4-layer-shell only works when it is loaded ahead of libwayland-client,
/// so its wl_proxy_* shims win symbol lookup. Python needed LD_PRELOAD for
/// that; the binary must get it from its link order alone.
#[test]
fn layer_shell_loads_before_libwayland_without_preload() {
    let out = flyout().arg("bogus").env("LD_DEBUG", "files").output().unwrap();
    let log = String::from_utf8_lossy(&out.stderr);
    let pos = |lib: &str| log.lines().position(|l| l.contains(&format!("file={lib}")) && l.contains("needed by"));
    let shell = pos("libgtk4-layer-shell.so").expect("libgtk4-layer-shell not loaded");
    let wayland = pos("libwayland-client.so").expect("libwayland-client not loaded");
    assert!(shell < wayland, "libwayland-client is loaded before libgtk4-layer-shell");
}

#[test]
fn unknown_panel_prints_usage() {
    let out = flyout().arg("bogus").output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "usage: flyout <cpu|memory|disk|network|temperature|calendar>\n"
    );
}

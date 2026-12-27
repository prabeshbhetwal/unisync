//! Dedicated QA torture integration tests for `unisync-platform-linux` overlay capabilities,
//! Wayland compositor detection, `WM_CLASS` parsing, `PATH` binary probing, and serialization.

use std::ffi::{OsStr, OsString};
use tempfile::TempDir;
use unisync_platform_linux::{
    command_exists_in_path, detect_overlay_capabilities, detect_wayland_compositor,
    detect_wayland_compositor_from_env, parse_wm_class_property, resolve_overlay_capabilities_with,
    DisplayBackend, LinuxAutoPasteBackend, LinuxAutoPasteCapability, LinuxCursorAnchor,
    LinuxOverlayAnchorStrategy, LinuxOverlayCapabilities, LinuxWindowInfo, WaylandCompositor,
};

#[test]
fn compositor_detection_covers_all_compositors_priority_and_weird_env_values() {
    // IPC environment signatures override generic desktop identifiers.
    assert_eq!(
        detect_wayland_compositor_from_env(
            Some("KDE"),
            Some("plasma"),
            Some("gnome"),
            Some("sig_abc"),
            Some("/tmp/sway.sock"),
            Some("/tmp/niri.sock"),
        ),
        WaylandCompositor::Wlroots {
            name: "Hyprland".into()
        }
    );
    assert_eq!(
        detect_wayland_compositor_from_env(
            Some("GNOME"),
            None,
            None,
            Some("   "),
            Some("/run/user/1000/sway-ipc.sock"),
            None,
        ),
        WaylandCompositor::Wlroots {
            name: "Sway".into()
        }
    );
    assert_eq!(
        detect_wayland_compositor_from_env(
            Some("GNOME"),
            None,
            None,
            None,
            Some(""),
            Some("/run/user/1000/niri.sock"),
        ),
        WaylandCompositor::Wlroots {
            name: "Niri".into()
        }
    );

    // Every wlroots family member via XDG variables (including prefixed/colon-delimited forms).
    let wlroots_cases = [
        ("Hyprland", "Hyprland"),
        ("hyprland-uwsm", "Hyprland"),
        ("wlroots:sway", "Sway"),
        ("sway_session", "Sway"),
        ("River", "River"),
        ("niri-session", "Niri"),
        ("wayfire", "Wayfire"),
        ("labwc:wlroots", "Labwc"),
        ("wlroots", "wlroots"),
    ];
    for (desktop, expected_name) in wlroots_cases {
        assert_eq!(
            detect_wayland_compositor_from_env(Some(desktop), None, None, None, None, None),
            WaylandCompositor::Wlroots {
                name: expected_name.into()
            },
            "desktop={desktop}"
        );
    }

    // KDE KWin variants
    for desktop in ["KDE", "plasma", "plasmawayland", "kwin_wayland"] {
        assert_eq!(
            detect_wayland_compositor_from_env(None, Some(desktop), None, None, None, None),
            WaylandCompositor::KdeKWin,
            "desktop={desktop}"
        );
    }

    // GNOME Mutter variants (including Ubuntu & Pop!_OS sessions)
    for desktop in ["GNOME", "ubuntu:GNOME", "pop:GNOME", "mutter", "ubuntu", "ubuntu-wayland"] {
        assert_eq!(
            detect_wayland_compositor_from_env(Some(desktop), None, None, None, None, None),
            WaylandCompositor::GnomeMutter,
            "desktop={desktop}"
        );
    }

    // System76 COSMIC variants
    for desktop in ["COSMIC", "cosmic-wayland", "cosmic_desktop"] {
        assert_eq!(
            detect_wayland_compositor_from_env(None, None, Some(desktop), None, None, None),
            WaylandCompositor::Cosmic,
            "desktop={desktop}"
        );
    }

    // Unknown compositor preserves first non-empty hint or None
    assert_eq!(
        detect_wayland_compositor_from_env(
            Some("  "),
            Some("Enlightenment"),
            Some("weston"),
            None,
            None,
            None,
        ),
        WaylandCompositor::Unknown {
            hint: Some("Enlightenment".into())
        }
    );
    assert_eq!(
        detect_wayland_compositor_from_env(None, None, None, None, None, None),
        WaylandCompositor::Unknown { hint: None }
    );
}

#[test]
fn capability_matrix_is_exhaustive_and_never_overpromises() {
    // Full Cartesian sweep: X11 x (has_xdotool) x (has_wtype)
    for has_xdotool in [false, true] {
        for has_wtype in [false, true] {
            let caps = resolve_overlay_capabilities_with(
                DisplayBackend::X11,
                Some(WaylandCompositor::Wlroots {
                    name: "Hyprland".into(),
                }),
                has_xdotool,
                has_wtype,
            );
            assert_eq!(caps.display_backend, DisplayBackend::X11);
            assert_eq!(caps.wayland_compositor, None);
            assert!(caps.supports_cursor_positioning);
            assert!(!caps.supports_layer_shell);
            assert_eq!(caps.anchor_strategy, LinuxOverlayAnchorStrategy::CursorPoint);
            assert_eq!(caps.auto_paste.can_auto_paste, has_xdotool);
            if has_xdotool {
                assert_eq!(caps.auto_paste.backend, LinuxAutoPasteBackend::Xdotool);
                assert_eq!(caps.auto_paste.footer_label, "↵ Paste");
                assert_eq!(
                    caps.auto_paste.footer_label_for_app(Some("VS Code")),
                    "↵ Paste → VS Code"
                );
                assert_eq!(caps.auto_paste.reason, None);
            } else {
                assert_eq!(caps.auto_paste.backend, LinuxAutoPasteBackend::Unavailable);
                assert_eq!(caps.auto_paste.footer_label, "↵ Copy");
                assert_eq!(
                    caps.auto_paste.footer_label_for_app(Some("VS Code")),
                    "↵ Copy"
                );
                assert!(caps.auto_paste.reason.is_some());
            }
        }
    }

    // Full Wayland matrix across all 5 compositor variants x tool presence combinations
    let compositors = [
        (
            Some(WaylandCompositor::Wlroots {
                name: "Hyprland".into(),
            }),
            true,
            LinuxOverlayAnchorStrategy::CompositorCenteredFallback,
            false, // wtype works
        ),
        (
            Some(WaylandCompositor::Wlroots {
                name: "Sway".into(),
            }),
            true,
            LinuxOverlayAnchorStrategy::CompositorCenteredFallback,
            false,
        ),
        (
            Some(WaylandCompositor::KdeKWin),
            false,
            LinuxOverlayAnchorStrategy::CompositorCenteredFallback,
            false, // KWin blocks wtype
        ),
        (
            Some(WaylandCompositor::GnomeMutter),
            false,
            LinuxOverlayAnchorStrategy::CompositorCenteredFallback,
            false, // Mutter blocks wtype and layer-shell
        ),
        (
            Some(WaylandCompositor::Cosmic),
            false,
            LinuxOverlayAnchorStrategy::CompositorCenteredFallback,
            false, // COSMIC copy-only
        ),
        (
            Some(WaylandCompositor::Unknown {
                hint: Some("weston".into()),
            }),
            false,
            LinuxOverlayAnchorStrategy::CompositorCenteredFallback,
            false,
        ),
        (
            None,
            false,
            LinuxOverlayAnchorStrategy::CompositorCenteredFallback,
            false,
        ),
    ];

    for (comp, expect_layer_shell, expect_strategy, wtype_supported) in compositors {
        for has_xdotool in [false, true] {
            for has_wtype in [false, true] {
                let caps = resolve_overlay_capabilities_with(
                    DisplayBackend::Wayland,
                    comp.clone(),
                    has_xdotool,
                    has_wtype,
                );
                assert_eq!(caps.display_backend, DisplayBackend::Wayland);
                assert!(!caps.supports_cursor_positioning);
                assert_eq!(caps.supports_layer_shell, expect_layer_shell);
                assert_eq!(caps.anchor_strategy, expect_strategy);
                assert!(caps.fallback_note.is_some());

                let expect_auto_paste = wtype_supported && has_wtype;
                assert_eq!(caps.auto_paste.can_auto_paste, expect_auto_paste);
                if expect_auto_paste {
                    assert_eq!(caps.auto_paste.backend, LinuxAutoPasteBackend::Wtype);
                    assert_eq!(caps.auto_paste.footer_label, "↵ Paste");
                    assert_eq!(caps.auto_paste.reason, None);
                } else {
                    assert_eq!(caps.auto_paste.backend, LinuxAutoPasteBackend::Unavailable);
                    assert_eq!(caps.auto_paste.footer_label, "↵ Copy");
                    assert!(caps.auto_paste.reason.is_some());
                }
            }
        }
    }
}

#[test]
fn wm_class_torture_cases_handle_flatpak_unicode_and_malformed_bytes() {
    assert_eq!(
        parse_wm_class_property(b"code\0Code\0"),
        (Some("code".into()), Some("Code".into()), Some("VS Code".into()))
    );
    assert_eq!(
        parse_wm_class_property(b"org.gnome.Nautilus\0org.gnome.Nautilus\0"),
        (
            Some("org.gnome.Nautilus".into()),
            Some("org.gnome.Nautilus".into()),
            Some("Nautilus".into()),
        )
    );
    assert_eq!(
        parse_wm_class_property(b"1password\x001Password\0"),
        (
            Some("1password".into()),
            Some("1Password".into()),
            Some("1Password".into()),
        )
    );
    // Non-ASCII UTF-8 bytes without panic
    assert_eq!(
        parse_wm_class_property("エディタ\0日本語アプリ\0".as_bytes()),
        (
            Some("エディタ".into()),
            Some("日本語アプリ".into()),
            Some("日本語アプリ".into()),
        )
    );
    // Extra NUL segments beyond instance + class are ignored safely
    assert_eq!(
        parse_wm_class_property(b"kitty\0kitty\0extra\0ignored\0"),
        (Some("kitty".into()), Some("kitty".into()), Some("Kitty".into()))
    );
    // Non-UTF-8 raw bytes never panic
    let (inst, cls, friendly) = parse_wm_class_property(b"\x80\xff\0\xfe\x80\0");
    assert!(inst.is_some());
    assert!(cls.is_some());
    assert!(friendly.is_some());
}

#[test]
fn path_probing_rejects_traversal_directories_and_missing_entries() {
    let tmp = TempDir::new().expect("tempdir");
    let sub = tmp.path().join("bin");
    std::fs::create_dir(&sub).expect("create bin dir");
    std::fs::create_dir(sub.join("wtype")).expect("dir named wtype");
    let fake_xdotool = sub.join("xdotool");
    std::fs::write(&fake_xdotool, b"#!/bin/sh\n").expect("write fake xdotool");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&fake_xdotool).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&fake_xdotool, perms).unwrap();
    }

    let path_env: OsString = std::env::join_paths([sub.as_path()]).expect("join_paths");
    assert!(command_exists_in_path("xdotool", Some(path_env.as_os_str())));
    assert!(!command_exists_in_path("wtype", Some(path_env.as_os_str())));
    assert!(!command_exists_in_path("../xdotool", Some(path_env.as_os_str())));
    assert!(!command_exists_in_path("sub\\xdotool", Some(path_env.as_os_str())));
    assert!(!command_exists_in_path("missing-tool", Some(path_env.as_os_str())));
    assert!(!command_exists_in_path("xdotool", Some(OsStr::new(""))));
    assert!(!command_exists_in_path("xdotool", None));
}

#[test]
fn live_detection_and_json_roundtrip_preserve_schema() {
    let _ = detect_wayland_compositor();
    let caps = detect_overlay_capabilities();
    let anchor = LinuxCursorAnchor {
        x: None,
        y: None,
        active_window: Some(LinuxWindowInfo {
            window_id: 42,
            app_name: "Firefox".into(),
            wm_class: Some("firefox".into()),
            wm_instance: Some("Navigator".into()),
            window_title: Some("UniSync".into()),
        }),
        strategy: caps.anchor_strategy,
        capabilities: caps.clone(),
    };
    let json = serde_json::to_string(&anchor).expect("serialize");
    let decoded: LinuxCursorAnchor = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, anchor);

    // Ensure auto-paste capability struct serde schema matches contract
    let cap = LinuxAutoPasteCapability {
        can_auto_paste: false,
        backend: LinuxAutoPasteBackend::Unavailable,
        footer_label: "↵ Copy".into(),
        reason: Some("Mutter copy-only".into()),
    };
    let cap_json = serde_json::to_string(&cap).expect("serialize cap");
    assert!(cap_json.contains("\"unavailable\""));
    let cap_back: LinuxAutoPasteCapability =
        serde_json::from_str(&cap_json).expect("deserialize cap");
    assert_eq!(cap_back, cap);
    let _: LinuxOverlayCapabilities = caps;
}

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=swift/MacosApi.swift");
    println!("cargo:rerun-if-changed=build.rs");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "macos" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let swift_src = manifest_dir.join("swift").join("MacosApi.swift");
    let lib_out = out_dir.join("libunisync_macos_swift.a");

    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "aarch64".to_string());
    let swift_arch = match target_arch.as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        other => other,
    };
    let deployment_target =
        env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| "13.0".to_string());
    let swift_triple = format!("{swift_arch}-apple-macosx{deployment_target}");

    // Locate macOS SDK path via xcrun
    let sdk_output = Command::new("xcrun")
        .args(["--sdk", "macosx", "--show-sdk-path"])
        .output()
        .expect("failed to invoke xcrun --show-sdk-path");
    if !sdk_output.status.success() {
        panic!(
            "xcrun --show-sdk-path failed: {}",
            String::from_utf8_lossy(&sdk_output.stderr)
        );
    }
    let sdk_path = String::from_utf8_lossy(&sdk_output.stdout).trim().to_string();

    // Compile Swift bridge into a static library (.a) for zero runtime dylib loading issues
    let profile = env::var("PROFILE").unwrap_or_else(|_| "debug".to_string());
    let opt_flag = if profile == "release" { "-O" } else { "-Onone" };

    let status = Command::new("swiftc")
        .args([
            "-emit-library",
            "-static",
            "-parse-as-library",
            "-swift-version",
            "6",
            opt_flag,
            "-module-name",
            "UniSyncMacosSwift",
            "-target",
            &swift_triple,
            "-sdk",
            &sdk_path,
            "-o",
        ])
        .arg(&lib_out)
        .arg(&swift_src)
        .status()
        .expect("failed to invoke swiftc");

    if !status.success() {
        panic!("swiftc failed to compile {}", swift_src.display());
    }

    // Query Swift runtime library paths and compatibility libraries for this target
    let info_output = Command::new("swiftc")
        .args(["-target", &swift_triple, "-print-target-info"])
        .output()
        .expect("failed to run swiftc -print-target-info");
    if !info_output.status.success() {
        panic!(
            "swiftc -print-target-info failed: {}",
            String::from_utf8_lossy(&info_output.stderr)
        );
    }
    let info_json = String::from_utf8_lossy(&info_output.stdout);

    // Link our static Swift archive
    println!("cargo:rustc-link-search=native={}", out_dir.display());
    println!("cargo:rustc-link-lib=static=unisync_macos_swift");

    // Add Swift runtime library search paths reported by swiftc
    let mut saw_usr_lib_swift = false;
    for path in extract_json_string_array(&info_json, "runtimeLibraryPaths") {
        if path == "/usr/lib/swift" {
            saw_usr_lib_swift = true;
        }
        println!("cargo:rustc-link-search=native={path}");
    }
    if !saw_usr_lib_swift {
        println!("cargo:rustc-link-search=native=/usr/lib/swift");
    }

    // Link Swift compatibility static libraries if required for deployment target
    for compat in extract_json_field_strings(&info_json, "libraryName") {
        println!("cargo:rustc-link-lib=static={compat}");
    }

    // Ensure dyld resolves system Swift runtime cleanly
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");

    // Link required Apple frameworks
    for fw in [
        "AppKit",
        "Foundation",
        "Vision",
        "Security",
        "ApplicationServices",
        "CoreGraphics",
        "CoreImage",
        "ImageIO",
        "UniformTypeIdentifiers",
        "Carbon",
    ] {
        println!("cargo:rustc-link-lib=framework={fw}");
    }
}

/// Minimal dependency-free extractor for a JSON array of strings like `"key": [ "a", "b" ]`.
fn extract_json_string_array(json: &str, key: &str) -> Vec<String> {
    let needle = format!("\"{key}\"");
    let Some(start) = json.find(&needle) else {
        return Vec::new();
    };
    let rest = &json[start + needle.len()..];
    let Some(arr_start) = rest.find('[') else {
        return Vec::new();
    };
    let rest = &rest[arr_start + 1..];
    let Some(arr_end) = rest.find(']') else {
        return Vec::new();
    };
    let inside = &rest[..arr_end];

    let mut out = Vec::new();
    let mut chars = inside.chars();
    while let Some(c) = chars.next() {
        if c == '"' {
            let mut s = String::new();
            while let Some(ch) = chars.next() {
                if ch == '\\' {
                    if let Some(esc) = chars.next() {
                        s.push(esc);
                    }
                } else if ch == '"' {
                    break;
                } else {
                    s.push(ch);
                }
            }
            if !s.is_empty() {
                out.push(s);
            }
        }
    }
    out
}

/// Minimal dependency-free extractor for repeated `"key": "value"` fields in JSON.
fn extract_json_field_strings(json: &str, key: &str) -> Vec<String> {
    let needle = format!("\"{key}\"");
    let mut out = Vec::new();
    let mut slice = json;
    while let Some(idx) = slice.find(&needle) {
        slice = &slice[idx + needle.len()..];
        let Some(colon) = slice.find(':') else {
            break;
        };
        slice = &slice[colon + 1..];
        let trimmed = slice.trim_start();
        if let Some(rest) = trimmed.strip_prefix('"') {
            if let Some(end) = rest.find('"') {
                let val = &rest[..end];
                if !val.is_empty() {
                    out.push(val.to_string());
                }
                slice = &rest[end + 1..];
            }
        }
    }
    out
}

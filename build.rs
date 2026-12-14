#[cfg(windows)]
fn build_windows() {
    let file = "src/platform/windows.cc";
    let file2 = "src/platform/windows_delete_test_cert.cc";
    let mut build = cc::Build::new();
    if !cfg!(feature = "flutter") {
        build.cpp(true).std("c++17").define("RUSTDESK_SCITER", None);
        println!("cargo:rerun-if-changed=flutter/windows/runner/service_control.h");
    }
    build.file(file).file(file2).compile("windows");
    println!("cargo:rustc-link-lib=WtsApi32");
    println!("cargo:rerun-if-changed={}", file);
    println!("cargo:rerun-if-changed={}", file2);
}

#[cfg(target_os = "macos")]
fn build_mac() {
    let file = "src/platform/macos.mm";
    let mut b = cc::Build::new();
    if let Ok(os_version::OsVersion::MacOS(v)) = os_version::detect() {
        let v = v.version;
        if v.contains("10.14") {
            b.flag("-DNO_InputMonitoringAuthStatus=1");
        }
    }
    b.flag("-std=c++17").file(file).compile("macos");
    println!("cargo:rerun-if-changed={}", file);
}

#[cfg(all(windows, feature = "inline"))]
fn build_manifest() {
    use std::io::Write;
    if std::env::var("PROFILE").unwrap() == "release" {
        let mut res = winres::WindowsResource::new();
        res.set_icon("res/icon.ico")
            .set_language(winapi::um::winnt::MAKELANGID(
                winapi::um::winnt::LANG_ENGLISH,
                winapi::um::winnt::SUBLANG_ENGLISH_US,
            ))
            .set_manifest_file("res/manifest.xml");
        match res.compile() {
            Err(e) => {
                write!(std::io::stderr(), "{}", e).unwrap();
                std::process::exit(1);
            }
            Ok(_) => {}
        }
    }
}

// bionic only exports getifaddrs()/freeifaddrs() from API 24, while the jniLibs
// are built against the API 21 sysroot (flutter/ndk_*.sh). webrtc-util calls
// them, so without this the android link fails on undefined symbols.
fn build_android_ifaddrs() {
    let file = "src/platform/android_ifaddrs.c";
    cc::Build::new().file(file).compile("android_ifaddrs");
    println!("cargo:rerun-if-changed={}", file);
}

fn install_android_deps() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    if target_os != "android" {
        return;
    }
    let mut target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap();
    if target_arch == "x86_64" {
        target_arch = "x64".to_owned();
    } else if target_arch == "x86" {
        target_arch = "x86".to_owned();
    } else if target_arch == "aarch64" {
        target_arch = "arm64".to_owned();
    } else {
        target_arch = "arm".to_owned();
    }
    let target = format!("{}-android", target_arch);
    let vcpkg_root = std::env::var("VCPKG_ROOT").unwrap();
    let mut path: std::path::PathBuf = vcpkg_root.into();
    if let Ok(vcpkg_root) = std::env::var("VCPKG_INSTALLED_ROOT") {
        path = vcpkg_root.into();
    } else {
        path.push("installed");
    }
    path.push(target);
    println!(
        "cargo:rustc-link-search={}",
        path.join("lib").to_str().unwrap()
    );
    println!("cargo:rustc-link-lib=ndk_compat");
    println!("cargo:rustc-link-lib=c++");
    println!("cargo:rustc-link-lib=OpenSLES");
}

fn decode_base64_32(encoded: &str) -> Result<[u8; 32], String> {
    let trimmed = encoded.trim();
    let mut out = Vec::with_capacity(36);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in trimmed.bytes() {
        if b == b'=' {
            break;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(format!("invalid base64 byte: {}", b as char)),
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    if out.len() != 32 {
        return Err(format!(
            "CUSTOM_UPDATE_ED25519_PUBLIC_KEY must decode to 32 bytes, got {}",
            out.len()
        ));
    }
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    Ok(arr)
}

fn gen_custom_build_config() {
    println!("cargo:rerun-if-changed=custom_servers.json");
    println!("cargo:rerun-if-env-changed=CUSTOM_SERVERS_JSON");
    println!("cargo:rerun-if-env-changed=CUSTOM_UPDATE_GITHUB_REPO");
    println!("cargo:rerun-if-env-changed=CUSTOM_UPDATE_ED25519_PUBLIC_KEY");

    let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());

    // 1. Embedded multi-server profiles JSON
    let servers_json = match std::env::var("CUSTOM_SERVERS_JSON") {
        Ok(val) if !val.trim().is_empty() => val,
        _ => std::fs::read_to_string("custom_servers.json")
            .unwrap_or_else(|_| r#"{"auto_switch_enabled":true,"profiles":[]}"#.to_owned()),
    };
    std::fs::write(out_dir.join("custom_servers_embedded.json"), servers_json)
        .expect("failed to write custom_servers_embedded.json");

    // 2. Custom GitHub updater repo & Ed25519 public key
    let (owner, repo) = match std::env::var("CUSTOM_UPDATE_GITHUB_REPO") {
        Ok(val) if !val.trim().is_empty() => {
            let trimmed = val.trim();
            let mut parts = trimmed.split('/');
            match (parts.next(), parts.next(), parts.next()) {
                (Some(o), Some(r), None) if !o.is_empty() && !r.is_empty() => {
                    (o.to_owned(), r.to_owned())
                }
                _ => panic!("CUSTOM_UPDATE_GITHUB_REPO must be formatted as 'owner/repo', got '{trimmed}'"),
            }
        }
        _ => ("rustdesk".to_owned(), "rustdesk".to_owned()),
    };

    let default_pub_key: [u8; 32] = [
        52, 214, 32, 65, 191, 134, 137, 75, 157, 74, 67, 221, 150, 161, 118, 215, 218, 35, 236,
        156, 127, 120, 133, 156, 197, 141, 37, 22, 47, 106, 181, 177,
    ];
    let pub_key = match std::env::var("CUSTOM_UPDATE_ED25519_PUBLIC_KEY") {
        Ok(val) if !val.trim().is_empty() => {
            decode_base64_32(&val).expect("invalid CUSTOM_UPDATE_ED25519_PUBLIC_KEY")
        }
        _ => default_pub_key,
    };

    let generated = format!(
        "pub(crate) const CUSTOM_UPDATE_GITHUB_OWNER: &str = {owner:?};\n\
         pub(crate) const CUSTOM_UPDATE_GITHUB_REPO: &str = {repo:?};\n\
         pub(crate) const CUSTOM_UPDATE_ED25519_PUBLIC_KEY: [u8; 32] = {pub_key:?};\n"
    );
    std::fs::write(out_dir.join("custom_update_config.rs"), generated)
        .expect("failed to write custom_update_config.rs");
}

fn main() {
    hbb_common::gen_version();
    gen_custom_build_config();
    install_android_deps();
    #[cfg(all(windows, feature = "inline"))]
    build_manifest();
    #[cfg(windows)]
    build_windows();
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap();
    if target_os == "macos" {
        #[cfg(target_os = "macos")]
        build_mac();
        println!("cargo:rustc-link-lib=framework=ApplicationServices");
    }
    if target_os == "android" {
        build_android_ifaddrs();
    }
    println!("cargo:rerun-if-changed=build.rs");
}

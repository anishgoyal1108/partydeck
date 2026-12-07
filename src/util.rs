use crate::paths::{PATH_HOME, PATH_PARTY};

use dialog::{Choice, DialogBox};
use rfd::FileDialog;
use std::error::Error;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

pub fn msg(title: &str, contents: &str) {
    let _ = dialog::Message::new(contents).title(title).show();
}

pub fn yesno(title: &str, contents: &str) -> bool {
    if let Ok(prompt) = dialog::Question::new(contents).title(title).show() {
        if prompt == Choice::Yes {
            return true;
        }
    }
    false
}

pub fn dir_dialog() -> Result<PathBuf, Box<dyn Error>> {
    let dir = FileDialog::new()
        .set_title("Select Folder")
        .set_directory(&*PATH_HOME)
        .pick_folder()
        .ok_or_else(|| "No folder selected")?;
    Ok(dir)
}

pub fn file_dialog_relative(base_dir: &PathBuf) -> Result<PathBuf, Box<dyn Error>> {
    let file = FileDialog::new()
        .set_title("Select File")
        .set_directory(base_dir)
        .pick_file()
        .ok_or_else(|| "No file selected")?;

    if file.starts_with(base_dir) {
        let relative_path = file.strip_prefix(base_dir)?;
        Ok(relative_path.to_path_buf())
    } else {
        Err("Selected file is not within the base directory".into())
    }
}

pub fn copy_dir_recursive(src: &PathBuf, dest: &PathBuf) -> Result<(), Box<dyn Error>> {
    println!(
        "[partydeck] util::copy_dir_recursive - src: {}, dest: {}",
        src.display(),
        dest.display()
    );

    let walk_path = walk_dir(src)?;

    for entry in walk_path {
        let rel_path = entry.strip_prefix(src)?;
        let new_path = dest.join(rel_path);

        if entry.is_symlink() {
            let symlink_src = std::fs::read_link(entry)?;
            std::os::unix::fs::symlink(symlink_src, new_path)?;
        } else if entry.is_dir() {
            std::fs::create_dir_all(&new_path)?;
        } else {
            if let Some(parent) = new_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if new_path.exists() {
                std::fs::remove_file(&new_path)?;
            }

            std::fs::copy(entry, new_path)?;
        }
    }

    Ok(())
}

pub fn walk_dir(path: &PathBuf) -> io::Result<Vec<PathBuf>> {
    let mut paths = Vec::new();

    for entry in fs::read_dir(path)?.filter_map(|e| e.ok()) {
        let path = entry.path();
        if path.is_dir() && !path.is_symlink() {
            paths.push(path.clone());
            paths.extend(walk_dir(&path)?);
        } else {
            paths.push(path);
        }
    }

    Ok(paths)
}

pub fn zip_dir(src_dir: &PathBuf, dest: &PathBuf) -> Result<(), Box<dyn Error>> {
    let file = File::create(dest)?;
    let mut zip = ZipWriter::new(file);
    let options = SimpleFileOptions::default();

    for entry in walk_dir(src_dir)? {
        let name = entry.strip_prefix(src_dir)?;
        if entry.is_symlink() {
            let target = fs::read_link(&entry)?;
            zip.add_symlink_from_path(name, target, options)?;
        } else if entry.is_dir() {
            zip.add_directory_from_path(name, options)?;
        } else {
            zip.start_file_from_path(name, options)?;
            io::copy(&mut fs::File::open(&entry)?, &mut zip)?;
        }
    }

    zip.finish()?;
    Ok(())
}

pub fn get_installed_steamapps() -> Vec<Option<steamlocate::App>> {
    let mut games = Vec::new();
    games.push(None);

    if let Ok(steam_dir) = steamlocate::SteamDir::locate()
        && let Ok(libraries) = steam_dir.libraries()
    {
        for library in libraries {
            let library = match library {
                Ok(lib) => lib,
                Err(_) => continue,
            };

            for app in library.apps() {
                if let Ok(app) = app {
                    games.push(Some(app));
                }
            }
        }
    }

    return games;
}

fn is_mount_point(dir: &PathBuf) -> Result<bool, Box<dyn std::error::Error>> {
    if let Ok(status) = Command::new("mountpoint").arg(dir).status()
        && status.success()
    {
        Ok(true)
    } else {
        Ok(false)
    }
}

pub fn fuse_overlayfs_unmount_gamedirs() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = PATH_PARTY.join("tmp");

    let Ok(entries) = std::fs::read_dir(&tmp) else {
        return Err("Failed to read directory".into());
    };

    for entry_result in entries {
        if let Ok(entry) = entry_result
            && entry.path().is_dir()
            && entry.file_name().to_string_lossy().starts_with("game-")
            && is_mount_point(&entry.path())?
        {
            let status = Command::new("umount")
                .arg("-l")
                .arg("-v")
                .arg(entry.path())
                .status()?;
            if !status.success() {
                return Err(format!("Unmounting {} failed", entry.path().to_string_lossy()).into());
            }
        }
    }

    Ok(())
}

pub fn clear_tmp() -> Result<(), Box<dyn Error>> {
    let tmp = PATH_PARTY.join("tmp");

    if !tmp.exists() {
        return Ok(());
    }

    fuse_overlayfs_unmount_gamedirs()?;

    std::fs::remove_dir_all(&tmp)?;

    Ok(())
}

pub fn check_for_partydeck_update() -> bool {
    // Try to get the latest release tag from GitHub
    if let Ok(client) = reqwest::blocking::Client::new()
        .get("https://api.github.com/repos/partydeck/partydeck/releases/latest")
        .header("User-Agent", "partydeck")
        .send()
    {
        if let Ok(release) = client.json::<serde_json::Value>() {
            // Extract the tag name (vX.X.X format)
            if let Some(tag_name) = release["tag_name"].as_str() {
                // Strip the 'v' prefix
                let latest_version = tag_name.strip_prefix('v').unwrap_or(tag_name);

                // Get current version from env!
                let current_version = env!("CARGO_PKG_VERSION");

                // Compare versions directly
                return latest_version != current_version;
            }
        }
    }

    // Default to false if any part of the process fails
    false
}

// Sends the splitscreen script to the active KWin session through DBus
pub fn kwin_dbus_start_script(file: PathBuf) -> Result<(), Box<dyn Error>> {
    println!(
        "[partydeck] util::kwin_dbus_start_script - Loading script {}...",
        file.display()
    );
    if !file.exists() {
        return Err("[partydeck] util::kwin_dbus_start_script - Script file doesn't exist!".into());
    }

    let conn = zbus::blocking::Connection::session()?;
    let proxy = zbus::blocking::Proxy::new(
        &conn,
        "org.kde.KWin",
        "/Scripting",
        "org.kde.kwin.Scripting",
    )?;

    let _: i32 = proxy.call("loadScript", &(file.to_string_lossy(), "splitscreen"))?;
    println!("[partydeck] util::kwin_dbus_start_script - Script loaded. Starting...");
    let _: () = proxy.call("start", &())?;

    println!("[partydeck] util::kwin_dbus_start_script - KWin script started.");
    Ok(())
}

pub fn kwin_dbus_unload_script() -> Result<(), Box<dyn Error>> {
    println!("[partydeck] util::kwin_dbus_unload_script - Unloading splitscreen script...");
    let conn = zbus::blocking::Connection::session()?;
    let proxy = zbus::blocking::Proxy::new(
        &conn,
        "org.kde.KWin",
        "/Scripting",
        "org.kde.kwin.Scripting",
    )?;

    let _: bool = proxy.call("unloadScript", &("splitscreen"))?;

    println!("[partydeck] util::kwin_dbus_unload_script - Script unloaded.");
    Ok(())
}

// ---------- Audio sink helpers (PipeWire/PulseAudio via pactl) ----------

/// Names of the available audio sinks, via `pactl list short sinks`. Each name
/// is suitable for use as a per-instance `PULSE_SINK` value.
pub fn get_audio_sinks() -> Vec<String> {
    let mut sinks = Vec::new();
    let Ok(out) = Command::new("pactl").args(["list", "short", "sinks"]).output() else {
        return sinks;
    };
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        // columns: id \t name \t driver \t format \t state
        if let Some(name) = line.split('\t').nth(1) {
            if !name.is_empty() {
                sinks.push(name.to_string());
            }
        }
    }
    sinks
}

/// Creates a virtual (null) sink usable as a routing target that can be wired
/// to real hardware in a patchbay like qpwgraph. No-op if it already exists.
pub fn create_virtual_sink(name: &str) -> Result<(), Box<dyn Error>> {
    if get_audio_sinks().iter().any(|s| s == name) {
        return Ok(());
    }
    let status = Command::new("pactl")
        .args([
            "load-module",
            "module-null-sink",
            &format!("sink_name={name}"),
            &format!("sink_properties=device.description={name}"),
        ])
        .status()?;
    if !status.success() {
        return Err("pactl failed to create the virtual sink".into());
    }
    Ok(())
}

/// Unloads every null-sink module whose sink name starts with `prefix`.
pub fn remove_virtual_sinks(prefix: &str) -> Result<(), Box<dyn Error>> {
    let out = Command::new("pactl").args(["list", "short", "modules"]).output()?;
    let needle = format!("sink_name={prefix}");
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut cols = line.split('\t');
        let id = cols.next().unwrap_or("");
        let module = cols.next().unwrap_or("");
        let args = cols.next().unwrap_or("");
        if module == "module-null-sink" && args.contains(&needle) {
            let _ = Command::new("pactl").args(["unload-module", id]).status();
        }
    }
    Ok(())
}

/// Walk `root` recursively, returning the path (relative to `root`) of every
/// file named `filename`. Returns an empty vec if `root` doesn't exist.
pub fn find_files_named(root: &Path, filename: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().and_then(|n| n.to_str()) == Some(filename)
                && let Ok(rel) = path.strip_prefix(root)
            {
                out.push(rel.to_path_buf());
            }
        }
    }
    out
}


pub trait SanitizePath {
    fn sanitize_path(&self) -> String;
}

impl SanitizePath for String {
    fn sanitize_path(&self) -> String {
        if self.is_empty() {
            return String::new();
        }

        let mut sanitized = self.clone();

        // Remove potentially dangerous characters
        // Allow single quotes in paths since they are quoted when launching
        // commands. Double quotes would break the quoting though, so we still
        // strip those along with other potentially dangerous characters.
        let chars_to_sanitize = [';', '&', '|', '$', '`', '(', ')', '<', '>', '"', '\\', '/'];

        if chars_to_sanitize.iter().any(|&c| sanitized.contains(c)) {
            sanitized = sanitized
                .replace(";", "")
                .replace("&", "")
                .replace("|", "")
                .replace("$", "")
                .replace("`", "")
                .replace("(", "")
                .replace(")", "")
                .replace("<", "")
                .replace(">", "")
                .replace("\"", "")
                .replace("\\", "/") // Convert Windows backslashes to forward slashes
                .replace("//", "/"); // Remove any doubled slashes
        }

        // Prevent path traversal attacks
        while sanitized.contains("../") || sanitized.contains("./") {
            sanitized = sanitized.replace("../", "").replace("./", "");
        }

        // Remove leading slash to allow joining with other paths
        if sanitized.starts_with('/') {
            sanitized = sanitized[1..].to_string();
        }

        sanitized
    }
}

pub trait OsFmt {
    fn os_fmt(&self, win: bool) -> String;
}

impl OsFmt for String {
    fn os_fmt(&self, win: bool) -> String {
        if !win {
            return self.clone();
        } else {
            let path_fmt = self.replace("/", "\\");
            format!("Z:{}", path_fmt)
        }
    }
}

impl OsFmt for PathBuf {
    fn os_fmt(&self, win: bool) -> String {
        if !win {
            return self.to_string_lossy().to_string();
        } else {
            let path_fmt = self.to_string_lossy().replace("/", "\\");
            format!("Z:{}", path_fmt)
        }
    }
}

// ---------- GPU helpers (per-instance render-GPU pinning) ----------

/// A render-capable GPU found on the host.
#[derive(Clone, Debug, PartialEq)]
pub struct GpuDevice {
    /// PCI `vendor:device` in lowercase hex, e.g. `10de:aaaa`. This is the
    /// format `DRI_PRIME`, `MESA_VK_DEVICE_SELECT` and gamescope's
    /// `--prefer-vk-device` all accept.
    pub pci_id: String,
    /// Human label for the UI (from `lspci`, falling back to the pci id).
    pub name: String,
    /// PCI address, e.g. `0000:03:00.0`.
    pub bdf: String,
}

const VENDOR_NVIDIA: &str = "10de";
const VENDOR_AMD: &str = "1002";
const VENDOR_INTEL: &str = "8086";

fn read_sysfs_hex(path: &Path) -> Option<String> {
    let s = fs::read_to_string(path).ok()?;
    let s = s.trim().trim_start_matches("0x").to_lowercase();
    if s.is_empty() { None } else { Some(s) }
}

/// GPUs from `/sys/class/drm/card*/device`, one per PCI function, in card
/// order. Returns an empty list on non-DRM systems, so callers can hide the UI.
pub fn get_gpus() -> Vec<GpuDevice> {
    let mut gpus: Vec<GpuDevice> = Vec::new();
    let Ok(entries) = fs::read_dir("/sys/class/drm") else {
        return gpus;
    };
    let mut cards: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            n.starts_with("card") && !n.contains('-')
        })
        .collect();
    cards.sort();
    for card in cards {
        let dev = card.join("device");
        let (Some(vendor), Some(device)) =
            (read_sysfs_hex(&dev.join("vendor")), read_sysfs_hex(&dev.join("device")))
        else {
            continue;
        };
        let bdf = fs::read_link(&dev)
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default();
        if gpus.iter().any(|g| g.bdf == bdf && !bdf.is_empty()) {
            continue;
        }
        let pci_id = format!("{vendor}:{device}");
        let name = lspci_name(&bdf, &vendor).unwrap_or_else(|| pci_id.clone());
        gpus.push(GpuDevice { pci_id, name, bdf });
    }
    gpus
}

/// `lspci -mm` device name for a PCI address, if pciutils is installed.
fn lspci_name(bdf: &str, vendor_id: &str) -> Option<String> {
    if bdf.is_empty() {
        return None;
    }
    let out = Command::new("lspci").args(["-mm", "-s", bdf]).output().ok()?;
    let line = String::from_utf8_lossy(&out.stdout);
    // Format: slot "class" "vendor" "device" ... — the device is the 3rd quoted field.
    let fields: Vec<&str> = line.split('"').collect();
    let vendor = fields.get(3)?.trim();
    let device = fields.get(5)?.trim();
    if device.is_empty() {
        return None;
    }
    // Trim the marketing bracket ("TU117 [GeForce GTX 1650]" -> "GeForce GTX 1650").
    let short = match (device.find('['), device.rfind(']')) {
        (Some(a), Some(b)) if b > a => &device[a + 1..b],
        _ => device,
    };
    let vendor_short = match vendor_id {
        VENDOR_NVIDIA => "NVIDIA",
        VENDOR_AMD => "AMD",
        VENDOR_INTEL => "Intel",
        _ => vendor.split_whitespace().next().unwrap_or(vendor),
    };
    Some(format!("{vendor_short} {short}"))
}

fn first_existing(paths: &[&str]) -> Option<String> {
    paths.iter().find(|p| Path::new(p).exists()).map(|p| p.to_string())
}

/// Environment that pins a process tree to one GPU, as (key, Some(value)) to
/// set or (key, None) to unset. The unsets matter: the desktop session may
/// already carry the *other* vendor's pins (`VK_DRIVER_FILES`,
/// `MESA_VK_DEVICE_SELECT`, `__NV_PRIME_RENDER_OFFLOAD`, ...), and a leftover
/// one silently wins over the new selection.
///
/// `VK_DRIVER_FILES` + `VK_LOADER_DRIVERS_DISABLE` restrict the Vulkan loader
/// to the chosen vendor's ICD inside umu's pressure-vessel container, which
/// honours those variables when it imports host drivers.
/// `MESA_VK_DEVICE_SELECT=<id>!` then picks (and hides all but) the exact card
/// when the vendor has several, e.g. an AMD dGPU and an AMD iGPU.
pub fn gpu_env(pci_id: &str) -> Vec<(String, Option<String>)> {
    let pci_id = pci_id.to_lowercase();
    let vendor = pci_id.split(':').next().unwrap_or("");
    let set = |k: &str, v: String| (k.to_string(), Some(v));
    let unset = |k: &str| (k.to_string(), None);
    let mut env = vec![set("DRI_PRIME", pci_id.clone())];
    if vendor == VENDOR_NVIDIA {
        env.push(set("__NV_PRIME_RENDER_OFFLOAD", "1".into()));
        env.push(set("__VK_LAYER_NV_optimus", "NVIDIA_only".into()));
        env.push(set("__GLX_VENDOR_LIBRARY_NAME", "nvidia".into()));
        env.push(set("__EGL_VENDOR_LIBRARY_NAMES", "nvidia".into()));
        env.push(unset("__EGL_VENDOR_LIBRARY_FILENAMES"));
        env.push(unset("MESA_VK_DEVICE_SELECT"));
        env.push(set("VK_LOADER_DRIVERS_DISABLE", "*radeon*,*intel*,*lvp*,*virtio*".into()));
        match first_existing(&[
            "/usr/share/vulkan/icd.d/nvidia_icd.json",
            "/usr/share/vulkan/icd.d/nvidia_icd.x86_64.json",
            "/etc/vulkan/icd.d/nvidia_icd.json",
        ]) {
            Some(icd) => env.push(set("VK_DRIVER_FILES", icd)),
            None => env.push(unset("VK_DRIVER_FILES")),
        }
    } else {
        // Mesa vendors (AMD, Intel, ...).
        env.push(unset("__NV_PRIME_RENDER_OFFLOAD"));
        env.push(unset("__VK_LAYER_NV_optimus"));
        env.push(set("__GLX_VENDOR_LIBRARY_NAME", "mesa".into()));
        env.push(unset("__EGL_VENDOR_LIBRARY_NAMES"));
        match first_existing(&["/usr/share/glvnd/egl_vendor.d/50_mesa.json"]) {
            Some(p) => env.push(set("__EGL_VENDOR_LIBRARY_FILENAMES", p)),
            None => env.push(unset("__EGL_VENDOR_LIBRARY_FILENAMES")),
        }
        env.push(set("MESA_VK_DEVICE_SELECT", format!("{pci_id}!")));
        env.push(set("VK_LOADER_DRIVERS_DISABLE", "*nvidia*".into()));
        let icds: &[&str] = match vendor {
            VENDOR_AMD => &[
                "/usr/share/vulkan/icd.d/radeon_icd.x86_64.json",
                "/usr/share/vulkan/icd.d/radeon_icd.json",
            ],
            VENDOR_INTEL => &[
                "/usr/share/vulkan/icd.d/intel_icd.x86_64.json",
                "/usr/share/vulkan/icd.d/intel_icd.json",
            ],
            _ => &[],
        };
        match first_existing(icds) {
            Some(icd) => env.push(set("VK_DRIVER_FILES", icd)),
            None => env.push(unset("VK_DRIVER_FILES")),
        }
    }
    env
}

#[cfg(test)]
mod gpu_tests {
    use super::*;

    fn get<'a>(env: &'a [(String, Option<String>)], k: &str) -> Option<&'a Option<String>> {
        env.iter().find(|(key, _)| key == k).map(|(_, v)| v)
    }

    #[test]
    fn nvidia_pins_offload_and_unsets_mesa_select() {
        let env = gpu_env("10de:aaaa");
        assert_eq!(get(&env, "DRI_PRIME"), Some(&Some("10de:aaaa".to_string())));
        assert_eq!(get(&env, "__NV_PRIME_RENDER_OFFLOAD"), Some(&Some("1".to_string())));
        assert_eq!(get(&env, "__VK_LAYER_NV_optimus"), Some(&Some("NVIDIA_only".to_string())));
        assert_eq!(get(&env, "MESA_VK_DEVICE_SELECT"), Some(&None));
        assert_eq!(get(&env, "__GLX_VENDOR_LIBRARY_NAME"), Some(&Some("nvidia".to_string())));
        assert!(get(&env, "VK_LOADER_DRIVERS_DISABLE").unwrap().as_deref().unwrap().contains("*radeon*"));
        assert!(get(&env, "VK_DRIVER_FILES").is_some());
    }

    #[test]
    fn amd_pins_exact_device_and_drops_nvidia() {
        let env = gpu_env("1002:bbbb");
        assert_eq!(get(&env, "MESA_VK_DEVICE_SELECT"), Some(&Some("1002:bbbb!".to_string())));
        assert_eq!(get(&env, "__NV_PRIME_RENDER_OFFLOAD"), Some(&None));
        assert_eq!(get(&env, "__VK_LAYER_NV_optimus"), Some(&None));
        assert_eq!(get(&env, "__GLX_VENDOR_LIBRARY_NAME"), Some(&Some("mesa".to_string())));
        assert_eq!(get(&env, "VK_LOADER_DRIVERS_DISABLE"), Some(&Some("*nvidia*".to_string())));
    }

    #[test]
    fn every_key_one_vendor_sets_is_touched_by_the_other() {
        // Switching an instance from one vendor to the other must never leave a
        // stale pin behind.
        let nv: Vec<String> = gpu_env("10de:aaaa").into_iter().map(|(k, _)| k).collect();
        let amd: Vec<String> = gpu_env("1002:bbbb").into_iter().map(|(k, _)| k).collect();
        for k in &nv { assert!(amd.contains(k), "{k} set by nvidia but not touched by amd"); }
        for k in &amd { assert!(nv.contains(k), "{k} set by amd but not touched by nvidia"); }
    }

    #[test]
    fn get_gpus_does_not_panic() {
        let _ = get_gpus();
    }
}

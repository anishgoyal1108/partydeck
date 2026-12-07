//! Preset wizard: turn an installed Steam game into a working multi-instance
//! handler with a few clicks.
//!
//! Split in two phases so everything is unit-testable and a failed second
//! phase can't corrupt a handler:
//! 1. [`scan_game_dir`] + [`apply_scan_to_handler`] — pure: inspect the game
//!    dir, then prefill the in-memory [`Handler`] (exec/args/env/flags).
//! 2. [`wire_overlay_files`] — IO, runs after `save_to_json` (it needs
//!    `path_handler`): stages the Goldberg "mode A" DLLs, `steam_appid.txt`
//!    and EOS emulator files into the handler's `overlay/`, which the
//!    fuse-overlayfs mount then layers over the real game dir at launch
//!    (`lowerdir=overlay:gameroot` — leftmost wins, so an overlay file
//!    shadows the game's own copy at the identical relative path).
//!
//! Nothing here is game- or franchise-specific: templates are baseline
//! presets the user picks from and freely edits, and every capability is an
//! independent toggle annotated with what the scan actually found.

use crate::handler::{HANDLER_SPEC_CURRENT_VERSION, Handler};
use crate::launch::build_eos_config;

use std::error::Error;
use std::path::{Path, PathBuf};

/// Directory walk limits. UE games bury their Steamworks DLL as deep as
/// `Engine/Binaries/ThirdParty/Steamworks/Steamv1xx/Win64/steam_api64.dll`
/// (7 components), and some ship one extra wrapper dir above that.
const SCAN_MAX_DEPTH: usize = 8;
const SCAN_MAX_ENTRIES: usize = 50_000;

/// Executables that are never the game: crash handlers, installers,
/// redistributables, anti-cheat services, browser subprocesses.
const HELPER_EXE_PATTERNS: &[&str] = &[
    "unitycrashhandler",
    "crashreport",
    "crashsender",
    "unrealcefsubprocess",
    "epicwebhelper",
    "setup",
    "install",
    "vcredist",
    "vc_redist",
    "dxsetup",
    "dxwebsetup",
    "dotnet",
    "oalinst",
    "physx",
    "easyanticheat",
    "eac_launcher",
    "uninst",
    "touchup",
    "activation",
    "cleanup",
    "repair",
    "winject",
];

/// Directories that only contain redistributables/installers — never worth
/// descending into (and they're full of helper exes that pollute ranking).
const SKIP_DIR_PATTERNS: &[&str] = &["redist", "installer", "directx", "dotnet", "vcredist"];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Engine {
    Unreal,
    Unity,
    Source,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bits {
    X64,
    X32,
}

/// A Steam/EOS SDK DLL found in the game dir, at its path relative to the
/// game root — mode-A staging must mirror this exact relative path.
#[derive(Clone, Debug)]
pub struct DllHit {
    pub rel: PathBuf,
    pub bits: Bits,
}

/// A `game_null_paths` candidate the user can tick (all default off).
#[derive(Clone, Debug)]
pub struct NullPathSuggestion {
    pub rel: String,
    pub reason: String,
    pub checked: bool,
}

#[derive(Clone, Debug, Default)]
pub struct GameScan {
    pub root: PathBuf,
    /// Windows exe candidates (rel paths), best guess first.
    pub exe_candidates: Vec<String>,
    /// Index into `exe_candidates` (UI dropdown).
    pub selected_exe: usize,
    pub engine: Engine,
    /// Every `steam_api(64).dll` in the game dir.
    pub steam_api_dlls: Vec<DllHit>,
    /// Every `EOSSDK-Win{64,32}-Shipping.dll` in the game dir.
    pub eos_dlls: Vec<DllHit>,
    pub null_path_suggestions: Vec<NullPathSuggestion>,
    /// Native Linux entry points (rel paths) — informational, for native games.
    pub linux_binaries: Vec<String>,
    /// True if the walk hit its entry cap (results may be incomplete).
    pub truncated: bool,
}

impl GameScan {
    pub fn selected_exe_rel(&self) -> Option<&str> {
        self.exe_candidates.get(self.selected_exe).map(|s| s.as_str())
    }
}

/// Baseline templates. A template only presets the wizard's toggles/fields —
/// nothing is hardcoded to a game; the user can flip anything afterwards.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PresetTemplate {
    #[default]
    SteamworksCoop,
    EosCoop,
    NativeLan,
    CoopMod,
    AltLauncher,
    Custom,
}

impl PresetTemplate {
    pub const ALL: [PresetTemplate; 6] = [
        PresetTemplate::SteamworksCoop,
        PresetTemplate::EosCoop,
        PresetTemplate::NativeLan,
        PresetTemplate::CoopMod,
        PresetTemplate::AltLauncher,
        PresetTemplate::Custom,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            PresetTemplate::SteamworksCoop => "Steamworks co-op (Goldberg)",
            PresetTemplate::EosCoop => "EOS co-op (Goldberg + Nemirtingas)",
            PresetTemplate::NativeLan => "Native LAN / no emu",
            PresetTemplate::CoopMod => "Co-op mod",
            PresetTemplate::AltLauncher => "Alt-launcher / client",
            PresetTemplate::Custom => "Blank / custom",
        }
    }

    /// One-line suggestion text shown under the template picker.
    pub fn hint(&self) -> &'static str {
        match self {
            PresetTemplate::SteamworksCoop => {
                "Co-op runs on Steam lobbies/P2P (most Steam co-op games). Goldberg gives each instance its own Steam identity over LAN."
            }
            PresetTemplate::EosCoop => {
                "Game ships EOSSDK and does multiplayer via Epic Online Services (many Unreal Engine titles). Needs the Nemirtingas emulator DLL."
            }
            PresetTemplate::NativeLan => {
                "Game has built-in LAN or direct-IP hosting. No Steam emulation needed."
            }
            PresetTemplate::CoopMod => {
                "Multiplayer comes from a mod installed into the game. Goldberg gives instances distinct identities; install the mod into the real game first."
            }
            PresetTemplate::AltLauncher => {
                "Runs a third-party client/launcher exe. May need winetricks verbs (e.g. 'steam') installed into each prefix."
            }
            PresetTemplate::Custom => "Start from a blank slate; set everything yourself.",
        }
    }
}

/// Wizard UI state, kept on `PartyApp` while the wizard section is open.
pub struct WizardState {
    pub scan: GameScan,
    pub template: PresetTemplate,
    /// Stage Goldberg regular `steam_api(64).dll` over the game's own copies
    /// ("mode A") and enable the Steam client emulation env.
    pub wire_goldberg: bool,
    /// Stage the Nemirtingas EOS emulator DLL + config and enable `eos`.
    pub wire_eos: bool,
    /// Provision winetricks verbs into each Proton prefix at launch.
    pub wire_winetricks: bool,
    /// Space-separated verb list for the editable UI field.
    pub winetricks_verbs: String,
    /// Copy the game's Steam library icon as the handler icon.
    pub fetch_icon: bool,
    /// Whether the user's EOS emulator stash (`PATH_PARTY/eos_emu`) holds a
    /// DLL — checked once at scan time by the UI, shown as a hint.
    pub eos_stash_present: bool,
}

impl WizardState {
    pub fn from_scan(scan: GameScan, win: bool) -> Self {
        let template = default_template(&scan, win);
        let mut w = Self {
            wire_goldberg: false,
            wire_eos: false,
            wire_winetricks: false,
            winetricks_verbs: String::new(),
            fetch_icon: true,
            eos_stash_present: false,
            template,
            scan,
        };
        w.apply_template();
        w
    }

    /// Reset the toggles to the template's baseline (detection-aware where it
    /// matters). Called when the user picks a template; everything stays
    /// editable afterwards.
    pub fn apply_template(&mut self) {
        let has_steam_dll = !self.scan.steam_api_dlls.is_empty();
        let has_eos_dll = !self.scan.eos_dlls.is_empty();
        match self.template {
            PresetTemplate::SteamworksCoop => {
                self.wire_goldberg = true;
                self.wire_eos = false;
                self.wire_winetricks = false;
            }
            PresetTemplate::EosCoop => {
                self.wire_goldberg = true;
                self.wire_eos = true;
                self.wire_winetricks = false;
            }
            PresetTemplate::NativeLan => {
                self.wire_goldberg = false;
                self.wire_eos = false;
                self.wire_winetricks = false;
            }
            PresetTemplate::CoopMod => {
                self.wire_goldberg = true;
                self.wire_eos = false;
                self.wire_winetricks = false;
            }
            PresetTemplate::AltLauncher => {
                self.wire_goldberg = false;
                self.wire_eos = false;
                self.wire_winetricks = true;
                if self.winetricks_verbs.is_empty() {
                    self.winetricks_verbs = "steam".to_string();
                }
            }
            PresetTemplate::Custom => {
                self.wire_goldberg = has_steam_dll;
                self.wire_eos = has_eos_dll;
                self.wire_winetricks = false;
            }
        }
    }
}

/// Pick the template a fresh scan most likely wants.
pub fn default_template(scan: &GameScan, win: bool) -> PresetTemplate {
    if !scan.eos_dlls.is_empty() {
        PresetTemplate::EosCoop
    } else if !scan.steam_api_dlls.is_empty() && win {
        PresetTemplate::SteamworksCoop
    } else if !win {
        PresetTemplate::NativeLan
    } else {
        PresetTemplate::Custom
    }
}

/// Engine-appropriate default launch args (all use the `$WIDTH`/`$HEIGHT`
/// per-instance substitution from launch.rs).
pub fn engine_args(engine: Engine) -> &'static str {
    match engine {
        Engine::Unreal => "-windowed -ResX=$WIDTH -ResY=$HEIGHT",
        Engine::Unity => "-screen-fullscreen 0 -screen-width $WIDTH -screen-height $HEIGHT",
        Engine::Source => "-novid -windowed -w $WIDTH -h $HEIGHT",
        Engine::Unknown => "",
    }
}

// ---------------------------------------------------------------------------
// Phase 1a: scanning
// ---------------------------------------------------------------------------

struct WalkEntry {
    abs: PathBuf,
    rel: PathBuf,
    is_dir: bool,
    size: u64,
}

/// Bounded, symlink-safe walk of the game dir (never uses the unbounded
/// `util::walk_dir` — game dirs can hold hundreds of thousands of files).
fn walk_bounded(root: &Path) -> (Vec<WalkEntry>, bool) {
    let mut out = Vec::new();
    let mut truncated = false;
    // (dir, depth) — depth of entries inside root's top level is 1.
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];

    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if out.len() >= SCAN_MAX_ENTRIES {
                truncated = true;
                return (out, truncated);
            }
            let abs = entry.path();
            let Ok(rel) = abs.strip_prefix(root).map(|p| p.to_path_buf()) else {
                continue;
            };
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                let name = abs
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let skip = SKIP_DIR_PATTERNS.iter().any(|p| name.contains(p));
                out.push(WalkEntry { abs: abs.clone(), rel, is_dir: true, size: 0 });
                if !skip && depth + 1 < SCAN_MAX_DEPTH {
                    stack.push((abs, depth + 1));
                }
            } else {
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                out.push(WalkEntry { abs, rel, is_dir: false, size });
            }
        }
    }
    (out, truncated)
}

fn is_helper_exe(rel: &Path) -> bool {
    let name = rel
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    HELPER_EXE_PATTERNS.iter().any(|p| name.contains(p))
}

fn ext_lower(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn file_name_lower(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Inspect a game directory. Pure directory analysis — no PartyDeck state.
pub fn scan_game_dir(root: &Path) -> GameScan {
    let (entries, truncated) = walk_bounded(root);

    let mut scan = GameScan {
        root: root.to_path_buf(),
        truncated,
        ..GameScan::default()
    };

    let mut exes: Vec<(&WalkEntry, String)> = Vec::new(); // (entry, rel lowercase)
    let mut unity_player_dirs: Vec<PathBuf> = Vec::new();
    let mut has_engine_dir = false;
    let mut has_shipping_exe = false;
    let mut has_source_marker = false;
    let mut d3d12_dirs: Vec<PathBuf> = Vec::new();

    for e in &entries {
        let rel_lower = e.rel.to_string_lossy().to_lowercase();
        let name = file_name_lower(&e.rel);

        if e.is_dir {
            if e.rel.components().count() == 1 && name == "engine" {
                has_engine_dir = true;
            }
            continue;
        }

        match ext_lower(&e.rel).as_str() {
            "exe" => {
                if name == "hl2.exe" || name == "srcds.exe" {
                    has_source_marker = true;
                }
                if name.ends_with("-win64-shipping.exe") || name.ends_with("-win32-shipping.exe") {
                    has_shipping_exe = true;
                }
                if !is_helper_exe(&e.rel) {
                    exes.push((e, rel_lower.clone()));
                }
            }
            "dll" => match name.as_str() {
                "steam_api64.dll" => scan.steam_api_dlls.push(DllHit {
                    rel: e.rel.clone(),
                    bits: Bits::X64,
                }),
                "steam_api.dll" => scan.steam_api_dlls.push(DllHit {
                    rel: e.rel.clone(),
                    bits: Bits::X32,
                }),
                "eossdk-win64-shipping.dll" => scan.eos_dlls.push(DllHit {
                    rel: e.rel.clone(),
                    bits: Bits::X64,
                }),
                "eossdk-win32-shipping.dll" => scan.eos_dlls.push(DllHit {
                    rel: e.rel.clone(),
                    bits: Bits::X32,
                }),
                "unityplayer.dll" => {
                    if let Some(parent) = e.rel.parent() {
                        unity_player_dirs.push(parent.to_path_buf());
                    }
                }
                "d3d12core.dll" => {
                    if let Some(parent) = e.rel.parent() {
                        // Agility SDK runtime dir (usually ".../D3D12/")
                        if !parent.as_os_str().is_empty() {
                            d3d12_dirs.push(parent.to_path_buf());
                        }
                    }
                }
                "sl.interposer.dll" => scan.null_path_suggestions.push(NullPathSuggestion {
                    rel: e.rel.to_string_lossy().to_string(),
                    reason: "NVIDIA Streamline interposer (DLSS/frame-gen) — mask if the game crashes at renderer init under Proton".to_string(),
                    checked: false,
                }),
                _ => {}
            },
            "sh" => {
                if name == "hl2.sh" {
                    has_source_marker = true;
                }
                if e.rel.components().count() <= 2 {
                    scan.linux_binaries.push(e.rel.to_string_lossy().to_string());
                }
            }
            "mp4" | "bik" | "wmv" | "webm" => {
                let stem_hit = ["intro", "logo", "legal", "splash", "startup"]
                    .iter()
                    .any(|k| name.contains(k));
                if stem_hit && rel_lower.contains("movies") {
                    scan.null_path_suggestions.push(NullPathSuggestion {
                        rel: e.rel.to_string_lossy().to_string(),
                        reason: "Intro/logo movie — mask to skip startup videos".to_string(),
                        checked: false,
                    });
                }
            }
            "" => {
                // Extensionless file near the root with the exec bit: probably a
                // native Linux binary. Confirm via ELF magic to skip data blobs.
                if e.rel.components().count() <= 2 && is_elf_executable(&e.abs) {
                    scan.linux_binaries.push(e.rel.to_string_lossy().to_string());
                }
            }
            _ => {}
        }
    }

    // DLSS/Streamline plugin dirs (UE layout: .../DLSS/Binaries/ThirdParty/Win64)
    for e in &entries {
        if !e.is_dir {
            continue;
        }
        let rel_lower = e.rel.to_string_lossy().to_lowercase();
        if file_name_lower(&e.rel) == "win64"
            && rel_lower.contains("thirdparty")
            && (rel_lower.contains("dlss") || rel_lower.contains("streamline"))
        {
            scan.null_path_suggestions.push(NullPathSuggestion {
                rel: e.rel.to_string_lossy().to_string(),
                reason: "DLSS/Streamline plugin binaries — mask if the game crashes at renderer init under Proton".to_string(),
                checked: false,
            });
        }
    }
    for dir in d3d12_dirs {
        scan.null_path_suggestions.push(NullPathSuggestion {
            rel: dir.to_string_lossy().to_string(),
            reason: "Bundled D3D12 Agility SDK — mask so VKD3D-Proton's own D3D12 is used if the game crashes at renderer init".to_string(),
            checked: false,
        });
    }

    // Engine detection.
    scan.engine = if has_shipping_exe || (has_engine_dir && !exes.is_empty()) {
        Engine::Unreal
    } else if !unity_player_dirs.is_empty() {
        Engine::Unity
    } else if has_source_marker {
        Engine::Source
    } else {
        Engine::Unknown
    };

    // Exe ranking: lower score = better.
    //   0: UE `*-Win64-Shipping.exe` under a Binaries/Win64 dir
    //   1: exe in the same dir as UnityPlayer.dll
    //   2: exe at the top level of the game dir
    //   3: everything else
    // Ties break by size (bigger = more likely the real game), then path.
    let mut ranked: Vec<(u8, u64, String)> = exes
        .iter()
        .map(|(e, rel_lower)| {
            let name = file_name_lower(&e.rel);
            let parent = e.rel.parent().unwrap_or(Path::new(""));
            let score = if name.ends_with("-win64-shipping.exe")
                && rel_lower.contains("binaries")
            {
                0
            } else if unity_player_dirs.iter().any(|d| d == parent) {
                1
            } else if e.rel.components().count() == 1 {
                2
            } else {
                3
            };
            (score, e.size, e.rel.to_string_lossy().to_string())
        })
        .collect();
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then(a.2.cmp(&b.2)));
    scan.exe_candidates = ranked.into_iter().map(|(_, _, p)| p).collect();
    scan.selected_exe = 0;

    scan.steam_api_dlls.sort_by(|a, b| a.rel.cmp(&b.rel));
    scan.eos_dlls.sort_by(|a, b| a.rel.cmp(&b.rel));
    scan.linux_binaries.sort();

    scan
}

fn is_elf_executable(path: &Path) -> bool {
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.permissions().mode() & 0o111 == 0 {
        return false;
    }
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic).is_ok() && &magic == b"\x7fELF"
}

// ---------------------------------------------------------------------------
// Phase 1b: pure handler prefill
// ---------------------------------------------------------------------------

/// Merge DLL-override entries into a handler `env` string without duplicating
/// or clobbering anything the user already set. The env format is
/// whitespace-separated `KEY=VALUE` pairs (launch.rs splits on whitespace), so
/// the merged `WINEDLLOVERRIDES` value must stay space-free
/// (`steam_api64=n,b;steam_api=n,b`).
pub fn merge_dll_overrides(env: &str, adds: &[&str]) -> String {
    let mut others: Vec<String> = Vec::new();
    let mut overrides: Vec<String> = Vec::new();

    for pair in env.split_whitespace() {
        match pair.split_once('=') {
            Some(("WINEDLLOVERRIDES", value)) => {
                overrides.extend(value.split(';').filter(|s| !s.is_empty()).map(String::from));
            }
            _ => others.push(pair.to_string()),
        }
    }

    for add in adds {
        // Dedup by the DLL name on the left of '='.
        let dll = add.split('=').next().unwrap_or(add);
        if !overrides
            .iter()
            .any(|o| o.split('=').next().unwrap_or(o).eq_ignore_ascii_case(dll))
        {
            overrides.push(add.to_string());
        }
    }

    if !overrides.is_empty() {
        others.push(format!("WINEDLLOVERRIDES={}", overrides.join(";")));
    }
    others.join(" ")
}

/// Prefill the in-memory handler from the wizard state. Pure — no filesystem
/// access, safe to call every time Save is clicked while the wizard is open.
pub fn apply_scan_to_handler(h: &mut Handler, w: &WizardState) {
    h.spec_ver = HANDLER_SPEC_CURRENT_VERSION;

    // Exec: the wizard dropdown normally keeps h.exec in sync; this is the
    // fallback so a save with an untouched dropdown still gets the best guess.
    if h.exec.is_empty()
        && let Some(exe) = w.scan.selected_exe_rel()
    {
        h.exec = exe.to_string();
    }

    // Engine-appropriate default args — only when the user hasn't set any.
    if h.args.is_empty() {
        h.args = engine_args(w.scan.engine).to_string();
    }

    if w.wire_goldberg {
        // Mode A needs `use_goldberg` too: it supplies GseSavePath (where the
        // per-profile pinned SteamID config lives), SteamAppUser/SteamAppId
        // env, and the per-profile steam_appid.txt.
        h.use_goldberg = true;
        let mut adds: Vec<&str> = Vec::new();
        if w.scan.steam_api_dlls.iter().any(|d| d.bits == Bits::X64) {
            adds.push("steam_api64=n,b");
        }
        if w.scan.steam_api_dlls.iter().any(|d| d.bits == Bits::X32) {
            adds.push("steam_api=n,b");
        }
        h.env = merge_dll_overrides(&h.env, &adds);
    }

    if w.wire_eos {
        h.eos.enabled = true;
        // launch.rs auto-appends the Win64 EOS override; Win32 it does not.
        if w.scan.eos_dlls.iter().any(|d| d.bits == Bits::X32) {
            h.env = merge_dll_overrides(&h.env, &["EOSSDK-Win32-Shipping=n,b"]);
        }
        // EOS games (UE, typically) tend to race their lobby discovery when
        // instances start simultaneously.
        if h.pause_between_starts.is_none() {
            h.pause_between_starts = Some(10.0);
        }
    }

    if w.wire_winetricks {
        // Normalize to single-space separation (same format as env/args).
        h.winetricks_verbs = w
            .winetricks_verbs
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
    } else {
        h.winetricks_verbs.clear();
    }

    // Checked null-path suggestions, deduplicated against what's already set.
    for s in w.scan.null_path_suggestions.iter().filter(|s| s.checked) {
        if !h.game_null_paths.contains(&s.rel) {
            h.game_null_paths.push(s.rel.clone());
        }
    }
}

// ---------------------------------------------------------------------------
// Phase 2: overlay wiring (IO, needs a saved handler)
// ---------------------------------------------------------------------------

/// Stage mode-A/EOS files into the saved handler's `overlay/`. Idempotent:
/// DLLs and `steam_appid.txt` are overwritten deterministically; an existing
/// `NemirtingasEpicEmu.json` is never clobbered (it may hold user tweaks —
/// launch stamps per-instance identities into the mounted copies anyway).
///
/// `goldberg_src` is the bundled goldberg resource dir (`PATH_RES/goldberg`),
/// `eos_stash` the user-supplied emulator dir (`PATH_PARTY/eos_emu`). Both are
/// injected for testability. Returns a human-readable action log.
pub fn wire_overlay_files(
    h: &Handler,
    w: &WizardState,
    goldberg_src: &Path,
    eos_stash: &Path,
) -> Result<Vec<String>, Box<dyn Error>> {
    if !h.is_saved_handler() {
        return Err("Handler must be saved before wiring overlay files".into());
    }
    let overlay = h.path_handler.join("overlay");
    let mut log = Vec::new();

    if w.wire_goldberg {
        for hit in &w.scan.steam_api_dlls {
            let dll_name = match hit.bits {
                Bits::X64 => "steam_api64.dll",
                Bits::X32 => "steam_api.dll",
            };
            let src = goldberg_src.join("win_regular").join(dll_name);
            if !src.exists() {
                return Err(format!(
                    "Bundled Goldberg DLL missing: {} — rebuild PartyDeck with the download_deps feature and reinstall",
                    src.display()
                )
                .into());
            }
            let dest = overlay.join(&hit.rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&src, &dest)?;
            log.push(format!("Goldberg {} -> overlay/{}", dll_name, hit.rel.display()));

            if let Some(appid) = h.steam_appid
                && let Some(parent) = dest.parent()
            {
                std::fs::write(parent.join("steam_appid.txt"), appid.to_string())?;
                log.push(format!(
                    "steam_appid.txt ({appid}) next to overlay/{}",
                    hit.rel.display()
                ));
            }
        }
    }

    if w.wire_eos {
        for hit in &w.scan.eos_dlls {
            let dll_name = match hit.bits {
                Bits::X64 => "EOSSDK-Win64-Shipping.dll",
                Bits::X32 => "EOSSDK-Win32-Shipping.dll",
            };
            let src = eos_stash.join(dll_name);
            let dest = overlay.join(&hit.rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            if src.exists() {
                std::fs::copy(&src, &dest)?;
                log.push(format!("EOS emulator {} -> overlay/{}", dll_name, hit.rel.display()));
            } else if let Some(parent) = dest.parent() {
                std::fs::write(
                    parent.join("PLACE_EOS_EMU_DLL_HERE.txt"),
                    format!(
                        "Drop the Nemirtingas EOS emulator '{dll_name}' into this folder\n\
                         (replacing this note), or put it in {} and re-save the handler\n\
                         so the wizard stages it automatically. PartyDeck cannot ship this\n\
                         DLL itself.\n",
                        eos_stash.display()
                    ),
                )?;
                log.push(format!(
                    "EOS emulator not found in {} — placeholder written at overlay/{}",
                    eos_stash.display(),
                    parent
                        .strip_prefix(&overlay)
                        .unwrap_or(parent)
                        .join("PLACE_EOS_EMU_DLL_HERE.txt")
                        .display()
                ));
            }
        }

        // Static fallback config next to the exe: `from_json` auto-enables EOS
        // off its presence, and launch overwrites the mounted copy with a
        // per-instance identity. Never clobber an existing one.
        if let Some(exedir) = Path::new(&h.exec).parent() {
            let cfg_path = overlay.join(exedir).join("NemirtingasEpicEmu.json");
            if !cfg_path.exists() {
                if let Some(parent) = cfg_path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let cfg = build_eos_config(
                    &h.eos,
                    "DefaultName",
                    "000102030405060708090a0b0c0d0e0f",
                    "0f0e0d0c0b0a09080706050403020100",
                );
                std::fs::write(&cfg_path, serde_json::to_string_pretty(&cfg)?)?;
                log.push(format!(
                    "EOS config template -> overlay/{}/NemirtingasEpicEmu.json",
                    exedir.display()
                ));
            }
        }
    }

    Ok(log)
}

/// Copy the game's Steam library icon into the handler dir as `icon.jpg`.
/// The librarycache layout is `<steam_root>/appcache/librarycache/<appid>/`
/// holding a 40-hex-named square client icon jpg plus header/hero art.
pub fn fetch_steam_icon(handler_dir: &Path, steam_root: &Path, appid: u32) -> Option<PathBuf> {
    let cache = steam_root
        .join("appcache/librarycache")
        .join(appid.to_string());

    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&cache) {
        for entry in entries.flatten() {
            let path = entry.path();
            if ext_lower(&path) != "jpg" {
                continue;
            }
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            if stem.len() == 40 && stem.chars().all(|c| c.is_ascii_hexdigit()) {
                candidates.push(path);
            }
        }
    }
    candidates.sort();
    let src = candidates
        .into_iter()
        .next()
        .or_else(|| {
            let header = cache.join("header.jpg");
            header.exists().then_some(header)
        })?;

    let dest = handler_dir.join("icon.jpg");
    std::fs::copy(&src, &dest).ok()?;
    Some(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("partydeck_wizard_{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(root: &Path, rel: &str) {
        touch_with(root, rel, b"x");
    }

    fn touch_with(root: &Path, rel: &str, content: &[u8]) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }

    fn ue_tree(root: &Path) {
        touch(root, "Game.exe"); // stub launcher
        touch_with(
            root,
            "MyGame/Binaries/Win64/MyGame-Win64-Shipping.exe",
            &[0u8; 4096],
        );
        touch(root, "Engine/placeholder.txt");
        std::fs::create_dir_all(root.join("Engine/Binaries")).unwrap();
        touch(
            root,
            "Engine/Binaries/ThirdParty/Steamworks/Steamv151/Win64/steam_api64.dll",
        );
        touch(root, "MyGame/Binaries/Win64/EOSSDK-Win64-Shipping.dll");
        touch(root, "MyGame/Binaries/Win64/D3D12/D3D12Core.dll");
        touch(root, "MyGame/Plugins/DLSS/Binaries/ThirdParty/Win64/nvngx_dlss.dll");
        touch(root, "MyGame/Binaries/Win64/UnrealCEFSubProcess.exe");
        touch(root, "MyGame/Content/Movies/Company_Logo_Intro.mp4");
    }

    #[test]
    fn scan_detects_unreal_layout() {
        let root = tmp("ue");
        ue_tree(&root);

        let scan = scan_game_dir(&root);
        assert_eq!(scan.engine, Engine::Unreal);
        // Shipping exe preferred over the top-level stub; CEF helper excluded.
        assert_eq!(
            scan.selected_exe_rel().unwrap(),
            "MyGame/Binaries/Win64/MyGame-Win64-Shipping.exe"
        );
        assert!(
            !scan
                .exe_candidates
                .iter()
                .any(|e| e.contains("UnrealCEFSubProcess")),
            "helper exe must be excluded: {:?}",
            scan.exe_candidates
        );
        // Deep Steamworks DLL found (depth 7).
        assert_eq!(scan.steam_api_dlls.len(), 1);
        assert_eq!(scan.steam_api_dlls[0].bits, Bits::X64);
        assert_eq!(scan.eos_dlls.len(), 1);
        // Null-path suggestions: D3D12 dir, DLSS ThirdParty/Win64 dir, intro movie.
        let rels: Vec<&str> = scan
            .null_path_suggestions
            .iter()
            .map(|s| s.rel.as_str())
            .collect();
        assert!(rels.contains(&"MyGame/Binaries/Win64/D3D12"), "{rels:?}");
        assert!(
            rels.contains(&"MyGame/Plugins/DLSS/Binaries/ThirdParty/Win64"),
            "{rels:?}"
        );
        assert!(
            rels.contains(&"MyGame/Content/Movies/Company_Logo_Intro.mp4"),
            "{rels:?}"
        );
        assert!(scan.null_path_suggestions.iter().all(|s| !s.checked));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_detects_unity_layout() {
        let root = tmp("unity");
        touch(&root, "UnityPlayer.dll");
        touch_with(&root, "Example.exe", &[0u8; 2048]);
        touch(&root, "UnityCrashHandler64.exe");
        touch(&root, "Example_Data/Plugins/x86/steam_api.dll");

        let scan = scan_game_dir(&root);
        assert_eq!(scan.engine, Engine::Unity);
        assert_eq!(scan.selected_exe_rel().unwrap(), "Example.exe");
        assert!(!scan.exe_candidates.iter().any(|e| e.contains("CrashHandler")));
        assert_eq!(scan.steam_api_dlls.len(), 1);
        assert_eq!(scan.steam_api_dlls[0].bits, Bits::X32);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_skips_redist_dirs_and_respects_depth() {
        let root = tmp("caps");
        touch(&root, "_CommonRedist/vcredist_x64.exe");
        // Too deep to be found (depth 9).
        touch(&root, "a/b/c/d/e/f/g/h/steam_api64.dll");
        touch_with(&root, "Game.exe", &[0u8; 128]);

        let scan = scan_game_dir(&root);
        assert!(scan.exe_candidates.iter().all(|e| !e.contains("vcredist")));
        assert!(scan.steam_api_dlls.is_empty(), "{:?}", scan.steam_api_dlls);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn merge_dll_overrides_dedups_and_preserves() {
        // Fresh env.
        assert_eq!(
            merge_dll_overrides("", &["steam_api64=n,b"]),
            "WINEDLLOVERRIDES=steam_api64=n,b"
        );
        // Existing overrides + other vars preserved, no duplicates.
        let env = "GAMEID=umu-480 WINEDLLOVERRIDES=steam_api64=n,b";
        let merged = merge_dll_overrides(env, &["steam_api64=n,b", "EOSSDK-Win32-Shipping=n,b"]);
        assert_eq!(
            merged,
            "GAMEID=umu-480 WINEDLLOVERRIDES=steam_api64=n,b;EOSSDK-Win32-Shipping=n,b"
        );
        assert_eq!(merged.matches("steam_api64").count(), 1);
        // The merged value must stay whitespace-free (launch.rs env parsing).
        let overrides_pair = merged
            .split_whitespace()
            .find(|p| p.starts_with("WINEDLLOVERRIDES="))
            .unwrap();
        assert!(!overrides_pair.contains(' '));
    }

    #[test]
    fn apply_scan_wires_goldberg_and_eos() {
        let mut h = Handler::default();
        let scan = GameScan {
            steam_api_dlls: vec![
                DllHit { rel: PathBuf::from("Game/steam_api64.dll"), bits: Bits::X64 },
                DllHit { rel: PathBuf::from("Game/x32/steam_api.dll"), bits: Bits::X32 },
            ],
            eos_dlls: vec![DllHit {
                rel: PathBuf::from("Game/EOSSDK-Win32-Shipping.dll"),
                bits: Bits::X32,
            }],
            exe_candidates: vec!["Game/Game.exe".to_string()],
            engine: Engine::Unreal,
            ..GameScan::default()
        };
        let mut w = WizardState::from_scan(scan, true);
        assert_eq!(w.template, PresetTemplate::EosCoop);
        w.wire_winetricks = true;
        w.winetricks_verbs = "steam xact".to_string();

        apply_scan_to_handler(&mut h, &w);

        assert!(h.use_goldberg);
        assert!(h.eos.enabled);
        assert_eq!(h.exec, "Game/Game.exe");
        assert_eq!(h.args, "-windowed -ResX=$WIDTH -ResY=$HEIGHT");
        assert_eq!(h.pause_between_starts, Some(10.0));
        assert_eq!(h.winetricks_verbs, "steam xact");
        let overrides = h
            .env
            .split_whitespace()
            .find(|p| p.starts_with("WINEDLLOVERRIDES="))
            .unwrap();
        assert!(overrides.contains("steam_api64=n,b"));
        assert!(overrides.contains("steam_api=n,b"));
        assert!(overrides.contains("EOSSDK-Win32-Shipping=n,b"));

        // Re-applying must not duplicate anything (Save can be clicked twice).
        let env_before = h.env.clone();
        apply_scan_to_handler(&mut h, &w);
        assert_eq!(h.env, env_before);
    }

    #[test]
    fn apply_scan_leaves_user_args_alone() {
        let mut h = Handler::default();
        h.args = "-custom".to_string();
        let w = WizardState::from_scan(
            GameScan { engine: Engine::Unity, ..GameScan::default() },
            true,
        );
        apply_scan_to_handler(&mut h, &w);
        assert_eq!(h.args, "-custom");
    }

    #[test]
    fn wire_overlay_stages_mode_a_files() {
        let base = tmp("wire");
        let goldberg_src = base.join("goldberg");
        touch_with(&goldberg_src, "win_regular/steam_api64.dll", b"GB64");
        touch_with(&goldberg_src, "win_regular/steam_api.dll", b"GB32");
        let eos_stash = base.join("eos_emu"); // empty: placeholder path

        let mut h = Handler::default();
        h.path_handler = base.join("handler");
        std::fs::create_dir_all(&h.path_handler).unwrap();
        h.exec = "Game/Game.exe".to_string();
        h.steam_appid = Some(480);

        let scan = GameScan {
            steam_api_dlls: vec![DllHit {
                rel: PathBuf::from("Engine/Steamworks/Win64/steam_api64.dll"),
                bits: Bits::X64,
            }],
            eos_dlls: vec![DllHit {
                rel: PathBuf::from("Game/EOSSDK-Win64-Shipping.dll"),
                bits: Bits::X64,
            }],
            ..GameScan::default()
        };
        let mut w = WizardState::from_scan(scan, true);
        w.wire_goldberg = true;
        w.wire_eos = true;

        let log = wire_overlay_files(&h, &w, &goldberg_src, &eos_stash).unwrap();
        assert!(!log.is_empty());

        let overlay = h.path_handler.join("overlay");
        // DLL mirrored at the exact rel path, appid next to it.
        assert_eq!(
            std::fs::read(overlay.join("Engine/Steamworks/Win64/steam_api64.dll")).unwrap(),
            b"GB64"
        );
        assert_eq!(
            std::fs::read_to_string(overlay.join("Engine/Steamworks/Win64/steam_appid.txt"))
                .unwrap(),
            "480"
        );
        // No stash DLL -> placeholder note.
        assert!(overlay.join("Game/PLACE_EOS_EMU_DLL_HERE.txt").exists());
        // Template EOS config next to the exe.
        let cfg_path = overlay.join("Game/NemirtingasEpicEmu.json");
        let cfg: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(cfg["EOSEmu"]["User"]["UserName"], "DefaultName");

        // Never clobber an existing EOS config.
        std::fs::write(&cfg_path, "{\"custom\": true}").unwrap();
        wire_overlay_files(&h, &w, &goldberg_src, &eos_stash).unwrap();
        assert_eq!(
            std::fs::read_to_string(&cfg_path).unwrap(),
            "{\"custom\": true}"
        );

        // Stash DLL appears -> re-wiring stages it.
        touch_with(&base, "eos_emu/EOSSDK-Win64-Shipping.dll", b"NEMI");
        wire_overlay_files(&h, &w, &goldberg_src, &eos_stash).unwrap();
        assert_eq!(
            std::fs::read(overlay.join("Game/EOSSDK-Win64-Shipping.dll")).unwrap(),
            b"NEMI"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn wire_overlay_requires_saved_handler_and_bundled_dll() {
        let base = tmp("wire_err");
        let mut h = Handler::default();
        let w = WizardState::from_scan(GameScan::default(), true);
        assert!(wire_overlay_files(&h, &w, &base, &base).is_err());

        h.path_handler = base.join("handler");
        std::fs::create_dir_all(&h.path_handler).unwrap();
        let scan = GameScan {
            steam_api_dlls: vec![DllHit { rel: PathBuf::from("steam_api64.dll"), bits: Bits::X64 }],
            ..GameScan::default()
        };
        let mut w = WizardState::from_scan(scan, true);
        w.wire_goldberg = true;
        // goldberg_src has no win_regular DLLs -> descriptive error.
        let err = wire_overlay_files(&h, &w, &base.join("nope"), &base).unwrap_err();
        assert!(err.to_string().contains("download_deps"), "{err}");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn fetch_steam_icon_prefers_hashed_client_icon() {
        let base = tmp("icon");
        let steam_root = base.join("steam");
        let cache = steam_root.join("appcache/librarycache/480");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("header.jpg"), b"HEADER").unwrap();
        std::fs::write(
            cache.join("0123456789abcdef0123456789abcdef01234567.jpg"),
            b"ICON",
        )
        .unwrap();
        let handler_dir = base.join("handler");
        std::fs::create_dir_all(&handler_dir).unwrap();

        let dest = fetch_steam_icon(&handler_dir, &steam_root, 480).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"ICON");
        assert_eq!(dest.file_name().unwrap(), "icon.jpg");

        // Missing cache -> None, no file.
        assert!(fetch_steam_icon(&handler_dir, &steam_root, 999).is_none());

        let _ = std::fs::remove_dir_all(&base);
    }
}

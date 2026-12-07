use super::app::{MenuPage, PartyApp, SettingsPage};
use super::config::*;
use crate::handler::*;
use crate::input::*;
use crate::paths::*;
use crate::profiles::*;
use crate::util::*;
use crate::wizard;
use crate::monitor::get_monitors_errorless;

use dialog::DialogBox;
use eframe::egui::RichText;
use eframe::egui::{self, Ui};
use rfd::FileDialog;
use std::path::PathBuf;

macro_rules! cur_handler {
    ($self:expr) => {
        &$self.handlers[$self.selected_handler]
    };
}

impl PartyApp {
    pub fn display_page_main(&mut self, ui: &mut Ui) {
        ui.heading("Welcome to PartyDeck");
        ui.separator();
        ui.label("Press SELECT/BACK or Tab to unlock gamepad navigation.");
        ui.label("PartyDeck is in the very early stages of development; as such, you will likely encounter bugs, issues, and strange design decisions.");
        ui.label("For debugging purposes, it's recommended to read terminal output (stdout) for further information on errors.");
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label("Thank you to");
            ui.hyperlink_to("♥Ko-fi", "https://ko-fi.com/wunner");
            ui.label("supporters:");
        });
        ui.label("chungus, Framilano, Jayden, Marc, Max Rei, Thesaurus");
        ui.horizontal_wrapped(|ui| {
            ui.label("Thank you to");
            ui.hyperlink_to(" GitHub", "https://github.com/partydeck/partydeck");
            ui.label("contributors/handler creators:")
        });
        ui.horizontal_wrapped(|ui| {
            ui.hyperlink_to("@Blahkaey", "https://github.com/Blahkaey");
            ui.hyperlink_to("@blckink", "https://github.com/blckink");
            ui.hyperlink_to("@cseelhoff", "https://github.com/cseelhoff");
            ui.hyperlink_to("@davidawesome-02", "https://github.com/davidawesome-02");
            ui.hyperlink_to("@felipecrs", "https://github.com/felipecrs");
            ui.hyperlink_to("@flipfloppy1", "https://github.com/flipfloppy1");
            ui.hyperlink_to("@framilano", "https://github.com/framilano");
            ui.hyperlink_to("@FrancisBernard34", "https://github.com/FrancisBernard34");
            ui.hyperlink_to("@jackhric", "https://github.com/jackhric");
            ui.hyperlink_to("@JackTYM", "https://github.com/JackTYM");
            ui.hyperlink_to("@Rudicito", "https://github.com/Rudicito");
            ui.hyperlink_to("@Tau5", "https://github.com/Tau5");
            ui.hyperlink_to("@turdferguson5000", "https://github.com/turdferguson5000");
            ui.hyperlink_to("@Twig6943", "https://github.com/Twig6943");
            ui.hyperlink_to("@Xyphyn", "https://github.com/Xyphyn");
        });
    }

    pub fn display_page_settings(&mut self, ui: &mut Ui) {
        self.infotext.clear();
        ui.horizontal(|ui| {
            ui.heading("Settings");
            ui.selectable_value(&mut self.settings_page, SettingsPage::General, "General");
            ui.selectable_value(&mut self.settings_page, SettingsPage::Handler, "Handler");
            ui.selectable_value(&mut self.settings_page, SettingsPage::Gamescope, "Gamescope");
        });
        ui.separator();

        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - 30.0) // Remove lower menue height from avaliable
            .auto_shrink(false)
            .show(ui, |ui| {
                match self.settings_page {
                    SettingsPage::General => self.display_settings_general(ui),
                    SettingsPage::Handler => self.display_settings_handler(ui),
                    SettingsPage::Gamescope => self.display_settings_gamescope(ui),
                }
        });


        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            ui.horizontal(|ui| {
                if ui.button("Save Settings").clicked() {
                    if let Err(e) = save_cfg(&self.options) {
                        msg("Error", &format!("Couldn't save settings: {}", e));
                    }
                }
                if ui.button("Restore Defaults").clicked() {
                    self.options = PartyConfig::default();
                    self.input_devices = scan_input_devices(&self.options.pad_filter_type);
                }
            });
            ui.separator();
        });
    }

    pub fn display_page_profiles(&mut self, ui: &mut Ui) {
        ui.heading("Profiles");

        // Each profile owns a pinned Goldberg SteamID, which fixes its game-save
        // identity (the folder a game names after the SteamID). If the
        // currently-selected game declares where its saves live (`save_dir`), we
        // also show per-profile save status + an import button for that game.
        let save_ctx: Option<(String, String)> = self
            .handlers
            .get(self.selected_handler)
            .filter(|h| !h.save_dir.is_empty())
            .map(|h| (h.name.clone(), h.save_dir.clone()));

        // When the selected game uses EOS, each profile's EOS display name
        // (defaults to the profile name) can be overridden here.
        let eos_ctx = self
            .handlers
            .get(self.selected_handler)
            .map(|h| h.eos.enabled)
            .unwrap_or(false);

        if let Some((game, _)) = &save_ctx {
            ui.label(format!(
                "Showing saves for: {game}  (select a different game on the left to switch)"
            ));
        } else {
            ui.label("Each profile is a fixed identity (SteamID) with its own saves.");
        }
        ui.separator();

        let profiles = self.profiles.clone();
        let mut dirty = false;

        egui::ScrollArea::vertical()
            .max_height(ui.available_height() - 40.0)
            .auto_shrink(false)
            .show(ui, |ui| {
                for profile in &profiles {
                    let steamid = ensure_profile_steamid(profile);
                    ui.horizontal(|ui| {
                        ui.strong(profile);
                        ui.label(RichText::new(format!("SteamID {steamid}")).monospace());

                        if ui
                            .button("✎")
                            .on_hover_text("Set a specific SteamID (e.g. to match an existing save you're importing)")
                            .clicked()
                            && let Ok(Some(input)) = dialog::Input::new(
                                "Enter SteamID64 (17-digit, e.g. 76561197960265729):",
                            )
                            .title(&format!("SteamID for {profile}"))
                            .show()
                        {
                            match input.trim().parse::<u64>() {
                                Ok(id) if id > STEAMID64_BASE => {
                                    if let Err(e) = write_profile_steamid(profile, id) {
                                        msg("Error", &format!("Couldn't write SteamID: {e}"));
                                    }
                                }
                                _ => msg(
                                    "Invalid SteamID",
                                    "Must be a 17-digit SteamID64 for an individual account.",
                                ),
                            }
                        }

                        if ui.button("📁").on_hover_text("Open profile folder").clicked()
                            && std::process::Command::new("xdg-open")
                                .arg(PATH_PARTY.join("profiles").join(profile))
                                .status()
                                .is_err()
                        {
                            msg("Error", "Couldn't open profile directory!");
                        }

                        if eos_ctx {
                            ui.label(
                                RichText::new(format!("EOS: {}", profile_eos_display(profile)))
                                    .weak(),
                            );
                            if ui
                                .button("🎮")
                                .on_hover_text(
                                    "Override this profile's EOS display name (blank = use the profile name)",
                                )
                                .clicked()
                                && let Ok(Some(input)) =
                                    dialog::Input::new("EOS display name (blank = use profile name):")
                                        .title(&format!("EOS name for {profile}"))
                                        .show()
                            {
                                if let Err(e) = write_profile_eos_username(profile, input.trim()) {
                                    msg("Error", &format!("Couldn't set EOS name: {e}"));
                                }
                            }
                        }

                        if let Some((_, save_dir)) = &save_ctx {
                            if profile_has_save(profile, save_dir, steamid) {
                                ui.colored_label(
                                    egui::Color32::from_rgb(90, 200, 120),
                                    "● has save",
                                );
                            } else {
                                ui.colored_label(egui::Color32::GRAY, "○ no save");
                            }
                            if ui
                                .button("⬇ Import save")
                                .on_hover_text(
                                    "Copy an existing save file into this profile's save folder.\nTip: for an existing save, first set this profile's SteamID to the save's original ID.",
                                )
                                .clicked()
                                && let Some(file) = FileDialog::new()
                                    .set_title(&format!("Pick a save to import for {profile}"))
                                    .set_directory(&*PATH_HOME)
                                    .add_filter("All files", &["*"])
                                    .pick_file()
                            {
                                match import_save_into_profile(profile, save_dir, steamid, &file) {
                                    Ok(dest) => {
                                        msg("Imported", &format!("Copied to:\n{}", dest.display()))
                                    }
                                    Err(e) => msg("Import failed", &format!("{e}")),
                                }
                            }
                        }
                    });
                }
            });

        ui.separator();
        if ui.button("New Profile").clicked() {
            if let Ok(Some(name)) = dialog::Input::new("Enter name (must be alphanumeric):")
                .title("New Profile")
                .show()
            {
                if !name.is_empty() && name.chars().all(char::is_alphanumeric) {
                    if let Err(e) = create_profile(&name) {
                        msg("Error", &format!("Couldn't create profile: {e}"));
                    }
                } else {
                    msg("Error", "Invalid name");
                }
            }
            dirty = true;
        }

        if dirty {
            self.profiles = scan_profiles();
        }
    }

    pub fn display_page_edit_handler(&mut self, ui: &mut Ui) {
        let h = match &mut self.handler_edit {
            Some(handler) => handler,
            None => {
                return;
            }
        };

        let header = match h.is_saved_handler() {
            false => "Add Game Wizard",
            true => &format!("Edit Handler: {}", h.display()),
        };

        ui.heading(header);
        ui.separator();

        ui.horizontal(|ui| {
            ui.label("Name:");
            ui.add(egui::TextEdit::singleline(&mut h.name).desired_width(150.0));
            ui.label("Author:");
            ui.add(egui::TextEdit::singleline(&mut h.author).desired_width(50.0));
            ui.label("Version:");
            ui.add(egui::TextEdit::singleline(&mut h.version).desired_width(50.0));
            ui.label("Icon:");
            ui.add(egui::Image::new(h.icon()).max_width(16.0).corner_radius(2));
            if h.is_saved_handler() && ui.button("🖼").clicked() {
                if let Some(file) = FileDialog::new()
                    .set_title("Choose Icon:")
                    .set_directory(&*PATH_HOME)
                    .add_filter("PNG Image", &["png"])
                    .pick_file()
                    && let Some(extension) = file.extension()
                    && extension == "png"
                {
                    let dest = h.path_handler.join("icon.png");
                    if let Err(e) = std::fs::copy(file, dest) {
                        eprintln!("Failed to copy icon: {}", e);
                        msg("Error copying icon", &format!("{}", e));
                    }
                }
            }
        });

        ui.separator();

        let mut selected_index = self
            .installed_steamapps
            .iter()
            .position(|game_opt| match (game_opt, &h.steam_appid) {
                (Some(game), Some(appid)) => game.app_id == *appid,
                (None, None) => true,
                _ => false,
            })
            .unwrap_or(0);

        ui.label(egui::RichText::new("Game info (Required)").strong());
        
        ui.horizontal(|ui| {
            ui.label("Steam App:");
            egui::ComboBox::from_id_salt("appid")
                .wrap()
                .width(200.0)
                .show_index(
                    ui,
                    &mut selected_index,
                    self.installed_steamapps.len(),
                    |i| match &self.installed_steamapps[i] {
                        Some(app) => format!("({}) {}", app.app_id, app.install_dir),
                        None => "None".to_string(),
                    },
                );

            ui.checkbox(&mut h.use_goldberg, "Emulate Steam Client");
            ui.checkbox(&mut h.use_mangohud, "Enable MangoHud");
        });

        let prev_appid = h.steam_appid;
        h.steam_appid = match &self.installed_steamapps[selected_index] {
            Some(app) => Some(app.app_id),
            None => None,
        };
        // A different game invalidates any pending wizard scan.
        if h.steam_appid != prev_appid {
            self.wizard = None;
        }

        if h.steam_appid == None {
            ui.horizontal(|ui| {
                ui.label("(non-Steam) Game root folder:");
                if !h.path_gameroot.is_empty() {
                    ui.add_enabled(false, egui::TextEdit::singleline(&mut h.path_gameroot));
                }
                if ui.button("🗁").clicked() {
                    if let Ok(path) = dir_dialog() {
                        h.path_gameroot = path.to_string_lossy().to_string();
                    }
                }
            });
        }

        ui.horizontal(|ui| {
            let can_scan = h.steam_appid.is_some() || !h.path_gameroot.is_empty();
            if ui
                .add_enabled(can_scan, egui::Button::new("🪄 Auto-detect game setup"))
                .on_hover_text(
                    "Scan the game folder to detect the executable, engine and multiplayer stack (Steamworks/EOS), then pick a preset template. On Save, the needed emulator files are staged into the handler overlay automatically.",
                )
                .clicked()
            {
                match h.get_game_rootpath() {
                    Ok(root) => {
                        let scan = wizard::scan_game_dir(std::path::Path::new(&root));
                        // Prefill the visible fields right away so the user
                        // sees (and can edit) what the wizard found.
                        if h.name.is_empty()
                            && let Some(appid) = h.steam_appid
                        {
                            for app in self.installed_steamapps.iter().flatten() {
                                if app.app_id == appid {
                                    h.name = app
                                        .name
                                        .clone()
                                        .unwrap_or_else(|| app.install_dir.clone());
                                }
                            }
                        }
                        if h.exec.is_empty()
                            && let Some(exe) = scan.selected_exe_rel()
                        {
                            h.exec = exe.to_string();
                        }
                        if h.args.is_empty() {
                            h.args = wizard::engine_args(scan.engine).to_string();
                        }
                        let stash = PATH_PARTY.join("eos_emu");
                        let _ = std::fs::create_dir_all(&stash);
                        let stash_present = stash.join("EOSSDK-Win64-Shipping.dll").exists()
                            || stash.join("EOSSDK-Win32-Shipping.dll").exists();
                        let mut w = wizard::WizardState::from_scan(scan, h.win());
                        w.eos_stash_present = stash_present;
                        self.wizard = Some(w);
                    }
                    Err(e) => msg("Scan failed", &format!("Couldn't resolve the game folder: {e}")),
                }
            }
        });

        let mut dismiss_wizard = false;
        if let Some(w) = &mut self.wizard {
            ui.indent("wizard", |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("wizard_scroll")
                    .max_height(340.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Detected engine: {:?}", w.scan.engine)).weak(),
                    );
                    if w.scan.truncated {
                        ui.label(
                            RichText::new("(scan hit its file cap — results may be incomplete)")
                                .weak(),
                        );
                    }
                });

                // Baseline templates: every option visible with its suggestion
                // text underneath, so the user knows what to choose. Picking
                // one resets the feature checkboxes below to that baseline;
                // everything stays individually editable afterwards.
                ui.label("Baseline template — pick the closest match, then adjust the checkboxes:");
                let prev = w.template;
                for t in wizard::PresetTemplate::ALL {
                    ui.radio_value(&mut w.template, t, t.label());
                    ui.indent(t.label(), |ui| {
                        ui.label(RichText::new(t.hint()).weak().small());
                    });
                }
                if w.template != prev {
                    w.apply_template();
                }
                ui.separator();

                if !w.scan.exe_candidates.is_empty() {
                    ui.horizontal(|ui| {
                        ui.label("Detected executable:");
                        let candidates = w.scan.exe_candidates.clone();
                        let prev = w.scan.selected_exe;
                        egui::ComboBox::from_id_salt("wizard_exe")
                            .wrap()
                            .width(320.0)
                            .show_index(
                                ui,
                                &mut w.scan.selected_exe,
                                candidates.len(),
                                |i| candidates[i].clone(),
                            );
                        if w.scan.selected_exe != prev {
                            h.exec = candidates[w.scan.selected_exe].clone();
                        }
                    });
                }

                ui.horizontal(|ui| {
                    ui.checkbox(&mut w.wire_goldberg, "Goldberg Steam emu (mode-A DLL override)")
                        .on_hover_text(
                            "Stages gbe_fork's regular steam_api DLL over the game's own copy inside the handler overlay and loads it as native — each instance gets its own Steam identity. This is what makes Steamworks co-op work between instances without the real Steam client.",
                        );
                    match w.scan.steam_api_dlls.first() {
                        Some(hit) => {
                            let extra = w.scan.steam_api_dlls.len() - 1;
                            let more = if extra > 0 { format!(" (+{extra} more)") } else { String::new() };
                            ui.label(
                                RichText::new(format!("detected: {}{more}", hit.rel.display()))
                                    .weak()
                                    .small(),
                            );
                        }
                        None => {
                            ui.label(
                                RichText::new("⚠ no steam_api DLL detected")
                                    .color(egui::Color32::YELLOW)
                                    .small(),
                            );
                        }
                    }
                });

                ui.horizontal(|ui| {
                    ui.checkbox(&mut w.wire_eos, "Nemirtingas EOS emulator")
                        .on_hover_text(
                            "For games whose multiplayer runs on Epic Online Services. Stages the (user-supplied) emulator DLL over the game's EOSSDK and generates per-instance EOS identities at launch.",
                        );
                    match w.scan.eos_dlls.first() {
                        Some(hit) => {
                            ui.label(
                                RichText::new(format!("detected: {}", hit.rel.display()))
                                    .weak()
                                    .small(),
                            );
                        }
                        None => {
                            ui.label(
                                RichText::new("warning: this game does not use Epic Online Services")
                                    .color(egui::Color32::YELLOW)
                                    .small(),
                            );
                        }
                    }
                });
                if w.wire_eos && !w.eos_stash_present {
                    ui.label(
                        RichText::new(format!(
                            "No emulator DLL in {} — a placeholder note will be staged; drop the DLL there (or into the overlay) and re-save.",
                            PATH_PARTY.join("eos_emu").display()
                        ))
                        .weak()
                        .small(),
                    );
                }

                ui.horizontal(|ui| {
                    ui.checkbox(&mut w.wire_winetricks, "Winetricks verbs per prefix:")
                        .on_hover_text(
                            "Installs the listed winetricks verbs once into each Proton prefix before launch (e.g. 'steam' for a launcher that needs a Steam install inside the prefix). The first launch per prefix will be slow.",
                        );
                    ui.add_enabled(
                        w.wire_winetricks,
                        egui::TextEdit::singleline(&mut w.winetricks_verbs)
                            .hint_text("steam")
                            .desired_width(140.0),
                    );
                });

                if !w.scan.null_path_suggestions.is_empty() {
                    ui.label("Suggested file masks (tick if the game crashes at startup):");
                    for s in &mut w.scan.null_path_suggestions {
                        ui.checkbox(&mut s.checked, s.rel.as_str()).on_hover_text(s.reason.as_str());
                    }
                }

                ui.checkbox(&mut w.fetch_icon, "Use the Steam library icon for this handler");

                if ui.button("🗙 Discard wizard").clicked() {
                    dismiss_wizard = true;
                }
                    });
            });
            ui.separator();
        }
        if dismiss_wizard {
            self.wizard = None;
        }

        ui.horizontal(|ui| {
            ui.label("Executable file:");
            if !h.exec.is_empty() {
                ui.add_enabled(false, egui::TextEdit::singleline(&mut h.exec));
            }
            if ui.button("🗁").clicked() {
                if let Ok(base_path) = h.get_game_rootpath()
                    && let Ok(path) = file_dialog_relative(&PathBuf::from(base_path))
                {
                    h.exec = path.to_string_lossy().to_string();
                }
            }
        });

        ui.separator();
        
        ui.label(egui::RichText::new("Properties").strong());
         
        ui.horizontal(|ui| {
            ui.label("Environment variables:");
            ui.add(egui::TextEdit::singleline(&mut h.env));
        });

        ui.horizontal(|ui| {
            ui.label("Arguments:");
            ui.add(egui::TextEdit::singleline(&mut h.args));
        });

        if h.win() {
            ui.horizontal(|ui| {
                ui.label("Winetricks verbs:").on_hover_text(
                    "Space-separated winetricks verbs installed once into each Proton prefix before launch (e.g. 'steam' for a launcher that expects Steam inside the prefix). Leave empty for normal games. The first launch per prefix will be slow.",
                );
                ui.add(
                    egui::TextEdit::singleline(&mut h.winetricks_verbs)
                        .hint_text("(none)")
                        .desired_width(200.0),
                );
            });
        }

        if !h.win() {
            ui.horizontal(|ui| {
                ui.label("SDL2 Override:");
                ui.radio_value(&mut h.sdl2_override, SDL2Override::No, "None");
                ui.radio_value(
                    &mut h.sdl2_override,
                    SDL2Override::Srt,
                    "Steam Runtime (32-bit)",
                );
                ui.radio_value(
                    &mut h.sdl2_override,
                    SDL2Override::Sys,
                    "System Installation",
                );
            });
        }

        if h.win() {
            ui.checkbox(&mut h.ps_xinput, "PS Controllers mimic Xbox (XInput)");
        }

        if !h.win() {
            ui.horizontal(|ui| {
                ui.label("Linux Runtime:");
                ui.radio_value(&mut h.runtime, "".to_string(), "None");
                ui.radio_value(&mut h.runtime, "scout".to_string(), "1.0 (scout)");
                ui.radio_value(&mut h.runtime, "soldier".to_string(), "2.0 (soldier)");
                ui.radio_value(&mut h.runtime, "sniper".to_string(), "3.0 (sniper)");
                ui.radio_value(&mut h.runtime, "steamrt4".to_string(), "4.0 (steamrt4)");
            });
        }

        ui.separator();
        ui.checkbox(
            &mut h.eos.enabled,
            "Uses Epic Online Services (override with Nemirtingas EOS emulator)",
        )
        .on_hover_text(
            "Enable for games whose multiplayer runs on Epic Online Services instead of Steam.\nPartyDeck generates a per-instance EOS identity + config at launch (no hand-edited JSON) and loads the emulator DLL automatically.\nYou still need to drop the Nemirtingas 'EOSSDK-Win64-Shipping.dll' into this handler's overlay, next to the executable.",
        );
        if h.eos.enabled {
            ui.indent("eos_cfg", |ui| {
                ui.horizontal(|ui| {
                    ui.label("Log level:");
                    egui::ComboBox::from_id_salt("eos_loglevel")
                        .selected_text(&h.eos.log_level)
                        .show_ui(ui, |ui| {
                            for lvl in
                                ["off", "fatal", "error", "warn", "info", "debug", "trace"]
                            {
                                ui.selectable_value(
                                    &mut h.eos.log_level,
                                    lvl.to_string(),
                                    lvl,
                                );
                            }
                        });
                    ui.label("Language:");
                    ui.add(egui::TextEdit::singleline(&mut h.eos.language).desired_width(40.0));
                });
                ui.checkbox(
                    &mut h.eos.broadcast_enabled,
                    "LAN broadcast discovery (required for lobbies/sessions)",
                );
                ui.checkbox(
                    &mut h.eos.broadcast_localhost_only,
                    "Loopback-only discovery (most reliable for instances on one machine)",
                );
                ui.checkbox(&mut h.eos.unlock_dlcs, "Unlock DLCs");
                ui.checkbox(
                    &mut h.eos.disable_online_networking,
                    "Disable online networking (offline only)",
                );
                ui.checkbox(&mut h.eos.enable_overlay, "Enable emulator overlay");
            });
        }


        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Per-instance template files:").on_hover_text(
                "Files (relative to the overlay/game root) rewritten for each instance at launch, with $WIDTH/$HEIGHT/$PROFILE/$STEAMID/$INSTANCENUM/$INSTANCECOUNT substituted. For games that read resolution or identity from a config file instead of launch arguments.",
            );
            if ui.button("➕").clicked() {
                h.instance_templates.push(String::new());
            }
        });
        let mut template_remove: Option<usize> = None;
        for (i, tpl) in h.instance_templates.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(tpl)
                        .hint_text("e.g. Game/config.ini")
                        .desired_width(300.0),
                );
                if ui.button("🗑").clicked() {
                    template_remove = Some(i);
                }
            });
        }
        if let Some(i) = template_remove {
            h.instance_templates.remove(i);
        }

        ui.separator();

        ui.label(egui::RichText::new("Overrides").strong());

        ui.horizontal(|ui| {
            ui.label("Unique per-profile environments:");
            ui.radio_value(&mut h.overrides.profile_unique_dirs, None, "(Default)");
            ui.radio_value(&mut h.overrides.profile_unique_dirs, Some(true), "On");
            ui.radio_value(&mut h.overrides.profile_unique_dirs, Some(false), "Off");
        });

        ui.horizontal(|ui| {
            ui.label("Split style:");
            ui.radio_value(&mut h.overrides.vertical_two_player, None, "(Default)");
            ui.radio_value(&mut h.overrides.vertical_two_player, Some(true), "Vertical");
            ui.radio_value(&mut h.overrides.vertical_two_player, Some(false), "Horizontal");
        });
        
        if h.spec_ver != HANDLER_SPEC_CURRENT_VERSION {
            if ui.button("Update Handler Specification Version").clicked() {
                h.spec_ver = HANDLER_SPEC_CURRENT_VERSION;
                msg("Handler Specification Version Updated", "Remember to save your changes.");
            }
        }

        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            if ui.button("Save").clicked() {
                // Wizard phase 1 (pure): prefill env/flags/null-paths on the
                // in-memory handler before it's written out.
                if let Some(w) = &self.wizard {
                    wizard::apply_scan_to_handler(h, w);
                }
                if let Err(e) = h.save_to_json() {
                    msg("Error saving handler", &format!("{}", e));
                } else {
                    // Wizard phase 2 (IO): stage emulator files into the now-
                    // existing handler dir. A failure here keeps the saved
                    // handler; re-running Auto-detect + Save retries cleanly.
                    if let Some(w) = self.wizard.take() {
                        match wizard::wire_overlay_files(
                            h,
                            &w,
                            &PATH_RES.join("goldberg"),
                            &PATH_PARTY.join("eos_emu"),
                        ) {
                            Ok(log) if !log.is_empty() => msg(
                                "Preset created",
                                &format!("Staged into the handler overlay:\n\n{}", log.join("\n")),
                            ),
                            Ok(_) => {}
                            Err(e) => msg(
                                "Overlay wiring failed",
                                &format!("{e}\n\nThe handler itself was saved; fix the issue, then press Auto-detect and Save again."),
                            ),
                        }
                        if w.fetch_icon
                            && let Some(appid) = h.steam_appid
                            && let Ok(steam_dir) = steamlocate::SteamDir::locate()
                        {
                            let _ = wizard::fetch_steam_icon(&h.path_handler, steam_dir.path(), appid);
                        }
                    }
                    self.handlers = scan_handlers();
                    self.cur_page = MenuPage::Game;
                }
            }
        });
    }

    pub fn display_page_game(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.image(cur_handler!(self).icon());
            ui.heading(cur_handler!(self).display());
        });

        ui.separator();

        let h = cur_handler!(self);

        ui.horizontal(|ui| {
            let playbtn = ui.add(egui::Button::image_and_text(
                egui::include_image!("../../res/BTN_START.png"),
                "Play",
            ));
            if playbtn.clicked() {
                if h.spec_ver != HANDLER_SPEC_CURRENT_VERSION {
                    let mismatch = match h.spec_ver < HANDLER_SPEC_CURRENT_VERSION {
                        true => "an older",
                        false => "a newer",
                    };
                    let mismatch2 = match h.spec_ver < HANDLER_SPEC_CURRENT_VERSION {
                        true => "Up-to-date handlers can be found by clicking the ⮋ button on the top bar of the launcher.",
                        false => "It is recommended to update PartyDeck to the latest version.",
                    };
                    msg(
                        "Handler version mismatch",
                        &format!("This handler was meant for use with {} version of PartyDeck; you may experience issues or the game may not work at all. {} If everything still works fine, you can prevent this message appearing in the future by editing the handler, updating the spec version and saving.",
                            mismatch, mismatch2
                        )
                    );
                }
                if h.steam_appid.is_none() && h.path_gameroot.is_empty() {
                    msg(
                        "Game root path not found",
                        "Please specify the game's root folder.",
                    );
                    self.handler_edit = Some(h.clone());
                    self.wizard = None;
                    self.cur_page = MenuPage::EditHandler;
                } else {
                    self.instances.clear();
                    self.input_devices = scan_input_devices(&self.options.pad_filter_type);
                    self.monitors = get_monitors_errorless();
                    self.audio_sinks = get_audio_sinks();
                    self.profiles = scan_profiles();
                    self.instance_add_dev = None;
                    self.cur_page = MenuPage::Instances;
                }
            }

            ui.add(egui::Separator::default().vertical());
            if h.win() {
                ui.label(" Proton");
            } else {
                ui.label("🐧 Native");
            }
            if !h.author.is_empty() {
                ui.add(egui::Separator::default().vertical());
                ui.label(format!("Author: {}", h.author));
            }
            if !h.version.is_empty() {
                ui.add(egui::Separator::default().vertical());
                ui.label(format!("Version: {}", h.version));
            }
        });

        egui::ScrollArea::horizontal()
            .max_width(f32::INFINITY)
            .show(ui, |ui| {
                let available_height = ui.available_height();
                ui.horizontal(|ui| {
                    for img in h.img_paths.iter() {
                        ui.add(
                            egui::Image::new(format!("file://{}", img.display()))
                                .fit_to_exact_size(egui::vec2(
                                    available_height * 1.77,
                                    available_height,
                                ))
                                .maintain_aspect_ratio(true),
                        );
                    }
                });
            });
    }

    pub fn display_page_instances(&mut self, ui: &mut Ui) {
        ui.heading("Instances");
        ui.separator();

        ui.horizontal(|ui| {
            ui.add(
                egui::Image::new(egui::include_image!("../../res/BTN_NEWINSTANCE.png")).max_height(16.0),
            );
            let add_text = match self.instance_add_dev {
                None => "Add New Instance",
                Some(i) => &format!("Add to Instance {}", i + 1),
            };
            ui.label(add_text);

            ui.add_space(20.0);

            ui.add(
                egui::Image::new(egui::include_image!("../../res/BTN_DELINSTANCE.png")).max_height(16.0),
            );
            let remove_text = match self.instance_add_dev {
                None => "Remove",
                Some(_) => "Cancel",
            };
            ui.label(remove_text);
        });
        
        ui.horizontal(|ui| {
            ui.add(
                egui::Image::new(egui::include_image!("../../res/DPAD_LEFTRIGHT.png")).max_height(16.0),
            );
            ui.label("Switch Profile");
            if self.options.places_per_monitor() {
                ui.add_space(20.0);
                ui.add(
                    egui::Image::new(egui::include_image!("../../res/DPAD_UPDOWN.png")).max_height(16.0),
                );
                ui.label("Switch Monitor");
            }
        });

        ui.separator();

        let mut devices_to_remove: Vec<(usize, usize)> = Vec::new();
        let audio_sinks = self.audio_sinks.clone();
        let gpus = self.gpus.clone();
        for (i, instance) in &mut self.instances.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label(format!("{}", i + 1));

                ui.label("👤");

                egui::ComboBox::from_id_salt(format!("{i}"))
                    .selected_text(instance.profile.as_deref().unwrap_or("(Guest)"))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut instance.profile, None, "(Guest)");
                        for name in &self.profiles {
                            ui.selectable_value(&mut instance.profile, Some(name.clone()), name);
                        }
                    });

                if self.options.places_per_monitor() {
                    ui.label("🖵");
                    egui::ComboBox::from_id_salt(format!("monitors{i}")).show_index(
                        ui,
                        &mut instance.monitor,
                        self.monitors.len(),
                        |i| self.monitors[i].name(),
                    );
                }

                // Per-instance resolution override, as a monitor-icon toggle.
                // Off = auto-size from the assigned monitor. Toggling on prefills
                // that monitor's current resolution so it can be nudged (e.g.
                // 16:10 panels).
                let mut overridden = instance.res_override.is_some();
                if ui
                    .toggle_value(&mut overridden, "🖥")
                    .on_hover_text(
                        "Override render resolution: renders the game at this size and upscales it to fill its tile.",
                    )
                    .changed()
                {
                    instance.res_override = if overridden {
                        let mon = self
                            .monitors
                            .get(instance.monitor)
                            .or_else(|| self.monitors.first());
                        Some(match mon {
                            Some(m) => (m.width(), m.height()),
                            None => (1920, 1080),
                        })
                    } else {
                        None
                    };
                }
                if let Some((mut w, mut h)) = instance.res_override {
                    ui.add(egui::DragValue::new(&mut w).range(320..=7680).speed(1));
                    ui.label("×");
                    ui.add(egui::DragValue::new(&mut h).range(240..=4320).speed(1));
                    instance.res_override = Some((w, h));
                }

                ui.label("🔊");
                egui::ComboBox::from_id_salt(format!("sink{i}"))
                    .selected_text(if instance.audio_sink.is_empty() {
                        "Default".to_string()
                    } else {
                        instance.audio_sink.clone()
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut instance.audio_sink, String::new(), "Default");
                        for sink in audio_sinks.iter() {
                            ui.selectable_value(&mut instance.audio_sink, sink.clone(), sink);
                        }
                    });

                // Per-instance render GPU (only offered on multi-GPU hosts).
                if gpus.len() > 1 {
                    ui.label("🖳");
                    egui::ComboBox::from_id_salt(format!("gpu{i}"))
                        .selected_text(match gpus.iter().find(|g| g.pci_id == instance.gpu) {
                            Some(g) => g.name.clone(),
                            None => "Default".to_string(),
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut instance.gpu, String::new(), "Default");
                            for g in gpus.iter() {
                                ui.selectable_value(&mut instance.gpu, g.pci_id.clone(), &g.name)
                                    .on_hover_text(&g.pci_id);
                            }
                        });
                }

                if self.instance_add_dev == None {
                    let invitebtn = ui.add(
                        egui::Button::image_and_text(egui::include_image!("../../res/BTN_INVITE.png"), "Invite New Device")
                    );
                    if invitebtn.clicked() {
                        self.instance_add_dev = Some(i);
                    }
                } else if self.instance_add_dev == Some(i) {
                    ui.label("Adding new device...");
                    if ui.button("🗙").clicked() {
                        self.instance_add_dev = None;
                    }
                }
            });
            for &dev in instance.devices.iter() {
                let mut dev_text = RichText::new(format!(
                    "{} {}",
                    self.input_devices[dev].emoji(),
                    self.input_devices[dev].fancyname()
                ));

                if self.input_devices[dev].has_button_held() {
                    dev_text = dev_text.strong();
                }

                ui.horizontal(|ui| {
                    ui.label("    ");
                    ui.label(dev_text);
                    if ui.button("🗑").clicked() {
                        devices_to_remove.push((i, dev));
                    }
                });
            }
        }

        for (i, d) in devices_to_remove {
            self.remove_device_instance(i, d);
        }

        ui.horizontal(|ui| {
            if ui.button("🔊 Create Virtual Sink").clicked() {
                // Lowest free PartyDeck-N index, so removing a middle sink and
                // re-creating doesn't collide with one that still exists.
                let n = (1..)
                    .find(|i| !self.audio_sinks.contains(&format!("PartyDeck-{i}")))
                    .unwrap_or(1);
                if let Err(e) = create_virtual_sink(&format!("PartyDeck-{n}")) {
                    msg("Error", &format!("Couldn't create virtual sink: {e}"));
                }
                self.audio_sinks = get_audio_sinks();
            }
            if ui.button("Remove PartyDeck Sinks").clicked() {
                if let Err(e) = remove_virtual_sinks("PartyDeck-") {
                    msg("Error", &format!("Couldn't remove virtual sinks: {e}"));
                }
                self.audio_sinks = get_audio_sinks();
            }
            if ui.button("⟳ Refresh Sinks").clicked() {
                self.audio_sinks = get_audio_sinks();
            }
        });

        if self.instances.len() > 0 {
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Image::new(egui::include_image!("../../res/BTN_START.png"))
                            .max_height(16.0),
                    );
                    if ui.button("Start").clicked() {
                        self.prepare_game_launch();
                    }
                });
                ui.separator();
            });
        }
    }

    pub fn display_settings_general(&mut self, ui: &mut Ui) {
        let check_for_app_updates = ui.checkbox(&mut self.options.check_for_updates, "Check for updates");
        if check_for_app_updates.hovered() {
            self.infotext = "DEFAULT: Enabled\nWARNING: CONTACTS GITHUB'S SERVERS ON EVERY LAUNCH\n\nMakes partydeck check online for updates durring each launch, and notfies the user when a new version is available.".to_string();
        }

        if self.running_in_plasma {
            let enable_kwin_script_check = ui.checkbox(
                &mut self.options.enable_kwin_script,
                "(KDE) Resize instances to fit the screen",
            );

            if enable_kwin_script_check.hovered() {
                self.infotext = "DEFAULT: Enabled\n\nResizes/repositions instances to fit the screen using a KWin script. If using a desktop environment or window manager other than KDE Plasma, uncheck this; note that you will need to manually resize and reposition the windows.".to_string();
            }

            let kwin_multimonitor_check = ui.checkbox(
                &mut self.options.kwin_multimonitor,
                "(KDE) Place each instance on its assigned monitor",
            );
            if kwin_multimonitor_check.hovered() {
                self.infotext = "DEFAULT: Enabled\n\nWhen enabled, the KWin script places each instance on the monitor you assign it in the Instances page. When disabled, it falls back to classic splitscreen: every window splits whichever screen it opens on, ignoring monitor assignments. Only applies when the KWin script above is enabled.".to_string();
            }
        }

        ui.horizontal(|ui| {
            let filter_label = ui.label("Controller filter");
            let r1 = ui.radio_value(
                &mut self.options.pad_filter_type,
                PadFilterType::All,
                "All controllers",
            );
            let r2 = ui.radio_value(
                &mut self.options.pad_filter_type,
                PadFilterType::NoSteamInput,
                "No Steam Input",
            );
            let r3 = ui.radio_value(
                &mut self.options.pad_filter_type,
                PadFilterType::OnlySteamInput,
                "Only Steam Input",
            );

            if filter_label.hovered() || r1.hovered() || r2.hovered() || r3.hovered() {
                self.infotext = "DEFAULT: No Steam Input\n\nSelect which controllers to filter out. \"No Steam Input\" hides the virtual gamepads the Steam client creates (and a Valve controller's lizard-mode keyboard/mouse nodes) but keeps real Valve hardware driven by the kernel (Steam Controller, Steam Deck). If you use Steam Input to remap controllers, you may want to select \"Only Steam Input\", but be warned that this option is experimental and is known to break certain Proton games.".to_string();
            }

            if r1.clicked() || r2.clicked() || r3.clicked() {
                self.input_devices = scan_input_devices(&self.options.pad_filter_type);
            }
        });

        let allow_multiple_instances_on_same_device_check = ui.checkbox(
            &mut self.options.allow_multiple_instances_on_same_device,
            "(Debug) Allow multiple instances from one gamepad",
        );
        if allow_multiple_instances_on_same_device_check.hovered() {
            self.infotext = "DEFAULT: Disabled\n\nAllow multiple instances on the same device. This can be useful for testing or when one person wants to control multiple instances.".to_string();
        }
        
        if ui.button("Erase All Proton Prefix Data").clicked() {
            if yesno(
                "Erase Prefix?",
                "This will erase all Proton prefixes used by PartyDeck. This shouldn't erase profile/game-specific data, but exercise caution. Are you sure?",
            ) && PATH_PARTY.join("prefixes").exists()
            {
                if let Err(err) = std::fs::remove_dir_all(PATH_PARTY.join("prefixes")) {
                    msg("Error", &format!("Couldn't erase pfx data: {}", err));
                } else {
                    msg("Data Erased", "Proton prefix data successfully erased.");
                }
            }
        }

        ui.separator();

        if ui.button("Open PartyDeck Data Folder").clicked() {
            if let Err(_) = std::process::Command::new("xdg-open")
                .arg(PATH_PARTY.clone())
                .status()
            {
                msg("Error", "Couldn't open PartyDeck Data Folder!");
            }
        }
    }

    pub fn display_settings_handler(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let split_style_label = ui.label("Split style");
            let r1 = ui.radio_value(
                &mut self.options.vertical_two_player,
                false,
                "Horizontal",
            );
            let r2 = ui.radio_value(
                &mut self.options.vertical_two_player,
                true,
                "Vertical",
            );
            if split_style_label.hovered() || r1.hovered() || r2.hovered() {
                self.infotext =
                    "DEFAULT: Horizontal\n\nChoose whether to split two-player games horizontally (above/below) instead of vertically (side by side).".to_string();
            }
        });

        let profile_unique_dirs_check = ui.checkbox(
            &mut self.options.profile_unique_dirs,
            "Unique per-profile environments",
        );
        if profile_unique_dirs_check.hovered() {
            self.infotext = "DEFAULT: Enabled\n\nGives each profile their own data directories. For Windows games, this is the C:\\Users\\steamuser folder, for Linux native games this is the HOME directory. Note that disabling this means that PartyDeck instances may potentially modify your game's actual save data on disk.".to_string();
        }

        let disable_mount_gamedirs_check = ui.checkbox(
            &mut self.options.disable_mount_gamedirs,
            "(Debug) Force run instances from original game directory",
        );
        if disable_mount_gamedirs_check.hovered() {
            self.infotext = "DEFAULT: Disabled\n\nBy default, PartyDeck mounts game directories using fuse-overlayfs to let each instance write to the game's directory without conflicting with each other or affecting the game's installation. In addition, this lets handlers overlay content like mods or config files onto the game directory. Enabling this forces instances to launch from the original game directory without mounting, which will prevent handlers from using built-in mods, but may be useful for diagnosing issues.".to_string();
        }

        ui.separator();

        ui.horizontal(|ui| {
            let proton_ver_label = ui.label("Proton version");
            let proton_ver_editbox = ui.add(
                egui::TextEdit::singleline(&mut self.options.proton_version)
                    .hint_text("GE-Proton"),
            );
            if proton_ver_label.hovered() || proton_ver_editbox.hovered() {
                self.infotext = "DEFAULT: GE-Proton\n\nSpecify a Proton version. This can be a path, e.g. \"/path/to/proton\" or just a name, e.g. \"GE-Proton\" for the latest version of Proton-GE. If left blank, this will default to \"GE-Proton\". If unsure, leave this blank.".to_string();
            }
        });

        let proton_separate_pfxs_check = ui.checkbox(
            &mut self.options.proton_separate_pfxs,
            "Run instances in separate Proton prefixes",
        );
        if proton_separate_pfxs_check.hovered() {
            self.infotext = "DEFAULT: Enabled\n\nRuns each instance in separate Proton prefixes. If unsure, leave this checked. Multiple prefixes takes up more disk space, but generally provides better compatibility and fewer issues with Proton-based games.".to_string();
        }
        
        let proton_wow64_check = ui.checkbox(
            &mut self.options.proton_wow64,
            "Run Proton in WoW64 mode",
        );
        if proton_wow64_check.hovered() {
            self.infotext = "DEFAULT: Enabled\n\nRuns Proton games in the new Wine WoW64 mode. If unsure, leave this checked.".to_string();
        }
    }
    
    pub fn display_settings_gamescope(&mut self, ui: &mut Ui) {
        let gamescope_lowres_fix_check = ui.checkbox(
            &mut self.options.gamescope_fix_lowres,
            "Automatically fix low resolution instances",
        );
        let gamescope_sdl_backend_check =
            ui.checkbox(&mut self.options.gamescope_sdl_backend, "Use SDL backend");
        let kbm_support_check = ui.checkbox(
            &mut self.options.kbm_support,
            "Enable keyboard and mouse support through custom Gamescope",
        );
        let gamescope_force_grab_cursor_check = ui.checkbox(
            &mut self.options.gamescope_force_grab_cursor,
            "Force grab cursor for Gamescope",
        );

        if gamescope_lowres_fix_check.hovered() {
            self.infotext = "Many games have graphical problems or even crash when running at resolutions below 600p. If this is enabled, any instances below 600p will automatically be resized before launching.".to_string();
        }
        if gamescope_sdl_backend_check.hovered() {
            self.infotext = "Runs gamescope sessions using the SDL backend. This is required for multi-monitor support. If unsure, leave this checked. If gamescope sessions only show a black screen or give an error (especially on Nvidia + Wayland), try disabling this.".to_string();
        }
        if kbm_support_check.hovered() {
            self.infotext = "Runs a custom Gamescope build with support for holding keyboards and mice. If you want to use your own Gamescope installation, uncheck this.".to_string();
        }
        if gamescope_force_grab_cursor_check.hovered() {
            self.infotext = "Sets the \"--force-grab-cursor\" flag in Gamescope. This keeps the cursor within the Gamescope window. If unsure, leave this unchecked.".to_string();
        }
    }
}

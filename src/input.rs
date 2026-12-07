use crate::app::PadFilterType;

use evdev::*;

#[derive(Clone, PartialEq, Copy)]
pub enum DeviceType {
    Gamepad,
    Keyboard,
    Mouse,
    Other,
}

pub enum PadButton {
    Left,
    Right,
    Up,
    Down,
    ABtn,
    BBtn,
    XBtn,
    YBtn,
    StartBtn,
    SelectBtn,

    AKey,
    RKey,
    XKey,
    ZKey,

    RightClick,
}

#[derive(Clone)]
pub struct DeviceInfo {
    pub path: String,
    /// Sibling /dev/hidraw* nodes for this evdev device, if any. Resolved
    /// once at scan time so launch.rs can mask them alongside the evdev node
    /// when hidraw is exposed to wine (otherwise input leaks across instances).
    pub hidraw_paths: Vec<String>,
    pub enabled: bool,
    pub device_type: DeviceType,
}

pub struct InputDevice {
    path: String,
    dev: Device,
    enabled: bool,
    device_type: DeviceType,
    has_button_held: bool,
}
impl InputDevice {
    pub fn name(&self) -> &str {
        self.dev.name().unwrap_or_else(|| "")
    }
    pub fn emoji(&self) -> &str {
        match self.device_type() {
            DeviceType::Gamepad => "🎮",
            DeviceType::Keyboard => "🖮",
            DeviceType::Mouse => "🖱",
            DeviceType::Other => "",
        }
    }
    pub fn fancyname(&self) -> &str {
        match self.dev.input_id().vendor() {
            0x045e => "Xbox Controller",
            0x054c => "PS Controller",
            0x057e => "NT Pro Controller",
            0x28de => "Steam Input",
            _ => self.name(),
        }
    }
    pub fn path(&self) -> &str {
        &self.path
    }
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    pub fn device_type(&self) -> DeviceType {
        self.device_type
    }
    pub fn has_button_held(&self) -> bool {
        self.has_button_held
    }
    pub fn info(&self) -> DeviceInfo {
        DeviceInfo {
            path: self.path().to_string(),
            hidraw_paths: hidraw_siblings(self.path()),
            enabled: self.enabled(),
            device_type: self.device_type(),
        }
    }
    pub fn poll(&mut self) -> Option<PadButton> {
        let mut btn: Option<PadButton> = None;
        if let Ok(events) = self.dev.fetch_events() {
            for event in events {
                let summary = event.destructure();

                match summary {
                    EventSummary::Key(_, _, 1) => {
                        self.has_button_held = true;
                    }
                    EventSummary::Key(_, _, 0) => {
                        self.has_button_held = false;
                    }
                    _ => {}
                }

                btn = match summary {
                    EventSummary::Key(_, KeyCode::BTN_SOUTH, 1) => Some(PadButton::ABtn),
                    EventSummary::Key(_, KeyCode::BTN_EAST, 1) => Some(PadButton::BBtn),
                    EventSummary::Key(_, KeyCode::BTN_NORTH, 1) => Some(PadButton::YBtn),
                    EventSummary::Key(_, KeyCode::BTN_WEST, 1) => Some(PadButton::XBtn),
                    EventSummary::Key(_, KeyCode::BTN_START, 1) => Some(PadButton::StartBtn),
                    EventSummary::Key(_, KeyCode::BTN_SELECT, 1) => Some(PadButton::SelectBtn),
                    EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_HAT0X, -1) => {
                        Some(PadButton::Left)
                    }
                    EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_HAT0X, 1) => {
                        Some(PadButton::Right)
                    }
                    EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_HAT0Y, -1) => {
                        Some(PadButton::Up)
                    }
                    EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_HAT0Y, 1) => {
                        Some(PadButton::Down)
                    }
                    //keyboard
                    EventSummary::Key(_, KeyCode::KEY_A, 1) => Some(PadButton::AKey),
                    EventSummary::Key(_, KeyCode::KEY_R, 1) => Some(PadButton::RKey),
                    EventSummary::Key(_, KeyCode::KEY_X, 1) => Some(PadButton::XKey),
                    EventSummary::Key(_, KeyCode::KEY_Z, 1) => Some(PadButton::ZKey),
                    //mouse
                    EventSummary::Key(_, KeyCode::BTN_RIGHT, 1) => Some(PadButton::RightClick),
                    _ => btn,
                };
            }
        }
        btn
    }
}

/// True for uinput-backed devices (e.g. the Steam client's virtual gamepads):
/// their sysfs parent lives under `/sys/devices/virtual/`, and they carry no
/// physical path. Kernel-driven hardware fails both tests.
pub fn is_virtual_input(dev_path: &std::path::Path) -> bool {
    let Some(node) = dev_path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let sysfs = std::path::PathBuf::from("/sys/class/input").join(node).join("device");
    let under_virtual = std::fs::canonicalize(&sysfs)
        .map(|p| p.starts_with("/sys/devices/virtual"))
        .unwrap_or(false);
    let no_phys = std::fs::read_to_string(sysfs.join("phys"))
        .map(|s| s.trim().is_empty())
        .unwrap_or(true);
    under_virtual || no_phys
}

pub fn scan_input_devices(filter: &PadFilterType) -> Vec<InputDevice> {
    let mut pads: Vec<InputDevice> = Vec::new();
    for dev in evdev::enumerate() {
        let device_type = if dev
            .1
            .supported_keys()
            .map_or(false, |keys| keys.contains(KeyCode::BTN_SOUTH))
        {
            DeviceType::Gamepad
        } else if dev
            .1
            .supported_keys()
            .map_or(false, |keys| keys.contains(KeyCode::BTN_LEFT))
        {
            DeviceType::Mouse
        } else if dev
            .1
            .supported_keys()
            .map_or(false, |keys| keys.contains(KeyCode::KEY_SPACE))
        {
            DeviceType::Keyboard
        } else {
            DeviceType::Other
        };

        let is_valve = dev.1.input_id().vendor() == 0x28de;
        let enabled = match filter {
            PadFilterType::All => true,
            // "No Steam Input" means: don't offer the *virtual* pads the Steam
            // client synthesises through uinput (they duplicate the physical
            // pad). A Valve controller driven by the kernel's hid-steam —
            // Steam Controller, Steam Deck — is a real evdev gamepad
            // with a physical path and must stay selectable. hid-steam also
            // registers the controller's lizard-mode keyboard/mouse nodes;
            // those are never useful as a PartyDeck player device, so drop
            // them too.
            PadFilterType::NoSteamInput => {
                !is_valve || (device_type == DeviceType::Gamepad && !is_virtual_input(&dev.0))
            }
            PadFilterType::OnlySteamInput => is_valve,
        };

        if device_type != DeviceType::Other {
            if dev.1.set_nonblocking(true).is_err() {
                println!(
                    "[partydeck] evdev: Failed to set non-blocking mode for {}",
                    dev.0.display()
                );
                continue;
            }
            pads.push(InputDevice {
                path: dev.0.to_str().unwrap().to_string(),
                dev: dev.1,
                enabled,
                device_type,
                has_button_held: false,
            });
        }
    }
    pads.sort_by_key(|pad| pad.path().to_string());
    pads
}

// Resolve /dev/hidraw* nodes that share an HID parent with the given evdev path.
// /sys/class/input/eventN -> .../HID/input/inputN/eventN, so two `device` hops
// land on the HID dir which contains a `hidraw/` subdir for any hidraw siblings.
fn hidraw_siblings(evdev_path: &str) -> Vec<String> {
    let name = std::path::Path::new(evdev_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let dir = format!("/sys/class/input/{}/device/device/hidraw", name);
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(|s| format!("/dev/{}", s)))
        .collect()
}

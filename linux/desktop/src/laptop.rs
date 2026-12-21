//! Laptop hardware pass for the Rigel desktop (version 0.22).
//!
//! This module owns the Settings window (Wi-Fi picker + touchpad toggles),
//! touchpad gestures, the brightness/volume on-screen display, battery and
//! AC state, suspend on lid close and the post-resume lock screen.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::app::log_line;
use crate::gfx::{
    ACCENT, ACCENT_DIM, BACKDROP, BG_DARK, BORDER, Canvas, EDITOR_BG, ERROR, FAINT, Font,
    HAIRLINE, HAIRLINE_STRONG, HOVER, INK, MUTED, PANEL, Rect, SELECT, SURFACE, TEXT, WHITE, text_width,
};
use crate::input::{Event, key_to_char};
use crate::theme::{self, FontChoice, Mode, TaskbarAlign, TaskbarStyle, Theme};

const APPEARANCE_ROWS: usize = 9;
const APPEARANCE_LABELS: [&str; APPEARANCE_ROWS] = [
    "Preset",
    "Accent colour",
    "Mode",
    "Corner radius",
    "UI font",
    "Wallpaper",
    "Taskbar alignment",
    "Taskbar style",
    "Reset",
];

pub const WIFI_HELPER: &str = "/usr/bin/rigel-wifi";
pub const HW_HELPER: &str = "/usr/bin/rigel-hw";

unsafe extern "C" {
    #[link_name = "geteuid"]
    fn libc_geteuid() -> u32;
}

pub fn is_root() -> bool {
    unsafe { libc_geteuid() == 0 }
}

/// Run a root helper directly when the desktop is root, otherwise through
/// `sudo -n` (the image and installed system have a targeted NOPASSWD rule
/// only for the Rigel helpers; normal sudo still asks for a password).
pub fn run_helper(program: &str, args: &[&str], stdin_data: Option<&str>) -> Result<(bool, String, String), String> {
    let mut command = if is_root() {
        Command::new(program)
    } else {
        let mut c = Command::new("sudo");
        c.args(["-n", program]);
        c
    };
    command.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_data.is_some() {
        command.stdin(Stdio::piped());
    } else {
        command.stdin(Stdio::null());
    }
    let mut child = command.spawn().map_err(|err| format!("{program}: {err}"))?;
    if let Some(data) = stdin_data {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(data.as_bytes());
            let _ = stdin.flush();
        }
    }
    let output = child.wait_with_output().map_err(|err| format!("{program}: {err}"))?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).to_string(),
        String::from_utf8_lossy(&output.stderr).to_string(),
    ))
}

pub fn parse_kv(text: &str, key: &str) -> Option<i32> {
    for line in text.lines() {
        if let Some((name, value)) = line.trim().split_once('=') {
            if name.trim() == key {
                return value.trim().parse::<i32>().ok();
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Touchpad settings and gestures
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TouchpadConfig {
    pub tap_to_click: bool,
    pub two_finger_scroll: bool,
    pub natural_scroll: bool,
}

impl Default for TouchpadConfig {
    fn default() -> Self {
        Self {
            tap_to_click: true,
            two_finger_scroll: true,
            natural_scroll: true,
        }
    }
}

impl TouchpadConfig {
    pub fn path(home: &Path) -> PathBuf {
        home.join(".config/rigel/input.conf")
    }

    pub fn load(home: &Path) -> Self {
        let mut cfg = Self::default();
        let Ok(text) = fs::read_to_string(Self::path(home)) else {
            return cfg;
        };
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let enabled = matches!(value.trim(), "1" | "true" | "yes" | "on");
            match key.trim() {
                "tap_to_click" => cfg.tap_to_click = enabled,
                "two_finger_scroll" => cfg.two_finger_scroll = enabled,
                "natural_scroll" => cfg.natural_scroll = enabled,
                _ => {}
            }
        }
        cfg
    }

    pub fn save(&self, home: &Path) -> Result<(), String> {
        let path = Self::path(home);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        let text = format!(
            "tap_to_click={}\ntwo_finger_scroll={}\nnatural_scroll={}\n",
            if self.tap_to_click { 1 } else { 0 },
            if self.two_finger_scroll { 1 } else { 0 },
            if self.natural_scroll { 1 } else { 0 }
        );
        fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    pub fn toggle(&mut self, row: usize) {
        match row {
            0 => self.tap_to_click = !self.tap_to_click,
            1 => self.two_finger_scroll = !self.two_finger_scroll,
            2 => self.natural_scroll = !self.natural_scroll,
            _ => {}
        }
    }
}

#[derive(Default)]
struct Slot {
    id: i32,
    x: i32,
    y: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TouchpadOut {
    Tap(i32, i32),
    Scroll(i32),
}

/// State machine that turns raw evdev touchpad events into pointer movement,
/// tap-to-click and two-finger scrolling.
pub struct TouchpadGestures {
    last_abs_x: Option<i32>,
    last_abs_y: Option<i32>,
    slots: [Slot; 10],
    current_slot: usize,
    prev_two_y: Option<i32>,
    used_two_finger: bool,
    touch_down: bool,
    touch_started: Option<Instant>,
    touch_move: i32,
}

impl TouchpadGestures {
    pub fn new() -> Self {
        Self {
            last_abs_x: None,
            last_abs_y: None,
            slots: std::array::from_fn(|_| Slot::default()),
            current_slot: 0,
            prev_two_y: None,
            used_two_finger: false,
            touch_down: false,
            touch_started: None,
            touch_move: 0,
        }
    }

    fn active_slots(&self) -> Vec<(i32, i32)> {
        // Track fingers by their last position. Real touchpads send
        // ABS_MT_TRACKING_ID, but if a hotplugged device is opened a frame
        // late the position stream is still enough to see two fingers.
        self.slots
            .iter()
            .filter(|s| s.x != 0 || s.y != 0)
            .map(|s| (s.x, s.y))
            .collect()
    }

    pub fn handle(
        &mut self,
        event: &Event,
        cfg: &TouchpadConfig,
        mouse_x: &mut i32,
        mouse_y: &mut i32,
        screen_w: i32,
        screen_h: i32,
    ) -> Vec<TouchpadOut> {
        let mut out = Vec::new();
        // EV_ABS = 3, EV_KEY = 1, EV_SYN = 0.
        if event.kind == 3 {
            match event.code {
                0x00 => {
                    // ABS_X: first value is the baseline, later values move the
                    // pointer by their delta (touchpad absolute ranges vary).
                    if let Some(previous) = self.last_abs_x {
                        let dx = event.value - previous;
                        if self.active_two() < 2 && dx != 0 {
                            *mouse_x = (*mouse_x + dx).clamp(0, screen_w - 1);
                            if self.touch_down {
                                self.touch_move += dx.abs();
                            }
                        }
                    }
                    self.last_abs_x = Some(event.value);
                }
                0x01 => {
                    if let Some(previous) = self.last_abs_y {
                        let dy = event.value - previous;
                        if self.active_two() < 2 && dy != 0 {
                            *mouse_y = (*mouse_y + dy).clamp(0, screen_h - 1);
                            if self.touch_down {
                                self.touch_move += dy.abs();
                            }
                        }
                    }
                    self.last_abs_y = Some(event.value);
                }
                0x2f => {
                    // ABS_MT_SLOT
                    self.current_slot = event.value.clamp(0, 9) as usize;
                }
                0x39 => {
                    // ABS_MT_TRACKING_ID
                    self.slots[self.current_slot].id = event.value;
                    if event.value < 0 {
                        self.slots[self.current_slot] = Slot { id: -1, x: 0, y: 0 };
                    }
                }
                0x35 => {
                    // ABS_MT_POSITION_X
                    self.slots[self.current_slot].x = event.value;
                }
                0x36 => {
                    // ABS_MT_POSITION_Y
                    self.slots[self.current_slot].y = event.value;
                }
                _ => {}
            }
        } else if event.kind == 1 {
            match event.code {
                0x14a => {
                    // BTN_TOUCH
                    if event.value == 1 {
                        if !self.touch_down {
                            self.touch_down = true;
                            self.touch_started = Some(Instant::now());
                            self.touch_move = 0;
                            self.used_two_finger = false;
                        }
                    } else if event.value == 0 && self.touch_down {
                        self.touch_down = false;
                        let held = self
                            .touch_started
                            .map(|t| t.elapsed())
                            .unwrap_or(Duration::from_secs(1));
                        self.touch_started = None;
                        if cfg.tap_to_click
                            && !self.used_two_finger
                            && held <= Duration::from_millis(350)
                            && self.touch_move <= 24
                        {
                            out.push(TouchpadOut::Tap(*mouse_x, *mouse_y));
                        }
                        self.clear_slots();
                    }
                }
                0x145 => {
                    // BTN_TOOL_FINGER (real touchpads)
                    if event.value == 1 && !self.touch_down {
                        self.touch_down = true;
                        self.touch_started = Some(Instant::now());
                        self.touch_move = 0;
                        self.used_two_finger = false;
                    } else if event.value == 0 && self.touch_down {
                        self.touch_down = false;
                        let held = self
                            .touch_started
                            .map(|t| t.elapsed())
                            .unwrap_or(Duration::from_secs(1));
                        self.touch_started = None;
                        if cfg.tap_to_click
                            && !self.used_two_finger
                            && held <= Duration::from_millis(350)
                            && self.touch_move <= 24
                        {
                            out.push(TouchpadOut::Tap(*mouse_x, *mouse_y));
                        }
                        self.clear_slots();
                    }
                }
                _ => {}
            }
        } else if event.kind == 0 && event.code == 0 {
            // SYN_REPORT: evaluate multitouch gestures once per frame.
            let active = self.active_slots();
            if active.len() >= 2 {
                if !self.used_two_finger {
                    self.used_two_finger = true;
                    self.prev_two_y = None;
                }
                let avg_y = (active[0].1 + active[1].1) / 2;
                if let Some(prev) = self.prev_two_y {
                    let dy = avg_y - prev;
                    if dy != 0 && cfg.two_finger_scroll {
                        // Natural scrolling: fingers up (negative dy) scrolls the
                        // view down (negative wheel delta).
                        let wheel = if cfg.natural_scroll { dy } else { -dy };
                        out.push(TouchpadOut::Scroll(wheel));
                    }
                }
                self.prev_two_y = Some(avg_y);
            } else {
                self.prev_two_y = None;
            }
        }
        out
    }

    fn active_two(&self) -> usize {
        self.slots.iter().filter(|s| s.x != 0 || s.y != 0).count()
    }

    fn clear_slots(&mut self) {
        for slot in &mut self.slots {
            *slot = Slot { id: -1, x: 0, y: 0 };
        }
        self.prev_two_y = None;
    }
}

// ---------------------------------------------------------------------------
// Battery / power state
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatteryState {
    pub present: bool,
    pub percent: i32,
    pub status: String,
    pub ac_online: bool,
    pub has_ac: bool,
}

impl Default for BatteryState {
    fn default() -> Self {
        Self {
            present: false,
            percent: 0,
            status: "Unknown".to_string(),
            ac_online: false,
            has_ac: false,
        }
    }
}

pub fn read_battery_from(base: &Path) -> BatteryState {
    let mut state = BatteryState::default();
    let Ok(entries) = fs::read_dir(base) else {
        return state;
    };
    let mut count = 0i32;
    let mut total = 0i32;
    for entry in entries.flatten() {
        let dir = entry.path();
        let kind = fs::read_to_string(dir.join("type")).unwrap_or_default().trim().to_ascii_lowercase();
        if kind == "battery" {
            let capacity = fs::read_to_string(dir.join("capacity"))
                .ok()
                .and_then(|v| v.trim().parse::<i32>().ok())
                .or_else(|| {
                    let now = fs::read_to_string(dir.join("energy_now")).ok()?.trim().parse::<i64>().ok()?;
                    let full = fs::read_to_string(dir.join("energy_full")).ok()?.trim().parse::<i64>().ok()?;
                    if full > 0 { Some(((now * 100) / full) as i32) } else { None }
                });
            if let Some(cap) = capacity {
                count += 1;
                total += cap.clamp(0, 100);
                let status = fs::read_to_string(dir.join("status")).unwrap_or_default().trim().to_string();
                state.status = if status.is_empty() { "Unknown".to_string() } else { status };
            }
        } else if kind == "mains" {
            // Only a real mains adapter counts as AC online. USB power
            // supplies (including the kernel test_power test_usb device) are
            // not the laptop charger and must not flip AC_ONLINE.
            state.has_ac = true;
            if fs::read_to_string(dir.join("online")).map(|v| v.trim() == "1").unwrap_or(false) {
                state.ac_online = true;
            }
        }
    }
    if count > 0 {
        state.present = true;
        state.percent = (total / count).clamp(0, 100);
    }
    state
}

// ---------------------------------------------------------------------------
// Wi-Fi picker
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNetwork {
    pub ssid: String,
    pub signal: i32,
    pub security: String,
    pub connected: bool,
}

pub fn parse_wifi_networks(stdout: &str) -> Vec<WifiNetwork> {
    let mut networks = Vec::new();
    for line in stdout.lines() {
        let line = line.trim_end_matches(['\r', '\n']);
        if line.starts_with("ERROR") || line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 4 {
            continue;
        }
        let ssid = parts[0].trim().to_string();
        if ssid.is_empty() {
            continue;
        }
        let signal = parts[1].trim().parse::<i32>().unwrap_or(0).clamp(0, 100);
        let mut security = parts[2].trim().to_ascii_lowercase();
        if security.is_empty() || security == "--" || security == "-" || security == "none" {
            security = "open".to_string();
        }
        let connected = parts[3].trim() == "1";
        if networks.iter().any(|n: &WifiNetwork| n.ssid == ssid) {
            continue;
        }
        networks.push(WifiNetwork { ssid, signal, security, connected });
    }
    networks.sort_by(|a, b| b.connected.cmp(&a.connected).then(b.signal.cmp(&a.signal)));
    networks
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsFocus {
    Wifi,
    Touchpad,
    Appearance,
}

pub struct WifiUi {
    pub networks: Vec<WifiNetwork>,
    pub selected: usize,
    pub status: String,
    pub error: bool,
    pub password_ssid: Option<String>,
    pub password_input: String,
    pub connected_ssid: String,
    pub connected_ip: String,
}

impl WifiUi {
    fn new() -> Self {
        Self {
            networks: Vec::new(),
            selected: 0,
            status: "Press R to scan for Wi-Fi networks".to_string(),
            error: false,
            password_ssid: None,
            password_input: String::new(),
            connected_ssid: String::new(),
            connected_ip: String::new(),
        }
    }

    pub fn scan(&mut self) {
        self.status = "Scanning...".to_string();
        self.error = false;
        let result = match run_helper(WIFI_HELPER, &["list"], None) {
            Ok((true, stdout, _)) => Ok(parse_wifi_networks(&stdout)),
            Ok((false, stdout, stderr)) => {
                let detail = if !stdout.trim().is_empty() { stdout } else { stderr };
                Err(detail.trim().lines().last().unwrap_or("scan failed").to_string())
            }
            Err(err) => Err(err),
        };
        self.apply_scan_result(result);
    }

    fn apply_scan_result(&mut self, result: Result<Vec<WifiNetwork>, String>) {
        match result {
            Ok(networks) => {
                let previous = self.networks.get(self.selected).map(|n| n.ssid.clone());
                self.networks = networks;
                self.selected = previous
                    .and_then(|ssid| self.networks.iter().position(|n| n.ssid == ssid))
                    .unwrap_or(0);
                if let Some(net) = self.networks.iter().find(|n| n.connected) {
                    self.connected_ssid = net.ssid.clone();
                }
                self.status = if self.networks.is_empty() {
                    "No Wi-Fi networks found".to_string()
                } else {
                    format!("{} network(s) found", self.networks.len())
                };
                self.error = false;
                log_line(&format!("Rigel Wi-Fi: networks={}", self.networks.len()));
            }
            Err(detail) => {
                self.status = format!("Wi-Fi scan failed: {detail}");
                self.error = true;
                log_line(&format!("Rigel Wi-Fi: error {detail}"));
            }
        }
    }

    pub fn connect(&mut self, ssid: &str, password: &str) {
        self.status = format!("Connecting to {ssid}...");
        self.error = false;
        match run_helper(WIFI_HELPER, &["connect", ssid, password], None) {
            Ok((true, stdout, _)) => {
                let mut got_ssid = ssid.to_string();
                let mut got_ip = String::new();
                for line in stdout.lines() {
                    let parts: Vec<&str> = line.trim().split('\t').collect();
                    if parts.len() >= 2 && parts[0] == "CONNECTED" {
                        got_ssid = parts[1].trim().to_string();
                        if parts.len() >= 3 {
                            got_ip = parts[2].trim().to_string();
                        }
                    }
                }
                self.connected_ssid = got_ssid.clone();
                self.connected_ip = got_ip.clone();
                self.status = if got_ip.is_empty() {
                    format!("Connected to {got_ssid}")
                } else {
                    format!("Connected to {got_ssid} ({got_ip})")
                };
                for net in &mut self.networks {
                    net.connected = net.ssid == got_ssid;
                }
                log_line(&format!("Rigel Wi-Fi: connected SSID={got_ssid} IP={got_ip}"));
            }
            Ok((false, stdout, stderr)) => {
                let detail = stdout
                    .trim()
                    .strip_prefix("ERROR\t")
                    .map(str::to_string)
                    .or_else(|| stderr.trim().lines().last().map(str::to_string))
                    .unwrap_or_else(|| "connection failed".to_string());
                self.status = format!("Could not connect: {detail}");
                self.error = true;
                log_line(&format!("Rigel Wi-Fi: error {detail}"));
            }
            Err(err) => {
                self.status = format!("Wi-Fi helper unavailable: {err}");
                self.error = true;
                log_line(&format!("Rigel Wi-Fi: error {err}"));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// OSD + lock screen + laptop state
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OsdKind {
    None,
    Brightness,
    Volume,
}

impl OsdKind {
    fn label(self) -> &'static str {
        match self {
            OsdKind::None => "none",
            OsdKind::Brightness => "brightness",
            OsdKind::Volume => "volume",
        }
    }
}

pub struct Laptop {
    pub home: PathBuf,
    pub user: String,
    pub wifi: WifiUi,
    pub focus: SettingsFocus,
    pub touchpad_selected: usize,
    pub appearance_selected: usize,
    pub touchpad: TouchpadConfig,
    pub gestures: TouchpadGestures,
    pub touchpad_found: bool,
    pub touchpad_name: Option<String>,
    pub battery: BatteryState,
    /// When true (Wayland session), opening Settings or pressing R starts the
    /// Wi-Fi scan on a background thread so the window stays responsive.
    pub async_wifi: bool,
    scan_rx: Option<mpsc::Receiver<Result<Vec<WifiNetwork>, String>>>,
    last_battery_poll: Instant,
    pub osd_kind: OsdKind,
    pub osd_value: i32,
    osd_until: Option<Instant>,
    pub locked: bool,
    pub lock_input: String,
    pub lock_message: String,
    pub lock_error: bool,
}

impl Laptop {
    pub fn new(home: &Path) -> Self {
        let user = std::env::var("USER")
            .ok()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| "rigel".to_string());
        Self {
            home: home.to_path_buf(),
            user,
            wifi: WifiUi::new(),
            focus: SettingsFocus::Wifi,
            touchpad_selected: 0,
            appearance_selected: 0,
            touchpad: TouchpadConfig::load(home),
            gestures: TouchpadGestures::new(),
            touchpad_found: false,
            touchpad_name: None,
            battery: read_battery_from(Path::new("/sys/class/power_supply")),
            async_wifi: false,
            scan_rx: None,
            last_battery_poll: Instant::now(),
            osd_kind: OsdKind::None,
            osd_value: 50,
            osd_until: None,
            locked: false,
            lock_input: String::new(),
            lock_message: String::new(),
            lock_error: false,
        }
    }

    /// Called when the Settings window is opened: starts Wi-Fi scanning (the
    /// picker is the explicit way to turn networking on) and logs the action.
    pub fn open_settings(&mut self) {
        self.focus = SettingsFocus::Wifi;
        self.wifi.password_ssid = None;
        self.wifi.password_input.clear();
        log_line("Rigel Settings: opened");
        if self.async_wifi {
            self.start_scan_async();
        } else {
            self.wifi.scan();
        }
        self.write_wifi_state();
    }

    pub fn start_scan_async(&mut self) {
        self.wifi.status = "Scanning...".to_string();
        self.wifi.error = false;
        let (tx, rx) = mpsc::channel();
        self.scan_rx = Some(rx);
        std::thread::spawn(move || {
            let result = match run_helper(WIFI_HELPER, &["list"], None) {
                Ok((true, stdout, _)) => Ok(parse_wifi_networks(&stdout)),
                Ok((false, stdout, stderr)) => {
                    let detail = if !stdout.trim().is_empty() { stdout } else { stderr };
                    Err(detail.trim().lines().last().unwrap_or("scan failed").to_string())
                }
                Err(err) => Err(err),
            };
            let _ = tx.send(result);
        });
    }

    pub fn osd_visible(&self) -> bool {
        self.osd_until.map(|t| Instant::now() < t).unwrap_or(false) && self.osd_kind != OsdKind::None
    }

    /// Poll battery state and expire the OSD. Returns true when a redraw is needed.
    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        if let Some(rx) = self.scan_rx.take() {
            match rx.try_recv() {
                Ok(result) => {
                    self.wifi.apply_scan_result(result);
                    changed = true;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.scan_rx = Some(rx);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.wifi.error = true;
                    self.wifi.status = "Wi-Fi scan failed: helper stopped".to_string();
                    changed = true;
                }
            }
        }
        if self.last_battery_poll.elapsed() >= Duration::from_millis(400) {
            self.last_battery_poll = Instant::now();
            let battery = read_battery_from(Path::new("/sys/class/power_supply"));
            if battery != self.battery {
                self.battery = battery;
                changed = true;
            }
        }
        if let Some(until) = self.osd_until {
            if Instant::now() >= until {
                self.osd_until = None;
                self.osd_kind = OsdKind::None;
                changed = true;
            }
        }
        changed
    }

    pub fn state_text(&self) -> String {
        let osd_visible = if self.osd_visible() { 1 } else { 0 };
        let status: String = self.battery.status.chars().filter(|c| *c != '\n' && *c != '\r').collect();
        let ssid: String = self
            .wifi
            .connected_ssid
            .chars()
            .filter(|c| *c != '\n' && *c != '\r' && *c != '\t')
            .collect();
        format!(
            "LOCKED={}\nBATTERY_PRESENT={}\nBATTERY_PERCENT={}\nBATTERY_STATUS={}\nAC_ONLINE={}\nTOUCHPAD_FOUND={}\nTAP_TO_CLICK={}\nTWO_FINGER_SCROLL={}\nNATURAL_SCROLL={}\nOSD_VISIBLE={}\nOSD_KIND={}\nOSD_VALUE={}\nWIFI_CONNECTED={}\n",
            if self.locked { 1 } else { 0 },
            if self.battery.present { 1 } else { 0 },
            self.battery.percent,
            status,
            if self.battery.ac_online { 1 } else { 0 },
            if self.touchpad_found { 1 } else { 0 },
            if self.touchpad.tap_to_click { 1 } else { 0 },
            if self.touchpad.two_finger_scroll { 1 } else { 0 },
            if self.touchpad.natural_scroll { 1 } else { 0 },
            osd_visible,
            self.osd_kind.label(),
            self.osd_value,
            ssid,
        )
    }

    // -----------------------------------------------------------------------
    // Global hardware keys
    // -----------------------------------------------------------------------

    pub fn handle_hotkey(&mut self, code: u16) -> bool {
        let (kind, direction, label) = match code {
            225 => (OsdKind::Brightness, "up", "brightness"),
            224 => (OsdKind::Brightness, "down", "brightness"),
            115 => (OsdKind::Volume, "up", "volume"),
            114 => (OsdKind::Volume, "down", "volume"),
            113 => (OsdKind::Volume, "mute", "mute"),
            _ => return false,
        };
        let mut osd_value = self.osd_value;
        match run_helper(HW_HELPER, &[label, direction], None) {
            Ok((true, stdout, _)) => {
                if let Some(value) = parse_kv(&stdout, "BRIGHTNESS").or_else(|| parse_kv(&stdout, "VOLUME")) {
                    osd_value = value.clamp(0, 100);
                } else {
                    osd_value = self.fallback_value(kind, direction);
                }
                self.osd_kind = kind;
                self.osd_value = osd_value;
                self.osd_until = Some(Instant::now() + Duration::from_secs(3));
                if label == "mute" {
                    let muted = parse_kv(&stdout, "MUTED").unwrap_or(0) != 0;
                    log_line(&format!("Rigel OSD: mute {}", if muted { "on" } else { "off" }));
                } else {
                    log_line(&format!("Rigel OSD: {} {}%" , label, osd_value));
                }
            }
            _ => {
                osd_value = self.fallback_value(kind, direction);
                self.osd_kind = kind;
                self.osd_value = osd_value;
                self.osd_until = Some(Instant::now() + Duration::from_secs(3));
                if label == "mute" {
                    log_line("Rigel OSD: mute off");
                } else {
                    log_line(&format!("Rigel OSD: {} {}%", label, osd_value));
                }
            }
        }
        true
    }

    fn fallback_value(&self, kind: OsdKind, direction: &str) -> i32 {
        let spare = match kind {
            OsdKind::Brightness => 70,
            OsdKind::Volume => 60,
            OsdKind::None => 50,
        };
        let base = if self.osd_kind == kind { self.osd_value } else { spare };
        match direction {
            "up" => (base + 5).clamp(0, 100),
            "down" => (base - 5).clamp(0, 100),
            _ => base,
        }
    }

    // -----------------------------------------------------------------------
    // Lock screen and suspend
    // -----------------------------------------------------------------------

    pub fn verify_password(&self, password: &str) -> bool {
        let data = format!("{password}\n");
        match run_helper(HW_HELPER, &["auth", &self.user], Some(&data)) {
            Ok((true, _, _)) => true,
            _ => false,
        }
    }

    pub fn lock(&mut self) {
        self.locked = true;
        self.lock_input.clear();
        self.lock_message.clear();
        self.lock_error = false;
        self.osd_until = None;
        self.osd_kind = OsdKind::None;
    }

    pub fn handle_lock_key(&mut self, code: u16, shift: bool) {
        match code {
            14 => {
                self.lock_input.pop();
                self.lock_message.clear();
            }
            28 => {
                let password = std::mem::take(&mut self.lock_input);
                if self.verify_password(&password) {
                    self.locked = false;
                    self.lock_message.clear();
                    self.lock_error = false;
                    log_line("Rigel lock: unlocked");
                } else {
                    self.lock_message = "Wrong password. Try again.".to_string();
                    self.lock_error = true;
                    log_line("Rigel lock: wrong password");
                }
            }
            _ => {
                if let Some(ch) = key_to_char(code, shift) {
                    if !ch.is_control() && self.lock_input.len() < 128 {
                        self.lock_input.push(ch);
                        self.lock_message.clear();
                    }
                }
            }
        }
    }

    /// Suspend through the root helper (writes "mem" to /sys/power/state and
    /// returns after resume). The caller logs the resumed/locked line.
    pub fn suspend(&mut self) {
        log_line("Rigel power: suspending");
        match run_helper(HW_HELPER, &["suspend"], None) {
            Ok((true, _, _)) => {}
            Ok((false, _, stderr)) => {
                log_line(&format!("Rigel power: suspend helper failed: {}", stderr.trim()));
            }
            Err(err) => log_line(&format!("Rigel power: suspend helper unavailable: {err}")),
        }
        self.lock();
    }

    // -----------------------------------------------------------------------
    // Settings interaction
    // -----------------------------------------------------------------------

    fn activate_selected_network(&mut self) {
        let Some(net) = self.wifi.networks.get(self.wifi.selected).cloned() else {
            self.wifi.status = "No network selected".to_string();
            return;
        };
        if net.security == "open" || net.security.is_empty() {
            self.wifi.connect(&net.ssid, "");
            self.write_wifi_state();
        } else {
            self.wifi.password_ssid = Some(net.ssid.clone());
            self.wifi.password_input.clear();
            self.wifi.status = format!("Password required for {}", net.ssid);
            log_line(&format!("Rigel Wi-Fi: password for {}", net.ssid));
        }
    }

    fn write_wifi_state(&self) {
        let dir = self.home.join(".config/rigel");
        let _ = fs::create_dir_all(&dir);
        let path = dir.join("wifi-state");
        if self.wifi.connected_ssid.is_empty() {
            let _ = fs::remove_file(path);
        } else {
            let clean: String = format!(
                "{}\t{}\n",
                self.wifi.connected_ssid.replace(['\n', '\r', '\t'], " "),
                self.wifi.connected_ip.replace(['\n', '\r', '\t'], " ")
            );
            let _ = fs::write(path, clean);
        }
    }

    fn toggle_selected_touchpad(&mut self) {
        self.touchpad.toggle(self.touchpad_selected);
        if let Err(err) = self.touchpad.save(&self.home) {
            log_line(&format!("Rigel touchpad: could not save settings: {err}"));
        }
        // In the Wayland session, apply the saved values to the labwc +
        // libinput config and reload it (SIGHUP). Ignored when the helper is
        // not installed (framebuffer desktop or unit tests).
        let helper = "/usr/bin/rigel-input-apply";
        if Path::new(helper).exists() {
            let _ = Command::new(helper).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
        log_line(&format!(
            "Rigel touchpad: setting tap_to_click={} two_finger_scroll={} natural_scroll={}",
            if self.touchpad.tap_to_click { 1 } else { 0 },
            if self.touchpad.two_finger_scroll { 1 } else { 0 },
            if self.touchpad.natural_scroll { 1 } else { 0 },
        ));
    }

    pub fn settings_key(&mut self, code: u16, shift: bool) {
        if self.wifi.password_ssid.is_some() {
            match code {
                1 => {
                    self.wifi.password_ssid = None;
                    self.wifi.password_input.clear();
                    self.wifi.status = "Connection cancelled".to_string();
                }
                14 => {
                    self.wifi.password_input.pop();
                }
                28 => {
                    let ssid = self.wifi.password_ssid.take().unwrap_or_default();
                    let password = std::mem::take(&mut self.wifi.password_input);
                    self.wifi.connect(&ssid, &password);
                    self.write_wifi_state();
                }
                _ => {
                    if let Some(ch) = key_to_char(code, shift) {
                        if !ch.is_control() && self.wifi.password_input.len() < 128 {
                            self.wifi.password_input.push(ch);
                        }
                    }
                }
            }
            return;
        }
        if code == 15 {
            self.focus = match self.focus {
                SettingsFocus::Wifi => SettingsFocus::Touchpad,
                SettingsFocus::Touchpad => SettingsFocus::Appearance,
                SettingsFocus::Appearance => SettingsFocus::Wifi,
            };
            return;
        }
        if self.focus == SettingsFocus::Appearance {
            self.appearance_key(code);
            return;
        }
        match self.focus {
            SettingsFocus::Wifi => match code {
                103 => {
                    if !self.wifi.networks.is_empty() && self.wifi.selected > 0 {
                        self.wifi.selected -= 1;
                    }
                }
                108 => {
                    if !self.wifi.networks.is_empty() && self.wifi.selected + 1 < self.wifi.networks.len() {
                        self.wifi.selected += 1;
                    }
                }
                19 => {
                    if self.async_wifi {
                        self.start_scan_async();
                    } else {
                        self.wifi.scan();
                    }
                }
                28 => self.activate_selected_network(),
                _ => {}
            },
            SettingsFocus::Touchpad => match code {
                103 => {
                    if self.touchpad_selected > 0 {
                        self.touchpad_selected -= 1;
                    }
                }
                108 => {
                    if self.touchpad_selected < 2 {
                        self.touchpad_selected += 1;
                    }
                }
                28 | 57 => self.toggle_selected_touchpad(),
                _ => {}
            },
            SettingsFocus::Appearance => self.appearance_key(code),
        }
    }

    // -----------------------------------------------------------------------
    // Appearance / ricing
    // -----------------------------------------------------------------------

    fn save_theme(&mut self, theme: Theme) {
        match theme::save(theme) {
            Ok(()) => log_line(&format!(
                "Rigel Theme: saved preset={} mode={} accent={} radius={} font={} wallpaper={} align={} style={}",
                theme.preset,
                match theme.mode { Mode::Dark => "dark", Mode::Light => "light" },
                theme::hex_string(theme.accent),
                theme.radius,
                match theme.font { FontChoice::Sans => "sans", FontChoice::Mono => "mono" },
                theme.wallpaper,
                match theme.taskbar_align { TaskbarAlign::Center => "center", TaskbarAlign::Left => "left" },
                match theme.taskbar_style { TaskbarStyle::Floating => "floating", TaskbarStyle::Docked => "docked" },
            )),
            Err(err) => log_line(&format!("Rigel Theme: could not save: {err}")),
        }
    }

    /// Applies one change on top of the current theme. Editing a field while
    /// the Monochrome preset is active switches to Windows 11 first, so the
    /// change is actually visible (Monochrome deliberately ignores accent).
    fn edit_theme(&mut self, change: impl FnOnce(&mut Theme)) {
        let mut theme = theme::current();
        if theme.preset == "monochrome" {
            let mut base = Theme::with_preset("windows11");
            base.mode = theme.mode;
            base.radius = theme.radius;
            base.font = theme.font;
            base.wallpaper = theme.wallpaper;
            base.taskbar_align = theme.taskbar_align;
            base.taskbar_style = theme.taskbar_style;
            theme = base;
        }
        change(&mut theme);
        self.save_theme(theme);
    }

    fn select_preset(&mut self, index: usize) {
        let (id, _) = theme::PRESET_LABELS[index % theme::PRESET_LABELS.len()];
        self.save_theme(Theme::with_preset(id));
    }

    fn cycle_preset(&mut self, delta: i32) {
        let current = theme::current().preset;
        let index = theme::PRESET_LABELS
            .iter()
            .position(|(id, _)| *id == current)
            .unwrap_or(0) as i32;
        let next = (index + delta).rem_euclid(theme::PRESET_LABELS.len() as i32) as usize;
        self.select_preset(next);
    }

    fn cycle_accent(&mut self, delta: i32) {
        let current = theme::current().accent;
        let index = theme::ACCENT_SWATCHES
            .iter()
            .position(|(_, color)| *color == current)
            .unwrap_or(0) as i32;
        let next = (index + delta).rem_euclid(theme::ACCENT_SWATCHES.len() as i32) as usize;
        let color = theme::ACCENT_SWATCHES[next].1;
        self.edit_theme(|theme| theme.accent = color);
    }

    fn cycle_wallpaper(&mut self, delta: i32) {
        let current = theme::current().wallpaper;
        let index = theme::WALLPAPERS
            .iter()
            .position(|(id, _)| *id == current)
            .unwrap_or(0) as i32;
        let next = (index + delta).rem_euclid(theme::WALLPAPERS.len() as i32) as usize;
        let id = theme::WALLPAPERS[next].0;
        self.edit_theme(|theme| theme.wallpaper = id);
    }

    fn appearance_key(&mut self, code: u16) {
        let row = self.appearance_selected.min(APPEARANCE_ROWS - 1);
        match code {
            103 => self.appearance_selected = row.saturating_sub(1),
            108 => self.appearance_selected = (row + 1).min(APPEARANCE_ROWS - 1),
            105 => self.appearance_change(row, -1),
            106 => self.appearance_change(row, 1),
            28 | 57 => {
                if row == APPEARANCE_ROWS - 1 {
                    self.save_theme(Theme::default());
                } else {
                    self.appearance_change(row, 1);
                }
            }
            _ => {}
        }
    }

    fn appearance_change(&mut self, row: usize, delta: i32) {
        match row {
            0 => self.cycle_preset(delta),
            1 => self.cycle_accent(delta),
            2 => {
                let next = if theme::current().mode == Mode::Dark { Mode::Light } else { Mode::Dark };
                self.edit_theme(|theme| theme.mode = next);
            }
            3 => {
                let step = if delta < 0 { -2 } else { 2 };
                let radius = (theme::current().radius + step).clamp(0, 24);
                self.edit_theme(|theme| theme.radius = radius);
            }
            4 => {
                let next = if theme::current().font == FontChoice::Sans {
                    FontChoice::Mono
                } else {
                    FontChoice::Sans
                };
                self.edit_theme(|theme| theme.font = next);
            }
            5 => self.cycle_wallpaper(delta),
            6 => {
                let next = if theme::current().taskbar_align == TaskbarAlign::Center {
                    TaskbarAlign::Left
                } else {
                    TaskbarAlign::Center
                };
                self.edit_theme(|theme| theme.taskbar_align = next);
            }
            7 => {
                let next = if theme::current().taskbar_style == TaskbarStyle::Floating {
                    TaskbarStyle::Docked
                } else {
                    TaskbarStyle::Floating
                };
                self.edit_theme(|theme| theme.taskbar_style = next);
            }
            _ => self.save_theme(Theme::default()),
        }
    }

    fn appearance_click(&mut self, x: i32, y: i32, content: Rect) -> bool {
        for row in 0..APPEARANCE_ROWS {
            let rect = appearance_row(content, row);
            if !rect.contains(x, y) {
                continue;
            }
            self.appearance_selected = row;
            if row == 1 {
                // Accent swatches sit at the right of the row.
                let swatches = accent_swatches_rect(content);
                if swatches.contains(x, y) {
                    let idx = ((x - swatches.x) / 30).clamp(0, 7) as usize;
                    let color = theme::ACCENT_SWATCHES[idx].1;
                    self.edit_theme(|theme| theme.accent = color);
                    return true;
                }
                self.cycle_accent(1);
                return true;
            }
            if row == 8 {
                self.save_theme(Theme::default());
                return true;
            }
            // Left third of a row steps back, the rest steps forward.
            let delta = if x < rect.x + rect.w / 3 { -1 } else { 1 };
            self.appearance_change(row, delta);
            return true;
        }
        false
    }

    pub fn settings_click(&mut self, x: i32, y: i32, rect: Rect, active: bool) -> bool {
        if !active || self.wifi.password_ssid.is_some() {
            return false;
        }
        // Tabs first: clicking a tab switches the visible page.
        for (idx, tab) in settings_tabs(rect).iter().enumerate() {
            if tab.contains(x, y) {
                self.focus = match idx {
                    0 => SettingsFocus::Wifi,
                    1 => SettingsFocus::Touchpad,
                    _ => SettingsFocus::Appearance,
                };
                return true;
            }
        }
        let content = settings_content(rect);
        match self.focus {
            SettingsFocus::Wifi => {
                for idx in 0..self.wifi.networks.len() {
                    if network_row(content, idx).contains(x, y) {
                        if self.wifi.selected == idx {
                            self.activate_selected_network();
                        } else {
                            self.wifi.selected = idx;
                        }
                        return true;
                    }
                }
            }
            SettingsFocus::Touchpad => {
                for idx in 0..3 {
                    if toggle_row(content, idx).contains(x, y) {
                        self.touchpad_selected = idx;
                        self.toggle_selected_touchpad();
                        return true;
                    }
                }
            }
            SettingsFocus::Appearance => {
                if self.appearance_click(x, y, content) {
                    return true;
                }
            }
        }
        false
    }

    // -----------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------

    pub fn draw_battery(&self, canvas: &mut Canvas, rect: Rect, clip: Rect) {
        if !self.battery.present && !self.battery.ac_online {
            return;
        }
        if self.battery.present {
            let charging = self.battery.status.to_ascii_lowercase().starts_with("charg");
            let radius = 3;
            let shell = Rect::new(rect.x, rect.y + 7, 28, 14);
            canvas.stroke_round_rect(shell, radius, BORDER());
            canvas.fill_rect(Rect::new(shell.right(), rect.y + 11, 3, 6), BORDER());
            let inner_w = 20;
            let fill = ((self.battery.percent.clamp(0, 100) * inner_w) / 100).max(2);
            canvas.fill_round_rect(Rect::new(rect.x + 4, rect.y + 10, fill, 8), 2, if charging { ACCENT() } else { WHITE() });
            let status = self.battery.status.to_ascii_lowercase();
            let label = if status.contains("charg") && !status.contains("discharg") {
                "CHG"
            } else if status.contains("discharg") {
                "DISCHG"
            } else if status.contains("full") {
                "FULL"
            } else if status.contains("not") {
                "AC"
            } else {
                "BAT"
            };
            let text = format!("{}% {}", self.battery.percent, label);
            canvas.draw_text_clip(rect.x + 38, rect.y + 5, &text, if charging { ACCENT() } else { TEXT() }, Font::Body, clip);
        } else {
            canvas.draw_text_clip(rect.x, rect.y + 5, "AC", TEXT(), Font::Body, clip);
        }
    }

    fn draw_settings_tabs(&self, canvas: &mut Canvas, rect: Rect, active: bool) {
        let tabs = settings_tabs(rect);
        let labels = ["Wi-Fi", "Touchpad", "Appearance"];
        for (idx, tab) in tabs.iter().enumerate() {
            let selected = match self.focus {
                SettingsFocus::Wifi => idx == 0,
                SettingsFocus::Touchpad => idx == 1,
                SettingsFocus::Appearance => idx == 2,
            };
            let radius = theme::RADIUS().min(10);
            if selected {
                canvas.fill_round_rect(*tab, radius, if active { ACCENT() } else { ACCENT_DIM() });
                canvas.draw_text_center(tab.x + tab.w / 2, tab.y + 6, labels[idx], INK(), Font::Body, *tab);
            } else {
                canvas.fill_round_rect(*tab, radius, PANEL());
                canvas.stroke_round_rect(*tab, radius, BORDER());
                canvas.draw_text_center(tab.x + tab.w / 2, tab.y + 6, labels[idx], TEXT(), Font::Body, *tab);
            }
        }
    }

    pub fn draw_settings(&self, canvas: &mut Canvas, rect: Rect, active: bool) {
        let content = settings_content(rect);
        // Soft header band and tab bar.
        self.draw_settings_tabs(canvas, rect, active);
        let radius = theme::RADIUS().min(12);
        match self.focus {
            SettingsFocus::Wifi => self.draw_settings_wifi(canvas, content, active, radius),
            SettingsFocus::Touchpad => self.draw_settings_touchpad(canvas, content, active, radius),
            SettingsFocus::Appearance => self.draw_settings_appearance(canvas, content, active, radius),
        }
        let hint_text = match self.focus {
            SettingsFocus::Wifi => "R scan  Up/Down select  Enter connect  Tab next page",
            SettingsFocus::Touchpad => "Up/Down select  Space/Enter toggle  Tab next page",
            SettingsFocus::Appearance => "Up/Down select  Left/Right change  Space/Enter toggle  Tab next page",
        };
        let hint = Rect::new(content.x + 10, content.bottom() - 22, content.w - 20, 20);
        canvas.draw_text_clip(hint.x, hint.y, hint_text, FAINT(), Font::Body, hint);
    }

    fn draw_settings_wifi(&self, canvas: &mut Canvas, content: Rect, active: bool, radius: i32) {
        let (left, _right) = settings_panes_from(content);
        let wifi_focus = active && self.focus == SettingsFocus::Wifi;
        canvas.fill_round_rect(left, radius, PANEL());
        canvas.stroke_round_rect(left, radius, if wifi_focus { ACCENT() } else { BORDER() });
        canvas.draw_text_clip(left.x + 14, left.y + 10, "Wi-Fi", TEXT(), Font::Title, left);
        canvas.fill_round_rect(Rect::new(left.x + 14, left.y + 38, 28, 3), 1, ACCENT());
        let status_color = if self.wifi.error { ERROR() } else { MUTED() };
        canvas.draw_text_clip(left.x + 14, left.y + 48, &self.wifi.status, status_color, Font::Body, Rect::new(left.x + 8, left.y + 44, left.w - 16, 20));
        if !self.wifi.connected_ssid.is_empty() {
            let line = if self.wifi.connected_ip.is_empty() {
                format!("Connected: {}", self.wifi.connected_ssid)
            } else {
                format!("Connected: {} ({})", self.wifi.connected_ssid, self.wifi.connected_ip)
            };
            canvas.draw_text_clip(left.x + 14, left.y + 66, &line, ACCENT(), Font::Body, Rect::new(left.x + 8, left.y + 62, left.w - 16, 20));
        }
        let list_clip = Rect::new(left.x + 6, left.y + 84, left.w - 12, (left.h - 172).max(40));
        if self.wifi.networks.is_empty() {
            canvas.draw_text_clip(left.x + 14, left.y + 96, "No networks yet. Press R to scan.", MUTED(), Font::Body, list_clip);
        }
        for (idx, net) in self.wifi.networks.iter().enumerate() {
            let row = network_row_from(left, idx);
            if row.y + row.h > list_clip.bottom() {
                break;
            }
            if idx == self.wifi.selected {
                canvas.fill_round_rect_clip(row, list_clip, 6, SELECT());
                canvas.stroke_round_rect(row, 6, if wifi_focus { ACCENT() } else { ACCENT_DIM() });
            }
            let label = if net.connected { format!("> {}", net.ssid) } else { net.ssid.clone() };
            let text_clip = Rect::new(row.x + 10, row.y, row.w - 100, row.h);
            canvas.draw_text_clip(row.x + 10, row.y + 5, &label, if idx == self.wifi.selected { TEXT() } else { MUTED() }, Font::Body, text_clip);
            let sec = if net.security == "open" { "open".to_string() } else { net.security.to_ascii_uppercase() };
            let right_text = format!("{}% {}", net.signal, sec);
            canvas.draw_text_right(row.right() - 10, row.y + 5, &right_text, TEXT(), Font::Body, row);
        }
        if let Some(ssid) = &self.wifi.password_ssid {
            let prompt = Rect::new(left.x + 10, left.bottom() - 106, left.w - 20, 92);
            canvas.fill_round_rect(prompt, radius.min(8), SURFACE());
            canvas.stroke_round_rect(prompt, radius.min(8), ACCENT());
            canvas.draw_text_clip(prompt.x + 12, prompt.y + 10, &format!("Password for {ssid}"), TEXT(), Font::Body, prompt);
            let field = Rect::new(prompt.x + 12, prompt.y + 36, prompt.w - 24, 30);
            canvas.fill_round_rect(field, 6, EDITOR_BG());
            canvas.stroke_round_rect(field, 6, ACCENT());
            let masked = "*".repeat(self.wifi.password_input.chars().count().min(48));
            canvas.draw_text_clip(field.x + 8, field.y + 7, &masked, TEXT(), Font::Body, field.inset(4, 0));
            canvas.draw_text_clip(prompt.x + 12, prompt.y + 70, "Enter connects / Esc cancels", FAINT(), Font::Body, prompt);
        }
    }

    fn draw_settings_touchpad(&self, canvas: &mut Canvas, content: Rect, active: bool, radius: i32) {
        let (_left, right) = settings_panes_from(content);
        let pad_focus = active && self.focus == SettingsFocus::Touchpad;
        canvas.fill_round_rect(right, radius, PANEL());
        canvas.stroke_round_rect(right, radius, if pad_focus { ACCENT() } else { BORDER() });
        canvas.draw_text_clip(right.x + 14, right.y + 10, "Touchpad", TEXT(), Font::Title, right);
        canvas.fill_round_rect(Rect::new(right.x + 14, right.y + 38, 28, 3), 1, ACCENT());
        let found_line = if let Some(name) = &self.touchpad_name {
            format!("Found: {name}")
        } else {
            "Not detected yet - settings still apply".to_string()
        };
        let found_clip = Rect::new(right.x + 8, right.y + 44, right.w - 16, 20);
        canvas.draw_text_clip(right.x + 14, right.y + 48, &found_line, if self.touchpad_found { ACCENT() } else { MUTED() }, Font::Body, found_clip);
        let labels = [
            ("Tap to click", self.touchpad.tap_to_click),
            ("Two-finger scroll", self.touchpad.two_finger_scroll),
            ("Natural scroll", self.touchpad.natural_scroll),
        ];
        for (idx, (label, enabled)) in labels.iter().enumerate() {
            let row = toggle_row_from(right, idx);
            if idx == self.touchpad_selected {
                canvas.fill_round_rect(row, 6, SELECT());
                canvas.stroke_round_rect(row, 6, if pad_focus { ACCENT() } else { ACCENT_DIM() });
            } else {
                canvas.fill_round_rect(row, 6, HOVER());
                canvas.stroke_round_rect(row, 6, BORDER());
            }
            let checkbox = Rect::new(row.x + 12, row.y + 8, 18, 18);
            canvas.fill_round_rect(checkbox, 5, if *enabled { ACCENT() } else { EDITOR_BG() });
            canvas.stroke_round_rect(checkbox, 5, if *enabled { ACCENT() } else { BORDER() });
            if *enabled {
                canvas.draw_text_clip(checkbox.x + 4, checkbox.y + 1, "x", INK(), Font::Body, checkbox);
            }
            canvas.draw_text_clip(row.x + 42, row.y + 7, label, if *enabled { TEXT() } else { MUTED() }, Font::Body, row);
            canvas.draw_text_right(row.right() - 12, row.y + 7, if *enabled { "ON" } else { "OFF" }, if *enabled { ACCENT() } else { MUTED() }, Font::Body, row);
        }
    }

    fn draw_settings_appearance(&self, canvas: &mut Canvas, content: Rect, active: bool, radius: i32) {
        let theme_now = theme::current();
        let focus = active && self.focus == SettingsFocus::Appearance;
        let card = settings_panes_from(content).0;
        canvas.fill_round_rect(card, radius, PANEL());
        canvas.stroke_round_rect(card, radius, if focus { ACCENT() } else { BORDER() });
        let header = Rect::new(card.x + 14, card.y + 8, card.w - 28, 30);
        canvas.draw_text_clip(header.x, header.y, "Appearance", TEXT(), Font::Title, header);
        let sub = "Theme presets and ricing. Changes save to ~/.config/rigel/theme.conf and apply live.";
        canvas.draw_text_clip(header.x, header.y + 24, sub, FAINT(), Font::Body, card);

        let preset_label = theme::PRESET_LABELS
            .iter()
            .find(|(id, _)| *id == theme_now.preset)
            .map(|(_, label)| *label)
            .unwrap_or("Windows 11");
        let mode_label = match theme_now.mode { Mode::Dark => "Dark", Mode::Light => "Light" };
        let font_label = match theme_now.font { FontChoice::Sans => "Sans (Inter)", FontChoice::Mono => "Mono" };
        let wp_label = theme::WALLPAPERS
            .iter()
            .find(|(id, _)| *id == theme_now.wallpaper)
            .map(|(_, label)| *label)
            .unwrap_or("Bloom");
        let align_label = match theme_now.taskbar_align { TaskbarAlign::Center => "Center", TaskbarAlign::Left => "Left" };
        let style_label = match theme_now.taskbar_style { TaskbarStyle::Floating => "Floating", TaskbarStyle::Docked => "Docked" };
        let values: [String; APPEARANCE_ROWS] = [
            format!("< {preset_label} >"),
            String::new(),
            format!("< {mode_label} >"),
            format!("< {} px >", theme_now.radius),
            format!("< {font_label} >"),
            format!("< {wp_label} >"),
            format!("< {align_label} >"),
            format!("< {style_label} >"),
            "Reset to Windows 11".to_string(),
        ];
        for row_idx in 0..APPEARANCE_ROWS {
            let row = appearance_row(content, row_idx);
            let selected = row_idx == self.appearance_selected;
            if selected {
                canvas.fill_round_rect(row, 6, SELECT());
                canvas.stroke_round_rect(row, 6, if focus { ACCENT() } else { ACCENT_DIM() });
            } else {
                canvas.fill_round_rect(row, 6, SURFACE());
                canvas.stroke_round_rect(row, 6, HAIRLINE());
            }
            canvas.draw_text_clip(row.x + 12, row.y + 10, APPEARANCE_LABELS[row_idx], if selected { TEXT() } else { MUTED() }, Font::Body, row);
            if row_idx == 1 {
                let swatches = accent_swatches_rect(content);
                for (i, (_name, color)) in theme::ACCENT_SWATCHES.iter().enumerate() {
                    let sw = Rect::new(swatches.x + i as i32 * 30, swatches.y, 22, 22);
                    canvas.fill_round_rect(sw, 7, *color);
                    let is_current = *color == theme_now.accent;
                    canvas.stroke_round_rect(sw, 7, if is_current { if theme::IS_LIGHT() { TEXT() } else { WHITE() } } else { HAIRLINE_STRONG() });
                    if is_current {
                        canvas.stroke_round_rect(sw.inset(-2, -2), 9, ACCENT());
                    }
                }
                let hex = theme::hex_string(theme_now.accent);
                canvas.draw_text_right(swatches.x - 12, row.y + 10, &hex, TEXT(), Font::Body, row);
            } else if row_idx == 3 {
                let slider = Rect::new(row.right() - 190, row.y + 16, 120, 6);
                canvas.fill_round_rect(slider, 3, EDITOR_BG());
                let pct = (theme_now.radius.clamp(0, 24) as i32 * slider.w) / 24;
                canvas.fill_round_rect(Rect::new(slider.x, slider.y, pct.max(4), slider.h), 3, ACCENT());
                let knob = Rect::new(slider.x + pct - 5, row.y + 11, 12, 16);
                canvas.fill_round_rect(knob, 5, WHITE());
                canvas.draw_text_right(slider.x - 10, row.y + 10, &values[row_idx], TEXT(), Font::Body, row);
            } else if row_idx == 8 {
                canvas.draw_text_right(row.right() - 12, row.y + 10, &values[row_idx], ACCENT(), Font::Body, row);
            } else {
                canvas.draw_text_right(row.right() - 12, row.y + 10, &values[row_idx], TEXT(), Font::Body, row);
            }
        }
    }

    pub fn draw_osd(&self, canvas: &mut Canvas) {
        if !self.osd_visible() {
            return;
        }
        let w = canvas.width as i32;
        let h = canvas.height as i32;
        let box_rect = Rect::new((w - 320) / 2, h - 136, 320, 78);
        let radius = theme::RADIUS().min(14);
        canvas.fill_round_rect_alpha(Rect::new(box_rect.x + 2, box_rect.y + 4, box_rect.w, box_rect.h), radius + 2, BACKDROP(), 70);
        canvas.fill_round_rect_gradient(box_rect, radius, PANEL(), crate::theme::blend(PANEL(), crate::theme::BLACK(), 90));
        canvas.stroke_round_rect(box_rect, radius, HAIRLINE());
        let label = match self.osd_kind {
            OsdKind::Brightness => "Brightness",
            OsdKind::Volume => "Volume",
            OsdKind::None => "",
        };
        if label.is_empty() {
            return;
        }
        let title = format!("{} {}%", label, self.osd_value);
        canvas.draw_text_center(box_rect.x + box_rect.w / 2, box_rect.y + 10, &title, TEXT(), Font::Title, box_rect);
        let bar = Rect::new(box_rect.x + 24, box_rect.y + 48, box_rect.w - 48, 10);
        canvas.fill_round_rect(bar, 5, EDITOR_BG());
        let fill = ((self.osd_value.clamp(0, 100) * bar.w) / 100).max(6);
        canvas.fill_round_rect(Rect::new(bar.x, bar.y, fill, bar.h), 5, ACCENT());
    }

    pub fn draw_lock(&self, canvas: &mut Canvas) {
        let w = canvas.width as i32;
        let h = canvas.height as i32;
        canvas.fill(BG_DARK());
        let mut wp = Canvas::new(canvas.width, canvas.height);
        crate::gfx::paint_wallpaper(&mut wp);
        canvas.pixels.copy_from_slice(&wp.pixels);
        // Darken the wallpaper slightly so white lock text stays readable.
        canvas.fill_rect_alpha(Rect::new(0, 0, w, h), BACKDROP(), 90);
        let full = Rect::new(0, 0, w, h);
        let radius = theme::RADIUS().min(16);
        let avatar = Rect::new(w / 2 - 40, h / 2 - 186, 80, 80);
        canvas.fill_round_rect_alpha(Rect::new(avatar.x + 2, avatar.y + 4, avatar.w, avatar.h), 40, BACKDROP(), 80);
        canvas.fill_round_rect(avatar, 40, ACCENT());
        canvas.draw_mark(w / 2, avatar.y + 40, 24.0, 255);
        canvas.draw_text_center(w / 2, h / 2 - 94, "RIGEL", WHITE(), Font::Brand, full);
        canvas.draw_text_center(w / 2, h / 2 - 48, "Locked", WHITE(), Font::Title, full);
        let panel = Rect::new((w - 460) / 2, h / 2 - 10, 460, 170);
        canvas.fill_round_rect_alpha(Rect::new(panel.x + 2, panel.y + 4, panel.w, panel.h), radius + 2, BACKDROP(), 90);
        canvas.fill_round_rect_gradient(panel, radius, PANEL(), crate::theme::blend(PANEL(), crate::theme::BLACK(), 80));
        canvas.stroke_round_rect(panel, radius, HAIRLINE());
        canvas.draw_text_center(panel.x + panel.w / 2, panel.y + 18, "Enter your password to unlock", MUTED(), Font::Body, panel);
        let field = Rect::new(panel.x + 28, panel.y + 50, panel.w - 56, 38);
        canvas.fill_round_rect(field, 8, EDITOR_BG());
        canvas.stroke_round_rect(field, 8, if self.lock_error { ERROR() } else { ACCENT() });
        let masked = "*".repeat(self.lock_input.chars().count().min(48));
        canvas.draw_text_clip(field.x + 12, field.y + 9, &masked, WHITE(), Font::Body, field.inset(4, 0));
        if !masked.is_empty() {
            let cx = field.x + 12 + text_width(&masked, Font::Body) + 2;
            if cx < field.right() - 4 {
                canvas.fill_rect(Rect::new(cx, field.y + 10, 2, 18), ACCENT());
            }
        }
        let message = if self.lock_message.is_empty() {
            "Press Enter to unlock"
        } else {
            self.lock_message.as_str()
        };
        canvas.draw_text_center(
            panel.x + panel.w / 2,
            panel.y + 106,
            message,
            if self.lock_error { ERROR() } else { MUTED() },
            Font::Body,
            panel,
        );
        canvas.draw_text_center(panel.x + panel.w / 2, panel.y + 136, "Rigel keeps your session locked after resume", FAINT(), Font::Body, panel);
    }
}

// ---------------------------------------------------------------------------
// Settings geometry helpers
// ---------------------------------------------------------------------------

fn settings_body(rect: Rect) -> Rect {
    Rect::new(rect.x, rect.y + 30, rect.w, rect.h - 30)
}

fn settings_tabs(rect: Rect) -> [Rect; 3] {
    let body = settings_body(rect);
    let x = body.x + 14;
    let y = body.y + 8;
    [
        Rect::new(x, y, 116, 30),
        Rect::new(x + 124, y, 116, 30),
        Rect::new(x + 248, y, 116, 30),
    ]
}

fn settings_content(rect: Rect) -> Rect {
    let body = settings_body(rect);
    Rect::new(body.x + 14, body.y + 44, (body.w - 28).max(200), (body.h - 56).max(120))
}

fn settings_panes(rect: Rect) -> (Rect, Rect) {
    settings_panes_from(settings_content(rect))
}

fn settings_panes_from(content: Rect) -> (Rect, Rect) {
    let inner = content;
    let gap = 18;
    let left_w = (((inner.w - gap) * 56) / 100).max(220);
    let left = Rect::new(inner.x, inner.y, left_w, inner.h);
    let right = Rect::new(inner.x + left_w + gap, inner.y, (inner.w - left_w - gap).max(180), inner.h);
    (left, right)
}

fn network_row(left: Rect, idx: usize) -> Rect {
    network_row_from(left, idx)
}

fn network_row_from(left: Rect, idx: usize) -> Rect {
    Rect::new(left.x + 6, left.y + 90 + idx as i32 * 32, left.w - 12, 28)
}

fn toggle_row(right: Rect, idx: usize) -> Rect {
    toggle_row_from(right, idx)
}

fn toggle_row_from(right: Rect, idx: usize) -> Rect {
    Rect::new(right.x + 10, right.y + 84 + idx as i32 * 42, right.w - 20, 36)
}

fn appearance_row(content: Rect, idx: usize) -> Rect {
    let card = settings_panes_from(content).0;
    Rect::new(card.x + 14, card.y + 64 + idx as i32 * 44, (card.w - 28).max(240), 38)
}

fn accent_swatches_rect(content: Rect) -> Rect {
    let row = appearance_row(content, 1);
    Rect::new(row.right() - 252, row.y + 8, 8 * 30, 22)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touchpad_defaults_are_on() {
        let cfg = TouchpadConfig::default();
        assert!(cfg.tap_to_click && cfg.two_finger_scroll && cfg.natural_scroll);
    }

    #[test]
    fn touchpad_config_round_trip_and_toggle() {
        let dir = std::env::temp_dir().join(format!("rigel-laptop-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut cfg = TouchpadConfig::default();
        cfg.toggle(2);
        cfg.save(&dir).unwrap();
        let loaded = TouchpadConfig::load(&dir);
        assert!(loaded.tap_to_click);
        assert!(loaded.two_finger_scroll);
        assert!(!loaded.natural_scroll);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wifi_table_parser_reads_tsv_and_sorts() {
        let text = "WeakAP\t35\twpa2\t0\nRigelTestAP\t80\tpsk\t0\nOpenNet\t60\topen\t1\n";
        let nets = parse_wifi_networks(text);
        assert_eq!(nets.len(), 3);
        assert_eq!(nets[0].ssid, "OpenNet");
        assert!(nets[0].connected);
        assert_eq!(nets[1].ssid, "RigelTestAP");
        assert_eq!(nets[1].signal, 80);
        assert_eq!(nets[2].security, "wpa2");
    }

    #[test]
    fn battery_parser_handles_test_power_layout() {
        let dir = std::env::temp_dir().join(format!("rigel-battery-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("test_battery")).unwrap();
        fs::create_dir_all(dir.join("test_ac")).unwrap();
        fs::write(dir.join("test_battery/type"), "Battery\n").unwrap();
        fs::write(dir.join("test_battery/capacity"), "72\n").unwrap();
        fs::write(dir.join("test_battery/status"), "Discharging\n").unwrap();
        fs::write(dir.join("test_ac/type"), "Mains\n").unwrap();
        fs::write(dir.join("test_ac/online"), "0\n").unwrap();
        fs::create_dir_all(dir.join("test_usb")).unwrap();
        fs::write(dir.join("test_usb/type"), "USB\n").unwrap();
        fs::write(dir.join("test_usb/online"), "1\n").unwrap();
        let bat = read_battery_from(&dir);
        assert!(bat.present);
        assert_eq!(bat.percent, 72);
        assert_eq!(bat.status, "Discharging");
        assert!(!bat.ac_online);
        let _ = fs::remove_dir_all(&dir);
    }

    fn ev(kind: u16, code: u16, value: i32) -> Event {
        Event { kind, code, value }
    }

    fn scroll_up(g: &mut TouchpadGestures, cfg: &TouchpadConfig, x: &mut i32, y: &mut i32) -> Vec<TouchpadOut> {
        let mut out = Vec::new();
        let mut send = |kind, code, value| {
            out.extend(g.handle(&ev(kind, code, value), cfg, x, y, 1280, 800));
        };
        send(3, 0x2f, 0);
        send(3, 0x39, 1);
        send(3, 0x35, 900);
        send(3, 0x36, 1000);
        send(0, 0, 0);
        send(3, 0x2f, 1);
        send(3, 0x39, 2);
        send(3, 0x35, 1100);
        send(3, 0x36, 1000);
        send(1, 0x14a, 1);
        send(0, 0, 0);
        for i in 1..=8 {
            let yy = 1000 - 20 * i;
            send(3, 0x2f, 0);
            send(3, 0x36, yy);
            send(3, 0x2f, 1);
            send(3, 0x36, yy);
            send(0, 0, 0);
        }
        send(3, 0x2f, 0);
        send(3, 0x39, -1);
        send(3, 0x2f, 1);
        send(3, 0x39, -1);
        send(1, 0x14a, 0);
        send(0, 0, 0);
        out
    }

    #[test]
    fn two_finger_scroll_works_on_second_device() {
        let mut g = TouchpadGestures::new();
        let mut x = 642;
        let mut y = 22;
        let cfg = TouchpadConfig::default();
        let first = scroll_up(&mut g, &cfg, &mut x, &mut y);
        assert!(first.iter().filter(|o| matches!(o, TouchpadOut::Scroll(_))).count() == 8);
        assert!(!first.iter().any(|o| matches!(o, TouchpadOut::Tap(_, _))));
        let second = scroll_up(&mut g, &cfg, &mut x, &mut y);
        assert!(second.iter().filter(|o| matches!(o, TouchpadOut::Scroll(_))).count() == 8);
        assert!(!second.iter().any(|o| matches!(o, TouchpadOut::Tap(_, _))));
    }

    #[test]
    fn parse_kv_reads_helper_output() {
        let text = "VOLUME=55\nMUTED=1\n";
        assert_eq!(parse_kv(text, "VOLUME"), Some(55));
        assert_eq!(parse_kv(text, "MUTED"), Some(1));
        assert_eq!(parse_kv(text, "BRIGHTNESS"), None);
    }
}

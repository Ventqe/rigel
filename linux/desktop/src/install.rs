//! Rigel 0.24 "Monochrome" disk installer UI (0.23: Real Display Session) (also used by 0.18/0.19).
//!
//! The installer is drawn by the same software renderer as the rest of the
//! desktop and driven by the same evdev mouse/keyboard input. It talks to
//! `/usr/bin/rigel-install-apply` for the real disk work and watches the
//! helper log, so the UI never blocks. Passwords are piped to the helper on
//! stdin and are never logged or written to a file.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use crate::app::{log_line, version};
use crate::gfx::{Canvas, Font, Rect, char_width, text_width};
use crate::theme::{
    ACCENT, ACCENT_DIM, BACKDROP, DISABLED, ERROR, FAINT, FIELD, HAIRLINE, HAIRLINE_STRONG, HOVER,
    INK, MUTED, PANEL, RADIUS, SURFACE, TEXT, TITLE_BAR, WHITE,
};
use crate::input::key_to_char;

const HELPER: &str = "/usr/bin/rigel-install-apply";
const ROW_KEYS: [&str; 7] = ["check", "partition", "format", "copy", "account", "boot", "finish"];
const ROW_TITLES: [&str; 7] = [
    "Check disk safety",
    "Partition disk",
    "Format root and home",
    "Copy Rigel and apps",
    "Create account and sudo",
    "Install bootloader",
    "Finish and flush",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Disk,
    Confirm,
    Account,
    Encryption,
    Summary,
    Progress,
    Done,
    Error,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Step::Disk => "disk",
            Step::Confirm => "confirm",
            Step::Account => "account",
            Step::Encryption => "encryption",
            Step::Summary => "summary",
            Step::Progress => "progress",
            Step::Done => "done",
            Step::Error => "error",
        }
    }

    fn number(self) -> &'static str {
        match self {
            Step::Disk => "STEP 1 OF 5",
            Step::Confirm => "STEP 1 OF 5",
            Step::Account => "STEP 2 OF 5",
            Step::Encryption => "STEP 3 OF 5",
            Step::Summary => "STEP 4 OF 5",
            Step::Progress => "STEP 5 OF 5",
            Step::Done => "INSTALLED",
            Step::Error => "STOPPED",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Step::Disk => "Choose the disk for Rigel",
            Step::Confirm => "Erase the whole disk?",
            Step::Account => "Create your account",
            Step::Encryption => "Protect your home folder",
            Step::Summary => "Ready to install",
            Step::Progress => "Installing Rigel",
            Step::Done => "Rigel is installed",
            Step::Error => "Install could not finish",
        }
    }

    fn dot(self) -> usize {
        match self {
            Step::Disk | Step::Confirm => 0,
            Step::Account => 1,
            Step::Encryption => 2,
            Step::Summary => 3,
            Step::Progress | Step::Done | Step::Error => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowStatus {
    Pending,
    Running,
    Ok,
    Failed,
}

impl RowStatus {
    fn label(self) -> &'static str {
        match self {
            RowStatus::Pending => "pending",
            RowStatus::Running => "running",
            RowStatus::Ok => "ok",
            RowStatus::Failed => "failed",
        }
    }

    fn color(self) -> u32 {
        match self {
            RowStatus::Pending => MUTED(),
            RowStatus::Running => ACCENT(),
            RowStatus::Ok => TEXT(),
            RowStatus::Failed => ERROR(),
        }
    }
}

#[derive(Clone, Debug)]
struct ResultRow {
    key: &'static str,
    status: RowStatus,
    detail: String,
}

#[derive(Clone, Debug)]
struct DiskInfo {
    dev: String,
    model: String,
    size_human: String,
}

impl DiskInfo {
    fn basename(&self) -> &str {
        self.dev.rsplit('/').next().unwrap_or(&self.dev)
    }
}

#[derive(Clone, Debug)]
struct Account {
    full_name: String,
    username: String,
    hostname: String,
    password: String,
    confirm: String,
}

impl Account {
    fn new() -> Self {
        Self {
            full_name: String::new(),
            username: String::new(),
            hostname: "rigel".into(),
            password: String::new(),
            confirm: String::new(),
        }
    }

    fn field(&self, idx: usize) -> &str {
        match idx {
            0 => &self.full_name,
            1 => &self.username,
            2 => &self.hostname,
            3 => &self.password,
            _ => &self.confirm,
        }
    }

    fn field_mut(&mut self, idx: usize) -> &mut String {
        match idx {
            0 => &mut self.full_name,
            1 => &mut self.username,
            2 => &mut self.hostname,
            3 => &mut self.password,
            _ => &mut self.confirm,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Disk(usize),
    Continue,
    Back,
    Retry,
    Field(usize),
    Toggle,
    Install,
    Close,
    Noop,
}

pub struct Installer {
    pub open: bool,
    step: Step,
    home: PathBuf,
    reopen_path: PathBuf,
    pub just_reopened: bool,
    disks: Vec<DiskInfo>,
    disk_selected: usize,
    disk_error: Option<String>,
    confirm_text: String,
    confirm_error: Option<String>,
    account: Account,
    acct_focus: usize,
    account_error: Option<String>,
    encrypt_home: bool,
    enc_focus: usize,
    summary_focus: usize,
    rows: Vec<ResultRow>,
    install_log: PathBuf,
    install_busy: bool,
    install_child: Option<Child>,
    install_done_code: Option<i32>,
    install_exited: bool,
    install_error: Option<String>,
    install_progress: Option<u32>,
    hit_rects: Vec<(Rect, Hit)>,
    last_log: usize,
}

impl Installer {
    pub fn new(home: &Path) -> Self {
        let cfg = home.join(".config/rigel");
        Self {
            open: false,
            step: Step::Disk,
            home: home.to_path_buf(),
            reopen_path: cfg.join("install-open"),
            just_reopened: false,
            disks: Vec::new(),
            disk_selected: 0,
            disk_error: None,
            confirm_text: String::new(),
            confirm_error: None,
            account: Account::new(),
            acct_focus: 0,
            account_error: None,
            encrypt_home: true,
            enc_focus: 2,
            summary_focus: 1,
            rows: Self::new_rows(),
            install_log: PathBuf::from("/tmp/rigel-install.log"),
            install_busy: false,
            install_child: None,
            install_done_code: None,
            install_exited: false,
            install_error: None,
            install_progress: None,
            hit_rects: Vec::new(),
            last_log: 0,
        }
    }

    fn new_rows() -> Vec<ResultRow> {
        ROW_KEYS
            .iter()
            .map(|key| ResultRow {
                key,
                status: RowStatus::Pending,
                detail: "waiting...".into(),
            })
            .collect()
    }

    fn supported() -> bool {
        version() == "0.18" || version() == "0.19" || version() == "0.20" || version() == "0.21" || version() == "0.22" || version() == "0.23" || version() == "0.24"
    }

    fn set_step(&mut self, step: Step) {
        self.step = step;
        log_line(&format!("Rigel Install: step={}", step.name()));
    }

    pub fn open_fresh(&mut self) {
        let was_open = self.open;
        self.open = true;
        self.step = Step::Disk;
        self.disks.clear();
        self.disk_selected = 0;
        self.disk_error = None;
        self.confirm_text.clear();
        self.confirm_error = None;
        self.account = Account::new();
        self.acct_focus = 0;
        self.account_error = None;
        self.encrypt_home = true;
        self.enc_focus = 2;
        self.summary_focus = 1;
        self.rows = Self::new_rows();
        self.install_busy = false;
        self.install_child = None;
        self.install_done_code = None;
        self.install_exited = false;
        self.install_error = None;
        self.install_progress = None;
        self.last_log = 0;
        if was_open {
            log_line("Rigel Install: reopened");
        } else {
            log_line("Rigel Install: opened");
        }
        log_line("Rigel Install: step=disk");
        self.refresh_disks();
    }

    fn refresh_disks(&mut self) {
        self.disks.clear();
        self.disk_error = None;
        self.disk_selected = 0;
        let output = match Command::new(HELPER).arg("--list-disks").output() {
            Ok(out) => out,
            Err(err) => {
                self.disk_error = Some(format!(
                    "Could not start the disk helper {HELPER}: {err}"
                ));
                return;
            }
        };
        if !output.status.success() {
            let err = String::from_utf8_lossy(&output.stderr).trim().to_string();
            self.disk_error = Some(if err.is_empty() {
                "Could not list disks. Press Retry or attach a disk.".into()
            } else {
                err
            });
            return;
        }
        let text = String::from_utf8_lossy(&output.stdout);
        for line in text.lines() {
            let parts: Vec<&str> = line.trim().split('|').collect();
            if parts.len() >= 5 && parts[0] == "DISK" {
                self.disks.push(DiskInfo {
                    dev: parts[1].trim().to_string(),
                    model: parts[2].trim().to_string(),
                    size_human: parts[4].trim().to_string(),
                });
            }
        }
        if self.disks.is_empty() {
            self.disk_error = Some(
                "No installable disk was found. Attach a disk of at least 12 GB (not the live media), then press Retry."
                    .into(),
            );
        }
    }

    fn selected_disk(&self) -> Option<&DiskInfo> {
        self.disks.get(self.disk_selected)
    }

    fn boot_mode() -> bool {
        Path::new("/sys/firmware/efi").is_dir()
    }

    fn boot_mode_text() -> &'static str {
        if Self::boot_mode() {
            "UEFI: GRUB with an EFI system partition"
        } else {
            "BIOS: GRUB with a BIOS boot partition"
        }
    }

    fn enter_confirm(&mut self) {
        if self.disks.is_empty() {
            self.refresh_disks();
            return;
        }
        self.confirm_text.clear();
        self.confirm_error = None;
        self.set_step(Step::Confirm);
    }

    fn check_confirm(&mut self) {
        let Some(disk) = self.selected_disk() else {
            self.set_step(Step::Disk);
            return;
        };
        let want = disk.basename().to_string();
        if self.confirm_text == want {
            self.confirm_error = None;
            self.account = Account::new();
            self.acct_focus = 0;
            self.account_error = None;
            self.set_step(Step::Account);
        } else {
            self.confirm_error = Some(format!(
                "Type {want} exactly to confirm. The whole disk will be erased."
            ));
        }
    }

    fn validate_account(&mut self) -> bool {
        let full = self.account.full_name.trim();
        let user = self.account.username.trim();
        let host = self.account.hostname.trim();
        let err = if full.is_empty() {
            Some("Enter your full name.")
        } else if full.chars().count() > 64 || full.chars().any(|c| c.is_control()) {
            Some("Full name must be 1 to 64 plain characters.")
        } else if user.is_empty() {
            Some("Enter a username (lowercase letters, digits, - or _).")
        } else if !Self::valid_username(user) {
            Some("Username must start with a lowercase letter or _, use only a-z, 0-9, - or _, and not be root.")
        } else if host.is_empty() || !Self::valid_hostname(host) {
            Some("Hostname must be 1 to 63 letters, digits or hyphens, and cannot start or end with a hyphen.")
        } else if self.account.password.chars().count() < 8 {
            Some("Password must be at least 8 characters.")
        } else if self.account.password != self.account.confirm {
            Some("The two passwords do not match.")
        } else {
            None
        };
        match err {
            Some(msg) => {
                self.account_error = Some(msg.into());
                false
            }
            None => {
                self.account_error = None;
                self.enc_focus = 2;
                self.set_step(Step::Encryption);
                true
            }
        }
    }

    fn valid_username(user: &str) -> bool {
        if user == "root" || user.is_empty() || user.len() > 32 {
            return false;
        }
        let mut chars = user.chars();
        let first = chars.next().unwrap_or(' ');
        if !(first.is_ascii_lowercase() || first == '_') {
            return false;
        }
        user.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    }

    fn valid_hostname(host: &str) -> bool {
        if host.is_empty() || host.len() > 63 {
            return false;
        }
        let bytes = host.as_bytes();
        if bytes[0] == b'-' || bytes[bytes.len() - 1] == b'-' {
            return false;
        }
        host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    }

    fn start_install(&mut self) {
        let Some(disk) = self.selected_disk().cloned() else {
            self.install_error = Some("No disk is selected.".into());
            self.step = Step::Error;
            return;
        };
        if self.account.password.is_empty() {
            self.account_error = Some("Password is missing. Go Back and enter it again.".into());
            self.set_step(Step::Account);
            return;
        }
        // Let the root helper create the log itself. /tmp is sticky with
        // fs.protected_regular=2, so a file pre-created by this user would
        // stop the helper from truncating it.
        let _ = fs::remove_file(&self.install_log);
        self.rows = Self::new_rows();
        self.install_error = None;
        self.install_done_code = None;
        self.install_exited = false;
        self.install_progress = None;
        self.last_log = 0;
        self.install_busy = true;
        self.set_step(Step::Progress);
        log_line(&format!(
            "Rigel Install: started disk={} user={} encrypt_home={}",
            disk.dev,
            self.account.username.trim(),
            if self.encrypt_home { "on" } else { "off" }
        ));
        let mut cmd = Command::new("sudo");
        cmd.args([
            "-n",
            HELPER,
            "--start",
            "--disk",
            &disk.dev,
            "--full-name",
            self.account.full_name.trim(),
            "--username",
            self.account.username.trim(),
            "--hostname",
            self.account.hostname.trim(),
            "--encrypt-home",
            if self.encrypt_home { "on" } else { "off" },
            "--password-stdin",
            "--log",
            "/tmp/rigel-install.log",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .stdin(Stdio::piped());
        match cmd.spawn() {
            Ok(mut child) => {
                if let Some(mut stdin) = child.stdin.take() {
                    let mut line = self.account.password.clone();
                    line.push('\n');
                    let _ = stdin.write_all(line.as_bytes());
                    let _ = stdin.flush();
                    drop(stdin);
                }
                self.account.password.clear();
                self.account.confirm.clear();
                self.install_child = Some(child);
            }
            Err(err) => {
                self.install_busy = false;
                self.install_error = Some(format!("Could not start the installer helper: {err}"));
                log_line("Rigel Install: failed");
                self.set_step(Step::Error);
            }
        }
    }

    fn read_log(&self) -> String {
        fs::read_to_string(&self.install_log).unwrap_or_default()
    }

    fn poll_install(&mut self) -> bool {
        if !self.install_busy && self.install_child.is_none() {
            return false;
        }
        let mut changed = false;
        let text = self.read_log();
        let bytes = text.len();
        if bytes != self.last_log {
            self.last_log = bytes;
            changed = true;
        }
        let mut log_done: Option<i32> = self.install_done_code;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("STEP|") {
                let mut parts = rest.splitn(4, '|');
                let key = parts.next().unwrap_or("").trim();
                let state = parts.next().unwrap_or("").trim();
                let detail = parts.next().unwrap_or("").trim();
                let status = match state {
                    "pending" => RowStatus::Pending,
                    "running" => RowStatus::Running,
                    "ok" => RowStatus::Ok,
                    "failed" => RowStatus::Failed,
                    _ => continue,
                };
                if let Some(row) = self.rows.iter_mut().find(|r| r.key == key) {
                    let new_detail = if detail.is_empty() {
                        match status {
                            RowStatus::Pending => "waiting...".to_string(),
                            RowStatus::Running => "working...".to_string(),
                            RowStatus::Ok => "done".to_string(),
                            RowStatus::Failed => "failed".to_string(),
                        }
                    } else {
                        detail.to_string()
                    };
                    if row.status != status || row.detail != new_detail {
                        row.status = status;
                        row.detail = new_detail;
                        changed = true;
                    }
                }
            } else if let Some(rest) = line.strip_prefix("PROGRESS|") {
                let mut parts = rest.splitn(2, '|');
                if let Ok(value) = parts.next().unwrap_or("").trim().parse::<u32>() {
                    let value = value.min(100);
                    if self.install_progress != Some(value) {
                        self.install_progress = Some(value);
                        changed = true;
                    }
                }
            } else if let Some(rest) = line.strip_prefix("DONE|") {
                let code = rest.trim().parse::<i32>().unwrap_or(1);
                log_done = Some(code);
            }
        }
        self.install_done_code = log_done;
        let mut exited = self.install_exited;
        if let Some(child) = self.install_child.as_mut() {
            match child.try_wait() {
                Ok(Some(status)) => {
                    exited = true;
                    self.install_exited = true;
                    if log_done.is_none() {
                        self.install_done_code = Some(status.code().unwrap_or(1));
                    }
                }
                Ok(None) => {}
                Err(_) => {
                    exited = true;
                    self.install_exited = true;
                    if log_done.is_none() {
                        self.install_done_code = Some(1);
                    }
                }
            }
        }
        let _ = exited;
        if self.install_done_code == Some(0) && self.install_exited {
            self.install_busy = false;
            self.install_child = None;
            log_line("Rigel Install: done");
            self.set_step(Step::Done);
            changed = true;
        } else if let Some(code) = self.install_done_code {
            if code != 0 && (self.install_exited || self.install_done_code.is_some()) {
                // The helper writes DONE|1 just before exiting; wait for exit
                // when the child is still running so the target is fully
                // rolled back before the UI says stopped.
                if self.install_exited || self.install_child.is_none() {
                    self.install_busy = false;
                    self.install_child = None;
                    let failed = self
                        .rows
                        .iter()
                        .find(|r| r.status == RowStatus::Failed)
                        .map(|r| format!("{}: {}", r.key, r.detail));
                    let msg = failed.unwrap_or_else(|| {
                        format!("The installer helper stopped with exit code {code}. No changes were kept.")
                    });
                    self.install_error = Some(msg);
                    log_line("Rigel Install: failed");
                    self.set_step(Step::Error);
                    changed = true;
                }
            }
        }
        changed
    }

    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        if self.reopen_path.exists() {
            let _ = fs::remove_file(&self.reopen_path);
            if Self::supported() && !self.install_busy {
                self.open_fresh();
                self.just_reopened = true;
                changed = true;
            } else if self.install_busy {
                log_line("Rigel Install: busy; reopen ignored");
            }
        }
        if self.install_busy || self.install_child.is_some() {
            if self.poll_install() {
                changed = true;
            }
        }
        changed
    }

    pub fn close(&mut self) {
        if self.install_busy {
            return;
        }
        self.open = false;
        self.install_child = None;
        log_line("Rigel Install: closed");
    }

    // -----------------------------------------------------------------------
    // Input
    // -----------------------------------------------------------------------

    pub fn handle_key(&mut self, code: u16, shift: bool, value: i32) {
        if !self.open || value != 1 {
            return;
        }
        // Escape closes only on setup screens, not while the disk is changing.
        if code == 1 {
            if matches!(
                self.step,
                Step::Disk | Step::Confirm | Step::Account | Step::Encryption | Step::Summary
            ) || matches!(self.step, Step::Done | Step::Error)
            {
                self.close();
            }
            return;
        }
        match self.step {
            Step::Disk => match code {
                103 => {
                    if !self.disks.is_empty() {
                        let n = self.disks.len();
                        self.disk_selected = (self.disk_selected + n - 1) % n;
                    }
                }
                108 => {
                    if !self.disks.is_empty() {
                        self.disk_selected = (self.disk_selected + 1) % self.disks.len();
                    }
                }
                28 => self.enter_confirm(),
                _ => {}
            },
            Step::Confirm => match code {
                14 => {
                    self.confirm_text.pop();
                    self.confirm_error = None;
                }
                28 => self.check_confirm(),
                105 if self.confirm_text.is_empty() => {
                    self.set_step(Step::Disk);
                }
                57 => self.confirm_text.push(' '),
                _ => {
                    if let Some(ch) = key_to_char(code, shift) {
                        if ch.is_ascii_graphic() && self.confirm_text.len() < 64 {
                            self.confirm_text.push(ch);
                            self.confirm_error = None;
                        }
                    }
                }
            },
            Step::Account => match code {
                15 => {
                    if shift {
                        self.acct_focus = (self.acct_focus + 6) % 7;
                    } else {
                        self.acct_focus = (self.acct_focus + 1) % 7;
                    }
                    self.account_error = None;
                }
                108 => {
                    self.acct_focus = (self.acct_focus + 1) % 7;
                    self.account_error = None;
                }
                103 => {
                    self.acct_focus = (self.acct_focus + 6) % 7;
                    self.account_error = None;
                }
                28 => {
                    match self.acct_focus {
                        0..=3 => self.acct_focus += 1,
                        4 => {
                            self.validate_account();
                        }
                        5 => {
                            self.set_step(Step::Confirm);
                        }
                        _ => {
                            self.validate_account();
                        }
                    }
                    self.account_error = self.account_error.take();
                }
                14 => {
                    if self.acct_focus < 5 {
                        self.account.field_mut(self.acct_focus).pop();
                        self.account_error = None;
                    }
                }
                _ => {
                    if self.acct_focus < 5 {
                        if let Some(ch) = key_to_char(code, shift) {
                            if ch.is_ascii_graphic() || ch == ' ' {
                                let max = if self.acct_focus >= 3 { 128 } else { 64 };
                                let field = self.account.field_mut(self.acct_focus);
                                if field.chars().count() < max {
                                    field.push(ch);
                                    self.account_error = None;
                                }
                            }
                        }
                    }
                }
            },
            Step::Encryption => match code {
                57 => self.encrypt_home = !self.encrypt_home,
                105 | 103 => self.enc_focus = (self.enc_focus + 2) % 3,
                106 | 108 => self.enc_focus = (self.enc_focus + 1) % 3,
                15 => {
                    if shift {
                        self.enc_focus = (self.enc_focus + 2) % 3;
                    } else {
                        self.enc_focus = (self.enc_focus + 1) % 3;
                    }
                }
                28 => match self.enc_focus {
                    0 => self.encrypt_home = !self.encrypt_home,
                    1 => {
                        self.acct_focus = 4;
                        self.set_step(Step::Account);
                    }
                    _ => {
                        self.summary_focus = 1;
                        self.set_step(Step::Summary);
                    }
                },
                _ => {}
            },
            Step::Summary => match code {
                105 | 103 => self.summary_focus = 0,
                106 | 108 => self.summary_focus = 1,
                15 => {
                    self.summary_focus = if shift { 0 } else { 1 };
                }
                28 => {
                    if self.summary_focus == 0 {
                        self.enc_focus = 2;
                        self.set_step(Step::Encryption);
                    } else {
                        self.start_install();
                    }
                }
                _ => {}
            },
            Step::Progress => {}
            Step::Done | Step::Error => {
                if code == 28 || code == 57 {
                    self.close();
                }
            }
        }
    }

    pub fn click(&mut self, x: i32, y: i32) {
        if !self.open {
            return;
        }
        let hit = self
            .hit_rects
            .iter()
            .rev()
            .find(|(rect, _)| rect.contains(x, y))
            .map(|(_, hit)| *hit);
        let Some(hit) = hit else { return };
        match hit {
            Hit::Disk(idx) => {
                if idx < self.disks.len() {
                    self.disk_selected = idx;
                }
            }
            Hit::Continue => match self.step {
                Step::Disk => self.enter_confirm(),
                Step::Confirm => self.check_confirm(),
                Step::Account => {
                    self.validate_account();
                }
                Step::Encryption => {
                    self.summary_focus = 1;
                    self.set_step(Step::Summary);
                }
                _ => {}
            },
            Hit::Back => match self.step {
                Step::Confirm => self.set_step(Step::Disk),
                Step::Account => {
                    self.acct_focus = 0;
                    self.set_step(Step::Confirm);
                }
                Step::Encryption => {
                    self.acct_focus = 4;
                    self.set_step(Step::Account);
                }
                Step::Summary => {
                    self.enc_focus = 2;
                    self.set_step(Step::Encryption);
                }
                _ => {}
            },
            Hit::Retry => self.refresh_disks(),
            Hit::Field(idx) => {
                if self.step == Step::Account && idx < 5 {
                    self.acct_focus = idx;
                    self.account_error = None;
                }
            }
            Hit::Toggle => {
                if self.step == Step::Encryption {
                    self.encrypt_home = !self.encrypt_home;
                    self.enc_focus = 0;
                }
            }
            Hit::Install => {
                if self.step == Step::Summary {
                    self.summary_focus = 1;
                    self.start_install();
                }
            }
            Hit::Close => self.close(),
            Hit::Noop => {}
        }
    }

    // -----------------------------------------------------------------------
    // Preview for documentation/tests without real hardware
    // -----------------------------------------------------------------------

    pub fn preview(&mut self, name: &str) {
        self.open = true;
        self.disks = vec![DiskInfo {
            dev: "/dev/vda".into(),
            model: "QEMU HARDDISK".into(),
            size_human: "24.0G".into(),
        }];
        self.disk_selected = 0;
        self.disk_error = None;
        self.confirm_text = "vda".into();
        self.confirm_error = None;
        self.account = Account {
            full_name: "Rigel Tester".into(),
            username: "rigeluser".into(),
            hostname: "rigel".into(),
            password: "rigeltest19".into(),
            confirm: "rigeltest19".into(),
        };
        self.acct_focus = 4;
        self.account_error = None;
        self.encrypt_home = true;
        self.enc_focus = 2;
        self.summary_focus = 1;
        self.rows = Self::new_rows();
        self.install_busy = false;
        self.install_error = None;
        self.install_progress = None;
        self.step = match name {
            "confirm" => Step::Confirm,
            "account" => Step::Account,
            "encryption" => Step::Encryption,
            "summary" => Step::Summary,
            "progress" | "installing" => {
                for (idx, row) in self.rows.iter_mut().enumerate() {
                    row.status = match idx {
                        0..=2 => RowStatus::Ok,
                        3 => RowStatus::Running,
                        _ => RowStatus::Pending,
                    };
                    row.detail = match idx {
                        0 => "Disk /dev/vda passed all safety checks".into(),
                        1 => "Created GPT partitions for UEFI install".into(),
                        2 => "Root ext4 and LUKS2 encrypted home ready".into(),
                        3 => "Copying Rigel and installed apps...".into(),
                        _ => "waiting...".into(),
                    };
                }
                self.install_busy = true;
                self.install_progress = Some(52);
                Step::Progress
            }
            "done" => {
                for row in &mut self.rows {
                    row.status = RowStatus::Ok;
                    row.detail = "done".into();
                }
                self.install_progress = Some(100);
                Step::Done
            }
            "error" => {
                for (idx, row) in self.rows.iter_mut().enumerate() {
                    row.status = if idx < 5 { RowStatus::Ok } else { RowStatus::Failed };
                    row.detail = if idx == 5 {
                        "GRUB install failed: disk write error".into()
                    } else if idx < 5 {
                        "done".into()
                    } else {
                        "not run; target rolled back".into()
                    };
                }
                self.install_error = Some("The installer stopped. The disk was rolled back.".into());
                Step::Error
            }
            _ => Step::Disk,
        };
    }

    // -----------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------

    fn panel_rect(&self, width: i32, height: i32) -> Rect {
        let ww = (width - 100).clamp(680, 980).min((width - 24).max(320));
        let wh = (height - 60).clamp(560, 680).min((height - 24).max(360));
        Rect::new((width - ww) / 2, (height - wh) / 2, ww, wh)
    }

    fn button(
        canvas: &mut Canvas,
        rect: Rect,
        label: &str,
        focused: bool,
        enabled: bool,
        clip: Rect,
    ) {
        let (bg, border, fg) = if !enabled {
            (SURFACE(), HAIRLINE(), DISABLED())
        } else if focused {
            (ACCENT(), ACCENT(), INK())
        } else {
            (PANEL(), HAIRLINE(), TEXT())
        };
        let r = RADIUS().clamp(0, 12);
        canvas.fill_round_rect(rect, r, bg);
        canvas.stroke_round_rect(rect, r, border);
        canvas.draw_text_center(
            rect.x + rect.w / 2,
            rect.y + (rect.h - 18) / 2,
            label,
            fg,
            Font::Body,
            clip,
        );
    }

    fn wrap(text: &str, max_width: i32, font: Font) -> Vec<String> {
        let mut lines = Vec::new();
        let mut current = String::new();
        for word in text.split_whitespace() {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            if text_width(&candidate, font) <= max_width || current.is_empty() {
                current = candidate;
            } else {
                lines.push(std::mem::take(&mut current));
                current = word.to_string();
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
        lines
    }

    fn paragraph(canvas: &mut Canvas, x: i32, y: i32, width: i32, text: &str, color: u32, clip: Rect) -> i32 {
        let mut cy = y;
        for line in Self::wrap(text, width, Font::Body) {
            canvas.draw_text_clip(x, cy, &line, color, Font::Body, clip);
            cy += 24;
        }
        cy
    }

    fn add_button(
        canvas: &mut Canvas,
        clip: Rect,
        hits: &mut Vec<(Rect, Hit)>,
        rect: Rect,
        label: &str,
        hit: Hit,
        focused: bool,
        enabled: bool,
    ) {
        Self::button(canvas, rect, label, focused, enabled, clip);
        hits.push((rect, hit));
    }

    fn draw_field(
        canvas: &mut Canvas,
        clip: Rect,
        hits: &mut Vec<(Rect, Hit)>,
        rect: Rect,
        value: &str,
        masked: bool,
        focused: bool,
        hit: Hit,
    ) {
        let fr = (RADIUS() - 3).clamp(0, 8);
        canvas.fill_round_rect(rect, fr, FIELD());
        canvas.stroke_round_rect(rect, fr, if focused { ACCENT() } else { HAIRLINE() });
        let shown: String = if masked {
            "*".repeat(value.chars().count())
        } else {
            value.to_string()
        };
        let text_clip = Rect::new(rect.x + 12, rect.y, rect.w - 20, rect.h);
        canvas.draw_text_clip(
            rect.x + 12,
            rect.y + (rect.h - 18) / 2,
            if shown.is_empty() && !focused { " " } else { &shown },
            TEXT(),
            Font::Body,
            text_clip,
        );
        if focused {
            let cw = char_width(Font::Body);
            let cursor_x = rect.x + 12 + shown.chars().count() as i32 * cw;
            if cursor_x < rect.right() - 12 {
                canvas.fill_rect_clip(
                    Rect::new(cursor_x + 1, rect.y + (rect.h - 18) / 2, 2, 18),
                    clip,
                    ACCENT(),
                );
            }
        }
        hits.push((rect, hit));
    }

    fn footer_rect(panel: Rect, slot: i32, _width: i32) -> Rect {
        // Fixed-width footer buttons, slot 0 is rightmost. Every button is the
        // same 152x38 rectangle so the row reads as one grid and never overlaps.
        const FOOTER_W: i32 = 152;
        const FOOTER_H: i32 = 38;
        const GAP: i32 = 12;
        let right = panel.right() - 40 - slot * (FOOTER_W + GAP);
        Rect::new(right - FOOTER_W, panel.bottom() - 68, FOOTER_W, FOOTER_H)
    }

    pub fn draw(&mut self, canvas: &mut Canvas) {
        if !self.open {
            return;
        }
        let mut hits: Vec<(Rect, Hit)> = Vec::new();
        let width = canvas.width as i32;
        let height = canvas.height as i32;
        // Dim backdrop with a soft shadow under the rounded installer card.
        canvas.fill_rect_alpha(Rect::new(0, 0, width, height), BACKDROP(), 190);
        let panel = self.panel_rect(width, height);
        let clip = panel.inset(1, 1);
        let r = RADIUS().clamp(0, 16);
        canvas.fill_round_rect(Rect::new(panel.x + 2, panel.y + 5, panel.w, panel.h), r, BACKDROP());
        canvas.fill_round_rect(panel, r, SURFACE());
        canvas.stroke_round_rect(panel, r, HAIRLINE_STRONG());

        // Header: gradient title slab, mark, name and step words.
        let header_h = 52;
        let gradient_top = TITLE_BAR();
        let gradient_bottom = crate::theme::blend(TITLE_BAR(), SURFACE(), 120);
        canvas.fill_round_rect_gradient(Rect::new(panel.x + 1, panel.y + 1, panel.w - 2, header_h - 1), (r - 1).clamp(0, 15), gradient_top, gradient_bottom);
        canvas.fill_rect(Rect::new(panel.x, panel.y + header_h, panel.w, 1), HAIRLINE());
        canvas.draw_mark(panel.x + 28, panel.y + 26, 13.0, 255);
        canvas.draw_text_clip(panel.x + 52, panel.y + 14, "Rigel Install", TEXT(), Font::Title, clip);
        canvas.draw_text_right(panel.right() - 40, panel.y + 17, self.step.number(), MUTED(), Font::Body, clip);

        // Page title on the left, quiet square progress segments on the right.
        canvas.draw_text_clip(panel.x + 40, panel.y + 72, self.step.title(), TEXT(), Font::Heading, clip);
        let seg_w = 24;
        let seg_gap = 4;
        let total_w = 5 * seg_w + 4 * seg_gap;
        let seg_x = panel.right() - 40 - total_w;
        let seg_y = panel.y + 84;
        for i in 0..5 {
            let color = if i <= self.step.dot() as i32 { ACCENT() } else { HAIRLINE() };
            canvas.fill_round_rect(Rect::new(seg_x + i * (seg_w + seg_gap), seg_y, seg_w, 3), if color == ACCENT() { 1 } else { 0 }, color);
        }

        let x = panel.x + 40;
        let y = panel.y + 122;
        let w = panel.w - 80;
        let bottom = panel.bottom() - 86;
        match self.step {
            Step::Disk => self.draw_disk(canvas, clip, &mut hits, panel, x, y, w, bottom),
            Step::Confirm => self.draw_confirm(canvas, clip, &mut hits, panel, x, y, w),
            Step::Account => self.draw_account(canvas, clip, &mut hits, panel, x, y, w),
            Step::Encryption => self.draw_encryption(canvas, clip, &mut hits, panel, x, y, w),
            Step::Summary => self.draw_summary(canvas, clip, &mut hits, panel, x, y, w),
            Step::Progress | Step::Done | Step::Error => {
                self.draw_progress(canvas, clip, &mut hits, panel, x, y, w, bottom)
            }
        }

        let hint = match self.step {
            Step::Disk => "Up/Down: pick a disk    Enter: continue    Esc: close",
            Step::Confirm => "Type the disk name to confirm. Backspace edits. Enter: continue",
            Step::Account => "Tab/Down: next field    Enter: next or continue    Backspace: delete",
            Step::Encryption => "Space: turn encrypted home on/off    Enter: continue",
            Step::Summary => "Left/Right: choose    Enter: start or go back",
            Step::Progress => "Installing. Keys are paused until the helper finishes.",
            Step::Done => "Remove the live medium, then reboot. Enter: close",
            Step::Error => "The target was rolled back. Enter: close",
        };
        canvas.draw_text_clip(panel.x + 40, panel.bottom() - 22, hint, FAINT(), Font::Body, clip);
        self.hit_rects = hits;
    }

    fn draw_disk(
        &mut self,
        canvas: &mut Canvas,
        clip: Rect,
        hits: &mut Vec<(Rect, Hit)>,
        panel: Rect,
        x: i32,
        y: i32,
        w: i32,
        bottom: i32,
    ) {
        let _ = bottom;
        let warn_h = 104;
        let warn = Rect::new(x, y, w.min(860), warn_h);
        let wr = RADIUS().clamp(0, 14);
        canvas.fill_round_rect(warn, wr, PANEL());
        canvas.stroke_round_rect(warn, wr, ERROR());
        canvas.fill_round_rect(Rect::new(warn.x + 1, warn.y + 10, 4, warn.h - 20), 2, ERROR());
        canvas.draw_text_clip(warn.x + 20, warn.y + 14, "Whole disk will be erased", WHITE(), Font::Title, clip);
        Self::paragraph(
            canvas,
            warn.x + 20,
            warn.y + 46,
            warn.w - 40,
            "Rigel installs on one whole disk. Every partition and file on the disk you choose is destroyed. The live USB or CD is never shown here.",
            TEXT(),
            clip,
        );
        let mut ly = warn.bottom() + 24;
        if let Some(err) = &self.disk_error {
            let box_rect = Rect::new(x, ly, w.min(860), 78);
            let br = RADIUS().clamp(0, 14);
            canvas.fill_round_rect(box_rect, br, PANEL());
            canvas.stroke_round_rect(box_rect, br, ERROR());
            Self::paragraph(canvas, box_rect.x + 20, box_rect.y + 14, box_rect.w - 40, err, TEXT(), clip);
        } else {
            canvas.draw_text_clip(x, ly, "Available disks", MUTED(), Font::Body, clip);
            ly += 28;
            let row_h = 72;
            for (idx, disk) in self.disks.iter().enumerate() {
                let rect = Rect::new(x, ly + idx as i32 * (row_h + 8), w.min(860), row_h);
                let selected = idx == self.disk_selected;
                let rr = RADIUS().clamp(0, 14);
                canvas.fill_round_rect_clip(rect, clip, rr, if selected { ACCENT_DIM() } else { PANEL() });
                canvas.stroke_round_rect(rect, rr, if selected { ACCENT() } else { HAIRLINE() });
                let radio = Rect::new(rect.x + 20, rect.y + (row_h - 20) / 2, 20, 20);
                canvas.fill_round_rect(radio, 10, FIELD());
                canvas.stroke_round_rect(radio, 10, if selected { ACCENT() } else { HAIRLINE_STRONG() });
                if selected {
                    canvas.fill_round_rect(radio.inset(6, 6), 4, ACCENT());
                }
                canvas.draw_text_clip(
                    rect.x + 56,
                    rect.y + 12,
                    &format!("{}  ({})", disk.model, disk.dev),
                    if selected { WHITE() } else { TEXT() },
                    Font::Title,
                    clip,
                );
                canvas.draw_text_clip(
                    rect.x + 56,
                    rect.y + 42,
                    &format!("Size: {}   -   whole disk, all data erased", disk.size_human),
                    MUTED(),
                    Font::Body,
                    clip,
                );
                hits.push((rect, Hit::Disk(idx)));
            }
        }
        let close_rect = Self::footer_rect(panel, 2, 120);
        Self::add_button(canvas, clip, hits, close_rect, "Close", Hit::Close, false, true);
        if self.disk_error.is_some() {
            let retry_rect = Self::footer_rect(panel, 1, 130);
            Self::add_button(canvas, clip, hits, retry_rect, "Retry", Hit::Retry, true, true);
        }
        let cont_rect = Self::footer_rect(panel, 0, 170);
        Self::add_button(
            canvas,
            clip,
            hits,
            cont_rect,
            "Continue  >",
            Hit::Continue,
            true,
            !self.disks.is_empty(),
        );
    }

    fn draw_confirm(
        &mut self,
        canvas: &mut Canvas,
        clip: Rect,
        hits: &mut Vec<(Rect, Hit)>,
        panel: Rect,
        x: i32,
        y: i32,
        w: i32,
    ) {
        let Some(disk) = self.selected_disk().cloned() else {
            return;
        };
        let want = disk.basename().to_string();
        let mut ty = Self::paragraph(
            canvas,
            x,
            y,
            w,
            &format!(
                "You chose {} - {} ({}). This erases the whole disk, including every partition and file on it. This cannot be undone.",
                disk.dev, disk.model, disk.size_human
            ),
            TEXT(),
            clip,
        );
        ty += 16;
        ty = Self::paragraph(
            canvas,
            x,
            ty,
            w,
            &format!("Type {want} in the box below to confirm that you want to erase this disk."),
            WHITE(),
            clip,
        );
        ty += 24;
        canvas.draw_text_clip(x, ty, "Disk confirmation", MUTED(), Font::Body, clip);
        ty += 26;
        let field = Rect::new(x, ty, w.min(520), 44);
        Self::draw_field(canvas, clip, hits, field, &self.confirm_text, false, true, Hit::Noop);
        if let Some(err) = &self.confirm_error {
            Self::paragraph(canvas, x, field.bottom() + 14, w, err, ERROR(), clip);
        }
        let back_rect = Self::footer_rect(panel, 1, 120);
        Self::add_button(canvas, clip, hits, back_rect, "Back", Hit::Back, false, true);
        let cont_rect = Self::footer_rect(panel, 0, 170);
        let ok = self.confirm_text == want;
        Self::add_button(canvas, clip, hits, cont_rect, "Continue  >", Hit::Continue, true, ok);
    }

    fn draw_account(
        &mut self,
        canvas: &mut Canvas,
        clip: Rect,
        hits: &mut Vec<(Rect, Hit)>,
        panel: Rect,
        x: i32,
        y: i32,
        w: i32,
    ) {
        let labels = [
            "Full name",
            "Username",
            "Hostname",
            "Password",
            "Confirm password",
        ];
        let mut fy = y;
        for (idx, label) in labels.iter().enumerate() {
            let focused = self.acct_focus == idx;
            canvas.draw_text_clip(x, fy + 13, label, if focused { ACCENT() } else { MUTED() }, Font::Body, clip);
            let field = Rect::new(x + 170, fy, (w - 170).min(560), 42);
            let value = self.account.field(idx).to_string();
            Self::draw_field(
                canvas,
                clip,
                hits,
                field,
                &value,
                idx >= 3,
                focused,
                Hit::Field(idx),
            );
            fy += 50;
        }
        let mut my = fy + 8;
        if let Some(err) = &self.account_error {
            my = Self::paragraph(canvas, x, my, w, err, ERROR(), clip);
        }
        my = Self::paragraph(
            canvas,
            x,
            my.max(fy + 8),
            w,
            "This account is the normal user on the installed system. Your password unlocks your encrypted home and is used for sudo. You sign in to Claude Code and Codex yourself later in Terminal. Rigel never asks for API keys or tokens.",
            MUTED(),
            clip,
        );
        let _ = my;
        let back_rect = Self::footer_rect(panel, 1, 120);
        Self::add_button(
            canvas,
            clip,
            hits,
            back_rect,
            "Back",
            Hit::Back,
            self.acct_focus == 5,
            true,
        );
        let cont_rect = Self::footer_rect(panel, 0, 170);
        Self::add_button(
            canvas,
            clip,
            hits,
            cont_rect,
            "Continue  >",
            Hit::Continue,
            self.acct_focus == 6,
            true,
        );
    }

    fn draw_encryption(
        &mut self,
        canvas: &mut Canvas,
        clip: Rect,
        hits: &mut Vec<(Rect, Hit)>,
        panel: Rect,
        x: i32,
        y: i32,
        w: i32,
    ) {
        let card = Rect::new(x, y, w.min(840), 80);
        let focused = self.enc_focus == 0;
        let cr = RADIUS().clamp(0, 14);
        canvas.fill_round_rect(card, cr, if focused { HOVER() } else if self.encrypt_home { ACCENT_DIM() } else { PANEL() });
        canvas.stroke_round_rect(card, cr, if focused { ACCENT() } else if self.encrypt_home { ACCENT() } else { HAIRLINE() });
        let box_rect = Rect::new(card.x + 20, card.y + (card.h - 24) / 2, 24, 24);
        canvas.fill_round_rect(box_rect, 5, FIELD());
        canvas.stroke_round_rect(box_rect, 5, if self.encrypt_home { ACCENT() } else { HAIRLINE_STRONG() });
        if self.encrypt_home {
            canvas.fill_round_rect(box_rect.inset(6, 6), 2, ACCENT());
        }
        canvas.draw_text_clip(
            card.x + 60,
            card.y + 16,
            "Encrypted home (recommended)",
            if self.encrypt_home { WHITE() } else { TEXT() },
            Font::Title,
            clip,
        );
        canvas.draw_text_clip(
            card.x + 60,
            card.y + 46,
            "On: your home folder uses LUKS2 with your login password.",
            MUTED(),
            Font::Body,
            clip,
        );
        hits.push((card, Hit::Toggle));
        let mut ty = card.bottom() + 24;
        ty = Self::paragraph(
            canvas,
            x,
            ty,
            w,
            "Your home folder holds your files, settings, saved setup choices and coding agents. With encrypted home on, it is locked with LUKS2 using your login password and unlocks when you log in. Your root system stays unencrypted so the machine boots reliably and simply.",
            TEXT(),
            clip,
        );
        ty += 14;
        Self::paragraph(
            canvas,
            x,
            ty,
            w,
            if self.encrypt_home {
                "If you forget your password, the encrypted home cannot be recovered. Keep a separate backup of important files."
            } else {
                "Encrypted home is off. Files in your home folder will be stored without encryption."
            },
            WHITE(),
            clip,
        );
        let back_rect = Self::footer_rect(panel, 1, 120);
        Self::add_button(
            canvas,
            clip,
            hits,
            back_rect,
            "Back",
            Hit::Back,
            self.enc_focus == 1,
            true,
        );
        let cont_rect = Self::footer_rect(panel, 0, 170);
        Self::add_button(
            canvas,
            clip,
            hits,
            cont_rect,
            "Continue  >",
            Hit::Continue,
            self.enc_focus == 2,
            true,
        );
    }

    fn draw_summary(
        &mut self,
        canvas: &mut Canvas,
        clip: Rect,
        hits: &mut Vec<(Rect, Hit)>,
        panel: Rect,
        x: i32,
        y: i32,
        w: i32,
    ) {
        let Some(disk) = self.selected_disk().cloned() else {
            return;
        };
        let rows = [
            ("Disk", format!("{} - {} ({})", disk.dev, disk.model, disk.size_human)),
            ("Whole disk", "Erased and replaced with Rigel".into()),
            ("Full name", self.account.full_name.trim().to_string()),
            ("Username", self.account.username.trim().to_string()),
            ("Hostname", self.account.hostname.trim().to_string()),
            (
                "Home encryption",
                if self.encrypt_home {
                    "On: LUKS2 encrypted home, unlocked with your login password".into()
                } else {
                    "Off: home is not encrypted".into()
                },
            ),
            ("Root", "Unencrypted ext4 (reliable boot)".into()),
            ("Bootloader", Self::boot_mode_text().into()),
        ];
        let table_w = w.min(860);
        let row_h = 38;
        let table = Rect::new(x, y, table_w, rows.len() as i32 * row_h);
        let tr = RADIUS().clamp(0, 14);
        canvas.fill_round_rect(table, tr, PANEL());
        canvas.stroke_round_rect(table, tr, HAIRLINE());
        let mut ry = y;
        for (idx, (label, value)) in rows.iter().enumerate() {
            let rect = Rect::new(x + 1, ry, table_w - 2, row_h);
            if idx > 0 {
                canvas.fill_rect(Rect::new(rect.x, rect.y, rect.w, 1), HAIRLINE());
            }
            canvas.draw_text_clip(rect.x + 16, rect.y + 10, label, MUTED(), Font::Body, clip);
            canvas.draw_text_clip(rect.x + 200, rect.y + 10, value, TEXT(), Font::Body, clip);
            ry += row_h;
        }
        let warn = Rect::new(x, ry + 24, table_w, 72);
        let wr = RADIUS().clamp(0, 14);
        canvas.fill_round_rect(warn, wr, PANEL());
        canvas.stroke_round_rect(warn, wr, ACCENT());
        canvas.fill_round_rect(Rect::new(warn.x + 1, warn.y + 10, 4, warn.h - 20), 2, ACCENT());
        Self::paragraph(
            canvas,
            warn.x + 20,
            warn.y + 14,
            warn.w - 40,
            "Press Install to erase the disk and install Rigel. If any step fails, the installer cleans up and rolls the disk back.",
            TEXT(),
            clip,
        );
        let back_rect = Self::footer_rect(panel, 1, 120);
        Self::add_button(
            canvas,
            clip,
            hits,
            back_rect,
            "Back",
            Hit::Back,
            self.summary_focus == 0,
            true,
        );
        let install_rect = Self::footer_rect(panel, 0, 170);
        Self::add_button(
            canvas,
            clip,
            hits,
            install_rect,
            "Install  >",
            Hit::Install,
            self.summary_focus == 1,
            true,
        );
    }

    fn draw_progress(
        &mut self,
        canvas: &mut Canvas,
        clip: Rect,
        hits: &mut Vec<(Rect, Hit)>,
        panel: Rect,
        x: i32,
        y: i32,
        w: i32,
        bottom: i32,
    ) {
        let _ = bottom;
        if self.step == Step::Done {
            Self::paragraph(
                canvas,
                x,
                y + 10,
                w,
                "Rigel is installed on the disk. Your files, settings, setup choices, coding agents and encrypted home are saved.",
                TEXT(),
                clip,
            );
            let box_rect = Rect::new(x, y + 76, w.min(840), 132);
            let br = RADIUS().clamp(0, 14);
            canvas.fill_round_rect(box_rect, br, PANEL());
            canvas.stroke_round_rect(box_rect, br, ACCENT());
            canvas.fill_round_rect(Rect::new(box_rect.x + 1, box_rect.y + 12, 4, box_rect.h - 24), 2, ACCENT());
            Self::paragraph(
                canvas,
                box_rect.x + 22,
                box_rect.y + 22,
                box_rect.w - 44,
                "Remove the live USB or CD, then reboot. Log in with the username and password you created. Your encrypted home unlocks at login and the Rigel desktop starts on tty1.",
                TEXT(),
                clip,
            );
            let close_rect = Self::footer_rect(panel, 0, 150);
            Self::add_button(canvas, clip, hits, close_rect, "Close", Hit::Close, true, true);
            return;
        }
        if self.step == Step::Error {
            let err = self
                .install_error
                .clone()
                .unwrap_or_else(|| "The installer stopped before it finished.".into());
            let box_rect = Rect::new(x, y + 4, w.min(840), 136);
            let br = RADIUS().clamp(0, 14);
            canvas.fill_round_rect(box_rect, br, PANEL());
            canvas.stroke_round_rect(box_rect, br, ERROR());
            canvas.fill_round_rect(Rect::new(box_rect.x + 1, box_rect.y + 12, 4, box_rect.h - 24), 2, ERROR());
            canvas.draw_text_clip(box_rect.x + 22, box_rect.y + 18, "Install stopped and rolled back", WHITE(), Font::Title, clip);
            Self::paragraph(canvas, box_rect.x + 22, box_rect.y + 54, box_rect.w - 44, &err, TEXT(), clip);
            let note_y = box_rect.bottom() + 20;
            Self::paragraph(
                canvas,
                x,
                note_y,
                w,
                "The chosen disk was cleaned up so it is not left half-bootable. No live system files were changed. You can close this window and inspect the live desktop.",
                MUTED(),
                clip,
            );
            let close_rect = Self::footer_rect(panel, 0, 150);
            Self::add_button(canvas, clip, hits, close_rect, "Close", Hit::Close, true, true);
            return;
        }
        // Progress screen.
        let total = self.rows.len().max(1) as u32;
        let ok_count = self.rows.iter().filter(|r| r.status == RowStatus::Ok).count() as u32;
        let pct = self
            .install_progress
            .unwrap_or_else(|| ((ok_count * 100) / total).min(100));
        let bar = Rect::new(x, y + 2, w.min(840), 16);
        canvas.fill_round_rect(bar, 8, PANEL());
        canvas.stroke_round_rect(bar, 8, HAIRLINE());
        let fill_w = ((bar.w - 4) as u32 * pct / 100) as i32;
        if fill_w > 0 {
            canvas.fill_round_rect(Rect::new(bar.x + 2, bar.y + 2, fill_w, bar.h - 4), 6, ACCENT());
        }
        canvas.draw_text_clip(
            x,
            bar.y + 28,
            &format!("{}% complete. Real install steps update below.", pct),
            MUTED(),
            Font::Body,
            clip,
        );
        let ry = bar.y + 58;
        let row_h = 46;
        for (idx, row) in self.rows.iter().enumerate() {
            let rect = Rect::new(x, ry + idx as i32 * row_h, w.min(840), row_h - 6);
            let rr = (RADIUS() - 3).clamp(0, 10);
            canvas.fill_round_rect(rect, rr, PANEL());
            canvas.stroke_round_rect(rect, rr, HAIRLINE());
            canvas.draw_text_clip(rect.x + 16, rect.y + 11, ROW_TITLES[idx], TEXT(), Font::Body, clip);
            let detail_x = rect.x + 316;
            let detail_clip = Rect::new(detail_x, rect.y, (rect.right() - 104 - detail_x).max(40), rect.h);
            canvas.draw_text_clip(detail_x, rect.y + 11, &row.detail, MUTED(), Font::Body, detail_clip);
            canvas.draw_text_clip(rect.right() - 92, rect.y + 11, row.status.label(), row.status.color(), Font::Body, clip);
        }
    }
}

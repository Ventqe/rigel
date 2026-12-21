//! Rigel Store: a local, private catalogue of real apps.
//!
//! The catalogue is plain TSV data compiled into the desktop binary. Installs
//! and removals run real package tools (`pacman`, an AUR helper when one is
//! already installed, or `flatpak` when present). Nothing here uses accounts,
//! telemetry, ratings or reviews, and no password is ever stored or logged.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use crate::app::{TITLE_HEIGHT, log_line};
use crate::gfx::{
    ACCENT, Canvas, DISABLED, ERROR, FAINT, FIELD, Font, HAIRLINE, HAIRLINE_STRONG, INK, MUTED,
    PANEL, RADIUS, Rect, SURFACE, TEXT, char_width, text_width,
};
use crate::input::key_to_char;

pub const CATALOGUE_TSV: &str = include_str!("../data/store.tsv");
const NETWORK_NOTE: &str = "Network is off. Turn it on with rigel-net on.";

// ---------------------------------------------------------------------------
// Catalogue
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Arch,
    Aur,
    Flatpak,
    Setup,
    ComingSoon,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Source::Arch => "Official Arch repository",
            Source::Aur => "AUR (needs yay or paru)",
            Source::Flatpak => "Flatpak (Flathub)",
            Source::Setup => "Rigel Setup wizard",
            Source::ComingSoon => "Coming soon",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Source::Arch => "Arch official",
            Source::Aur => "AUR",
            Source::Flatpak => "Flatpak",
            Source::Setup => "Rigel Setup",
            Source::ComingSoon => "coming soon",
        }
    }
}

#[derive(Clone, Debug)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    pub section: String,
    pub source: Source,
    pub package: String,
    pub command: String,
    pub rust: bool,
    pub open_source: bool,
    pub license: String,
}

impl AppEntry {
    /// Honest, simple label. Never calls a non-Rust app a Rust app.
    pub fn badge(&self) -> &'static str {
        if self.rust { "Written in Rust" } else { "Standard app" }
    }

    pub fn badge_short(&self) -> &'static str {
        if self.rust { "Rust" } else { "Standard" }
    }

    fn haystack(&self) -> String {
        format!(
            "{} {} {} {} {} {} {} {} {} {}",
            self.id,
            self.name,
            self.description,
            self.category,
            self.section,
            self.source.label(),
            self.source.short(),
            self.package,
            self.command,
            self.license,
        )
        .to_lowercase()
    }
}

#[derive(Clone, Debug)]
pub struct Catalogue {
    pub apps: Vec<AppEntry>,
}

const CATEGORIES: [&str; 6] = ["Coding", "Browsers", "Privacy", "Media", "Office", "Utilities"];
const CODING_SECTIONS: [&str; 8] = [
    "Editors",
    "Terminals",
    "Git",
    "Tools",
    "Languages",
    "Databases",
    "Containers",
    "Agents",
];

impl Catalogue {
    /// Parse and validate the plain TSV catalogue. Any bad row is an error.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut apps: Vec<AppEntry> = Vec::new();
        let mut ids: HashSet<String> = HashSet::new();
        for (line_no, raw) in text.lines().enumerate() {
            let line = raw.trim_end_matches('\r');
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let where_ = format!("line {}", line_no + 1);
            let cols: Vec<&str> = line.split('\t').collect();
            if cols.len() != 11 {
                return Err(format!(
                    "{where_}: expected 11 tab-separated columns, found {}",
                    cols.len()
                ));
            }
            for (idx, col) in cols.iter().enumerate() {
                if col.trim().is_empty() {
                    return Err(format!("{where_}: column {} is empty", idx + 1));
                }
                if col.contains('\n') || col.contains('\r') {
                    return Err(format!("{where_}: column {} contains a newline", idx + 1));
                }
            }
            let id = cols[0].trim().to_string();
            if !id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                || id.starts_with('-')
                || id.ends_with('-')
            {
                return Err(format!("{where_}: id '{id}' must be a lowercase slug"));
            }
            if !ids.insert(id.clone()) {
                return Err(format!("{where_}: duplicate id '{id}'"));
            }
            let name = cols[1].trim().to_string();
            let description = cols[2].trim().to_string();
            if description.chars().count() > 120 {
                return Err(format!("{where_}: description is too long (max 120 characters)"));
            }
            let category = cols[3].trim().to_string();
            if !CATEGORIES.contains(&category.as_str()) {
                return Err(format!("{where_}: unknown category '{category}'"));
            }
            let section = cols[4].trim().to_string();
            if category == "Coding" && !CODING_SECTIONS.contains(&section.as_str()) {
                return Err(format!("{where_}: unknown Coding section '{section}'"));
            }
            let source = match cols[5].trim() {
                "arch" => Source::Arch,
                "aur" => Source::Aur,
                "flatpak" => Source::Flatpak,
                "setup" => Source::Setup,
                "coming-soon" => Source::ComingSoon,
                other => return Err(format!("{where_}: unknown source '{other}'")),
            };
            let package = cols[6].trim().to_string();
            let command = cols[7].trim().to_string();
            if command.contains(' ') && source != Source::Flatpak {
                return Err(format!("{where_}: command must be one executable name"));
            }
            match source {
                Source::Arch | Source::Aur => {
                    if package == "-" || package.contains(char::is_whitespace) {
                        return Err(format!("{where_}: '{package}' is not a valid package name"));
                    }
                }
                Source::Flatpak => {
                    if !package.contains('.') || package.contains(char::is_whitespace) {
                        return Err(format!("{where_}: '{package}' is not a valid Flatpak app id"));
                    }
                }
                Source::Setup => {
                    if package.contains(char::is_whitespace) {
                        return Err(format!("{where_}: invalid setup key '{package}'"));
                    }
                }
                Source::ComingSoon => {
                    if package != "-" {
                        return Err(format!(
                            "{where_}: coming-soon entries must use '-' as package"
                        ));
                    }
                }
            }
            let rust = match cols[8].trim() {
                "yes" => true,
                "no" => false,
                other => return Err(format!("{where_}: rust must be yes or no, found '{other}'")),
            };
            let open_source = match cols[9].trim() {
                "yes" => true,
                "no" => false,
                other => {
                    return Err(format!(
                        "{where_}: open_source must be yes or no, found '{other}'"
                    ));
                }
            };
            let license = cols[10].trim().to_string();
            apps.push(AppEntry {
                id,
                name,
                description,
                category,
                section,
                source,
                package,
                command,
                rust,
                open_source,
                license,
            });
        }
        if apps.is_empty() {
            return Err("catalogue has no apps".to_string());
        }
        // Every category must be represented, and the catalogue must keep the
        // Rust-first order it is curated in (Rust entries before standard ones
        // inside each Coding section).
        for category in CATEGORIES {
            if !apps.iter().any(|a| a.category == category) {
                return Err(format!("category '{category}' has no apps"));
            }
        }
        Ok(Self { apps })
    }

    /// Case-insensitive, all-words search, optionally limited to a category.
    /// Results stay in curated catalogue order (Rust picks first per section).
    pub fn search(&self, query: &str, category: Option<&str>) -> Vec<usize> {
        let terms: Vec<String> = query
            .split_whitespace()
            .map(|term| term.to_lowercase())
            .collect();
        self.apps
            .iter()
            .enumerate()
            .filter(|(_, app)| category.map_or(true, |wanted| app.category == wanted))
            .filter(|(_, app)| {
                if terms.is_empty() {
                    return true;
                }
                let hay = app.haystack();
                terms.iter().all(|term| hay.contains(term))
            })
            .map(|(idx, _)| idx)
            .collect()
    }

    pub fn category_count(&self, category: &str) -> usize {
        self.apps.iter().filter(|app| app.category == category).count()
    }

    pub fn find(&self, needle: &str) -> Option<usize> {
        let needle = needle.trim();
        let lower = needle.to_lowercase();
        self.apps
            .iter()
            .position(|app| app.id == lower || app.package == needle || app.name.to_lowercase() == lower)
            .or_else(|| {
                self.apps
                    .iter()
                    .position(|app| app.command.to_lowercase() == lower)
            })
    }
}

pub fn catalogue() -> &'static Catalogue {
    static CATALOGUE: OnceLock<Catalogue> = OnceLock::new();
    CATALOGUE.get_or_init(|| {
        Catalogue::parse(CATALOGUE_TSV).expect("the compiled Rigel Store catalogue must be valid")
    })
}

// ---------------------------------------------------------------------------
// Real system state
// ---------------------------------------------------------------------------

unsafe extern "C" {
    fn geteuid() -> u32;
    fn signal(signum: i32, handler: usize) -> usize;
}

fn euid() -> u32 {
    unsafe { geteuid() }
}

pub fn home_dir() -> PathBuf {
    std::env::var("HOME")
        .ok()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            if Path::new("/home/rigel").is_dir() {
                PathBuf::from("/home/rigel")
            } else {
                PathBuf::from("/root")
            }
        })
}

/// True when `name` is an executable file on PATH.
pub fn command_exists(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&paths) {
        let candidate = dir.join(name);
        if let Ok(meta) = fs::metadata(&candidate) {
            if meta.is_file() && (meta.permissions().mode() & 0o111) != 0 {
                return true;
            }
        }
    }
    false
}

/// Any non-loopback interface with IFF_UP set means the user turned the
/// network on. Same rule as the desktop NET badge.
pub fn network_is_on() -> bool {
    let Ok(entries) = fs::read_dir("/sys/class/net") else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == "lo" {
            continue;
        }
        let flags_path = entry.path().join("flags");
        if let Ok(flags) = fs::read_to_string(flags_path) {
            if let Ok(value) = u32::from_str_radix(flags.trim().trim_start_matches("0x"), 16) {
                if (value & 1) != 0 {
                    return true;
                }
            }
        }
    }
    false
}

fn aur_helper() -> Option<&'static str> {
    for helper in ["yay", "paru"] {
        if command_exists(helper) {
            return Some(helper);
        }
    }
    None
}

fn package_installed(package: &str) -> bool {
    if package.is_empty() || package == "-" {
        return false;
    }
    Command::new("pacman")
        .args(["-Q", package])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

fn setup_agent_installed(package: &str) -> bool {
    let bin = match package {
        "claude-code" => "claude",
        "codex" => "codex",
        other => other,
    };
    let local = home_dir().join(".local/bin").join(bin);
    local.is_file()
}

#[derive(Clone, Debug, Default)]
pub struct InstalledState {
    pub pacman: HashSet<String>,
    pub flatpak: HashSet<String>,
}

impl InstalledState {
    pub fn refresh() -> Self {
        let mut state = Self::default();
        if command_exists("pacman") {
            if let Ok(output) = Command::new("pacman").arg("-Qq").output() {
                if output.status.success() {
                    for line in String::from_utf8_lossy(&output.stdout).lines() {
                        state.pacman.insert(line.trim().to_string());
                    }
                }
            }
        }
        if command_exists("flatpak") {
            if let Ok(output) = Command::new("flatpak")
                .args(["list", "--app", "--columns=application"])
                .output()
            {
                if output.status.success() {
                    for line in String::from_utf8_lossy(&output.stdout).lines() {
                        state.flatpak.insert(line.trim().to_string());
                    }
                }
            }
        }
        state
    }

    pub fn has(&self, entry: &AppEntry) -> bool {
        match entry.source {
            Source::Arch | Source::Aur => self.pacman.contains(&entry.package),
            Source::Flatpak => self.flatpak.contains(&entry.package),
            Source::Setup => setup_agent_installed(&entry.package),
            Source::ComingSoon => false,
        }
    }
}

fn state_text(entry: &AppEntry, installed: &InstalledState) -> &'static str {
    match entry.source {
        Source::ComingSoon => "Not available yet",
        Source::Setup => {
            if installed.has(entry) {
                "Installed by Rigel Setup"
            } else {
                "Not installed by Setup yet"
            }
        }
        Source::Aur if !installed.has(entry) && aur_helper().is_none() => "Needs AUR helper",
        Source::Flatpak if !installed.has(entry) && !command_exists("flatpak") => "Needs Flatpak",
        _ => {
            if installed.has(entry) {
                "Installed"
            } else {
                "Not installed"
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Package jobs (real pacman / AUR helper / flatpak, run off the UI thread)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    Install,
    Remove,
}

impl JobKind {
    fn verb(self) -> &'static str {
        match self {
            JobKind::Install => "install",
            JobKind::Remove => "remove",
        }
    }
}

#[derive(Debug)]
pub enum JobEvent {
    Stage(String),
    Line(String),
    Done(Result<(), String>),
}

struct Job {
    app_id: String,
    name: String,
    package: String,
    command: String,
    kind: JobKind,
    stage: String,
    lines: VecDeque<String>,
    started: Instant,
    rx: Receiver<JobEvent>,
}

impl Job {
    fn last_line(&self) -> String {
        self.lines.back().cloned().unwrap_or_default()
    }
}

fn privileged(program: &str, args: &[&str]) -> Command {
    let mut cmd;
    if euid() == 0 {
        cmd = Command::new(program);
    } else {
        cmd = Command::new("sudo");
        cmd.arg("-n").arg(program);
    }
    cmd.args(args);
    cmd.env("LC_ALL", "C");
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd
}

fn unprivileged(program: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(program);
    cmd.args(args);
    cmd.env("LC_ALL", "C");
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd
}

fn plain_failure(entry: &AppEntry, code: i32, lines: &[String]) -> String {
    let all = lines.join("\n").to_lowercase();
    if all.contains("could not resolve host")
        || all.contains("network is unreachable")
        || all.contains("failed to retrieve file")
        || all.contains("temporary failure in name resolution")
        || all.contains("failed to connect")
        || all.contains("no route to host")
        || all.contains("connection timed out")
        || all.contains("operation too slow")
    {
        return "Network is off or the mirror cannot be reached. Turn it on with rigel-net on, then try again."
            .to_string();
    }
    if all.contains("unable to lock database") {
        return "Another package job is running (the pacman database is locked). Wait and try again."
            .to_string();
    }
    if all.contains("target not found") {
        return format!(
            "The Arch repositories do not have package '{}'.",
            entry.package
        );
    }
    if all.contains("a password is required")
        || all.contains("a terminal is required")
        || all.contains("no askpass program specified")
    {
        return "Root permission failed. This live Rigel user needs passwordless sudo for pacman."
            .to_string();
    }
    let tail = lines
        .iter()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().to_string())
        .unwrap_or_else(|| format!("the command exited with code {code}"));
    format!("Package tool failed: {tail}")
}

/// Run a command, stream its real output as job events, and return a plain
/// error when it fails.
fn run_stream(
    cmd: &mut Command,
    stage: &str,
    entry: &AppEntry,
    tx: &Sender<JobEvent>,
) -> Result<(), String> {
    let _ = tx.send(JobEvent::Stage(stage.to_string()));
    let mut child = cmd
        .spawn()
        .map_err(|err| format!("Could not start the package tool: {err}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let tx_out = tx.clone();
    let tx_err = tx.clone();
    let out_thread = thread::spawn(move || {
        let mut lines = Vec::new();
        if let Some(stdout) = stdout {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let clean = line.replace('\r', "").trim().to_string();
                if clean.is_empty() {
                    continue;
                }
                lines.push(clean.clone());
                let _ = tx_out.send(JobEvent::Line(clean));
            }
        }
        lines
    });
    let err_thread = thread::spawn(move || {
        let mut lines = Vec::new();
        if let Some(stderr) = stderr {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let clean = line.replace('\r', "").trim().to_string();
                if clean.is_empty() {
                    continue;
                }
                lines.push(clean.clone());
                let _ = tx_err.send(JobEvent::Line(clean));
            }
        }
        lines
    });
    let status = child
        .wait()
        .map_err(|err| format!("Could not wait for the package tool: {err}"))?;
    let mut lines = out_thread.join().unwrap_or_default();
    lines.extend(err_thread.join().unwrap_or_default());
    if status.success() {
        Ok(())
    } else {
        Err(plain_failure(entry, status.code().unwrap_or(1), &lines))
    }
}

fn perform_install(entry: AppEntry, tx: &Sender<JobEvent>) -> Result<(), String> {
    match entry.source {
        Source::Arch => {
            if !command_exists("pacman") {
                return Err("pacman is not available on this system.".to_string());
            }
            let mut refresh = privileged("pacman", &["-Sy", "--noconfirm"]);
            run_stream(
                &mut refresh,
                "Refreshing package lists (pacman -Sy --noconfirm)",
                &entry,
                tx,
            )?;
            let stage = format!(
                "Installing {} (pacman -S --noconfirm --needed {})",
                entry.name, entry.package
            );
            let mut install =
                privileged("pacman", &["-S", "--noconfirm", "--needed", &entry.package]);
            run_stream(&mut install, &stage, &entry, tx)?;
            let _ = tx.send(JobEvent::Stage(format!(
                "Checking that {} is installed",
                entry.package
            )));
            if !package_installed(&entry.package) {
                return Err(format!(
                    "pacman finished, but {} is not installed.",
                    entry.package
                ));
            }
            Ok(())
        }
        Source::Aur => {
            let Some(helper) = aur_helper() else {
                return Err(
                    "This app needs an AUR helper. Install yay or paru in the Terminal first."
                        .to_string(),
                );
            };
            let stage = format!(
                "Installing {} ({helper} -S --noconfirm --needed {})",
                entry.name, entry.package
            );
            let mut install = unprivileged(
                helper,
                &["-S", "--noconfirm", "--needed", &entry.package],
            );
            run_stream(&mut install, &stage, &entry, tx)?;
            let _ = tx.send(JobEvent::Stage(format!(
                "Checking that {} is installed",
                entry.package
            )));
            if !package_installed(&entry.package) {
                return Err(format!(
                    "{helper} finished, but {} is not installed.",
                    entry.package
                ));
            }
            Ok(())
        }
        Source::Flatpak => {
            if !command_exists("flatpak") {
                return Err("Flatpak is not installed. Install flatpak first.".to_string());
            }
            let stage = format!(
                "Installing {} (flatpak install -y flathub {})",
                entry.name, entry.package
            );
            let mut install = privileged("flatpak", &["install", "-y", "flathub", &entry.package]);
            run_stream(&mut install, &stage, &entry, tx)?;
            let _ = tx.send(JobEvent::Stage(format!(
                "Checking that {} is installed",
                entry.package
            )));
            let ok = Command::new("flatpak")
                .args(["info", &entry.package])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !ok {
                return Err(format!(
                    "flatpak finished, but {} is not installed.",
                    entry.package
                ));
            }
            Ok(())
        }
        Source::Setup => Err(
            "Claude Code and Codex are installed by the Rigel Setup wizard. Run rigel-setup."
                .to_string(),
        ),
        Source::ComingSoon => Err(format!("{} is coming soon and cannot be installed yet.", entry.name)),
    }
}

fn perform_remove(entry: AppEntry, tx: &Sender<JobEvent>) -> Result<(), String> {
    match entry.source {
        Source::Arch => {
            if !command_exists("pacman") {
                return Err("pacman is not available on this system.".to_string());
            }
            let stage = format!(
                "Removing {} (pacman -Rns --noconfirm {})",
                entry.name, entry.package
            );
            let mut remove = privileged("pacman", &["-Rns", "--noconfirm", &entry.package]);
            run_stream(&mut remove, &stage, &entry, tx)?;
            let _ = tx.send(JobEvent::Stage(format!(
                "Checking that {} is gone",
                entry.package
            )));
            if package_installed(&entry.package) {
                return Err(format!(
                    "pacman finished, but {} is still installed.",
                    entry.package
                ));
            }
            Ok(())
        }
        Source::Aur => {
            let Some(helper) = aur_helper() else {
                return Err(
                    "This app needs an AUR helper to remove it. Install yay or paru first."
                        .to_string(),
                );
            };
            let stage = format!(
                "Removing {} ({helper} -Rns --noconfirm {})",
                entry.name, entry.package
            );
            let mut remove = unprivileged(helper, &["-Rns", "--noconfirm", &entry.package]);
            run_stream(&mut remove, &stage, &entry, tx)?;
            let _ = tx.send(JobEvent::Stage(format!(
                "Checking that {} is gone",
                entry.package
            )));
            if package_installed(&entry.package) {
                return Err(format!(
                    "{helper} finished, but {} is still installed.",
                    entry.package
                ));
            }
            Ok(())
        }
        Source::Flatpak => {
            if !command_exists("flatpak") {
                return Err("Flatpak is not installed.".to_string());
            }
            let stage = format!(
                "Removing {} (flatpak uninstall -y {})",
                entry.name, entry.package
            );
            let mut remove = privileged("flatpak", &["uninstall", "-y", &entry.package]);
            run_stream(&mut remove, &stage, &entry, tx)?;
            let _ = tx.send(JobEvent::Stage(format!(
                "Checking that {} is gone",
                entry.package
            )));
            let still = Command::new("flatpak")
                .args(["info", &entry.package])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if still {
                return Err(format!(
                    "flatpak finished, but {} is still installed.",
                    entry.package
                ));
            }
            Ok(())
        }
        Source::Setup => Err(
            "Claude Code and Codex are managed by Rigel Setup and npm, not pacman.".to_string(),
        ),
        Source::ComingSoon => Err(format!("{} is not installed.", entry.name)),
    }
}

fn spawn_job(entry: AppEntry, kind: JobKind) -> Job {
    let (tx, rx) = mpsc::channel();
    let meta = (
        entry.id.clone(),
        entry.name.clone(),
        entry.package.clone(),
        entry.command.clone(),
    );
    thread::spawn(move || {
        let result = match kind {
            JobKind::Install => perform_install(entry, &tx),
            JobKind::Remove => perform_remove(entry, &tx),
        };
        let _ = tx.send(JobEvent::Done(result));
    });
    Job {
        app_id: meta.0,
        name: meta.1,
        package: meta.2,
        command: meta.3,
        kind,
        stage: "Starting...".to_string(),
        lines: VecDeque::new(),
        started: Instant::now(),
        rx,
    }
}

fn run_job_sync(entry: AppEntry, kind: JobKind) -> Result<(), String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let result = match kind {
            JobKind::Install => perform_install(entry, &tx),
            JobKind::Remove => perform_remove(entry, &tx),
        };
        let _ = tx.send(JobEvent::Done(result));
    });
    loop {
        match rx.recv() {
            Ok(JobEvent::Stage(stage)) => println!("==> {stage}"),
            Ok(JobEvent::Line(line)) => println!("{line}"),
            Ok(JobEvent::Done(result)) => return result,
            Err(_) => return Err("The package tool stopped without a result.".to_string()),
        }
    }
}

// ---------------------------------------------------------------------------
// Store window state and interaction
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Search,
    Categories,
    List,
    Detail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PrimaryKind {
    Install,
    Remove,
    OpenSetup,
    Disabled,
}

#[derive(Clone, Debug)]
struct Primary {
    label: String,
    kind: PrimaryKind,
}

pub struct Store {
    pub open: bool,
    categories: Vec<String>,
    category: usize,
    query: String,
    visible: Vec<usize>,
    selected: usize,
    list_scroll: usize,
    focus: Focus,
    message: String,
    message_error: bool,
    confirm_remove: Option<String>,
    home: PathBuf,
    reopen_path: PathBuf,
    installed: InstalledState,
    pub aur: Option<String>,
    pub flatpak: bool,
    pacman: bool,
    pub net_on: bool,
    job: Option<Job>,
    last_busy_paint: Option<Instant>,
    anim: u64,
}

impl Store {
    pub fn new(home: &Path) -> Self {
        let mut categories = vec!["All".to_string()];
        for category in CATEGORIES {
            categories.push(category.to_string());
        }
        let cfg = home.join(".config/rigel");
        let mut store = Self {
            open: false,
            categories,
            category: 0,
            query: String::new(),
            visible: Vec::new(),
            selected: 0,
            list_scroll: 0,
            focus: Focus::Search,
            message: String::new(),
            message_error: false,
            confirm_remove: None,
            home: home.to_path_buf(),
            reopen_path: cfg.join("store-reopen"),
            installed: InstalledState::default(),
            aur: None,
            flatpak: false,
            pacman: false,
            net_on: false,
            job: None,
            last_busy_paint: None,
            anim: 0,
        };
        store.refresh_visible();
        store.refresh_system();
        store
    }

    /// Called when the Store window is opened or focused.
    pub fn on_open(&mut self) {
        self.refresh_system();
        self.open = true;
        self.confirm_remove = None;
        log_line("Rigel Store: opened");
    }

    pub fn set_network(&mut self, on: bool) {
        self.net_on = on;
    }

    fn refresh_system(&mut self) {
        self.pacman = command_exists("pacman");
        self.flatpak = command_exists("flatpak");
        self.aur = aur_helper().map(|h| h.to_string());
        self.installed = InstalledState::refresh();
    }

    fn refresh_visible(&mut self) {
        let cat = if self.category == 0 {
            None
        } else {
            self.categories.get(self.category).map(|s| s.as_str())
        };
        self.visible = catalogue().search(&self.query, cat);
        if self.visible.is_empty() {
            self.selected = 0;
            self.list_scroll = 0;
        } else if self.selected >= self.visible.len() {
            self.selected = self.visible.len() - 1;
        }
        self.list_scroll = self.list_scroll.min(self.selected);
    }

    /// Consume the `/home/rigel/.config/rigel/store-reopen` request written by
    /// the `rigel-store` command. Returns true when the window should open.
    pub fn take_reopen_request(&mut self) -> bool {
        if self.reopen_path.exists() {
            let _ = fs::remove_file(&self.reopen_path);
            return true;
        }
        false
    }

    fn selected_entry(&self) -> Option<&'static AppEntry> {
        let idx = *self.visible.get(self.selected)?;
        catalogue().apps.get(idx)
    }

    fn move_selection(&mut self, delta: i32, rows: usize) {
        if self.visible.is_empty() {
            return;
        }
        let last = self.visible.len() as i32 - 1;
        let next = (self.selected as i32 + delta).clamp(0, last) as usize;
        self.selected = next;
        let rows = rows.max(1);
        if self.selected < self.list_scroll {
            self.list_scroll = self.selected;
        } else if self.selected >= self.list_scroll + rows {
            self.list_scroll = self.selected + 1 - rows;
        }
        if self.confirm_remove.is_some() {
            self.confirm_remove = None;
            self.message.clear();
        }
    }

    fn set_category(&mut self, idx: usize) {
        self.category = idx.min(self.categories.len().saturating_sub(1));
        self.selected = 0;
        self.list_scroll = 0;
        self.refresh_visible();
        self.confirm_remove = None;
    }

    /// Typing from Categories, List or Detail starts a fresh search across All
    /// categories, so a leftover category filter never hides a real app.
    fn start_fresh_search(&mut self, ch: char) {
        self.category = 0;
        self.query.clear();
        self.query.push(ch);
        self.selected = 0;
        self.list_scroll = 0;
        self.focus = Focus::Search;
        self.refresh_visible();
        self.message.clear();
        self.confirm_remove = None;
    }

    fn cycle_focus(&mut self, reverse: bool) {
        let order = [Focus::Search, Focus::Categories, Focus::List, Focus::Detail];
        let cur = order.iter().position(|f| *f == self.focus).unwrap_or(0) as i32;
        let n = order.len() as i32;
        let next = if reverse { (cur - 1).rem_euclid(n) } else { (cur + 1).rem_euclid(n) };
        self.focus = order[next as usize];
    }

    fn primary_for(&self, entry: &AppEntry) -> Primary {
        if self.job.is_some() {
            return Primary {
                label: "Working...".to_string(),
                kind: PrimaryKind::Disabled,
            };
        }
        let installed = self.installed.has(entry);
        match entry.source {
            Source::Setup => Primary {
                label: "Open Rigel Setup".to_string(),
                kind: PrimaryKind::OpenSetup,
            },
            Source::ComingSoon => Primary {
                label: "Coming soon".to_string(),
                kind: PrimaryKind::Disabled,
            },
            Source::Aur if !installed && self.aur.is_none() => Primary {
                label: "Needs AUR helper".to_string(),
                kind: PrimaryKind::Disabled,
            },
            Source::Flatpak if !installed && !self.flatpak => Primary {
                label: "Needs Flatpak".to_string(),
                kind: PrimaryKind::Disabled,
            },
            Source::Arch | Source::Aur | Source::Flatpak => {
                if installed {
                    if self.confirm_remove.as_deref() == Some(entry.id.as_str()) {
                        Primary {
                            label: "Confirm remove".to_string(),
                            kind: PrimaryKind::Remove,
                        }
                    } else {
                        Primary {
                            label: "Remove".to_string(),
                            kind: PrimaryKind::Remove,
                        }
                    }
                } else {
                    Primary {
                        label: match entry.source {
                            Source::Aur => "Install (AUR)".to_string(),
                            Source::Flatpak => "Install (Flatpak)".to_string(),
                            _ => "Install".to_string(),
                        },
                        kind: PrimaryKind::Install,
                    }
                }
            }
        }
    }

    fn start_job(&mut self, entry: &AppEntry, kind: JobKind) {
        self.message.clear();
        self.message_error = false;
        self.confirm_remove = None;
        self.job = Some(spawn_job(entry.clone(), kind));
        self.last_busy_paint = Some(Instant::now());
        log_line(&format!(
            "Rigel Store: {} {} started",
            kind.verb(),
            entry.id
        ));
    }

    fn activate_primary(&mut self) {
        let Some(entry) = self.selected_entry() else {
            return;
        };
        let installed = self.installed.has(entry);
        match entry.source {
            Source::Setup => {
                let dir = self.home.join(".config/rigel");
                let _ = fs::create_dir_all(&dir);
                let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
                match fs::write(dir.join("reopen"), b"") {
                    Ok(_) => {
                        self.message = "Rigel Setup opens. Install or manage Claude Code and Codex there.".to_string();
                        self.message_error = false;
                        log_line("Rigel Store: requested Rigel Setup");
                    }
                    Err(err) => {
                        self.message = format!("Could not ask Rigel Setup to open: {err}");
                        self.message_error = true;
                    }
                }
                return;
            }
            Source::ComingSoon => {
                self.message = "Rigel Browser is coming soon and cannot be installed yet.".to_string();
                self.message_error = false;
                return;
            }
            _ => {}
        }
        if self.job.is_some() {
            self.message = "A package job is already running. Wait for it to finish.".to_string();
            self.message_error = false;
            return;
        }
        if installed {
            if self.confirm_remove.as_deref() == Some(entry.id.as_str()) {
                self.confirm_remove = None;
                self.start_job(entry, JobKind::Remove);
            } else {
                self.confirm_remove = Some(entry.id.clone());
                self.message = match entry.source {
                    Source::Arch => format!(
                        "Press Enter again or click to remove {} (pacman -Rns --noconfirm {}).",
                        entry.name, entry.package
                    ),
                    Source::Aur => format!(
                        "Press Enter again or click to remove {} with the AUR helper ({} -Rns --noconfirm {}).",
                        entry.name,
                        self.aur.as_deref().unwrap_or("yay"),
                        entry.package
                    ),
                    Source::Flatpak => format!(
                        "Press Enter again or click to remove {} (flatpak uninstall -y {}).",
                        entry.name, entry.package
                    ),
                    _ => String::new(),
                };
                self.message_error = false;
            }
            return;
        }
        match entry.source {
            Source::Aur if self.aur.is_none() => {
                self.message =
                    "Needs AUR helper. Install yay or paru in the Terminal first.".to_string();
                self.message_error = true;
                log_line("Rigel Store: needs AUR helper");
                return;
            }
            Source::Flatpak if !self.flatpak => {
                self.message = "Needs Flatpak. Install flatpak first.".to_string();
                self.message_error = true;
                return;
            }
            _ => {}
        }
        if !self.net_on {
            self.message = NETWORK_NOTE.to_string();
            self.message_error = true;
            log_line("Rigel Store: network is off, turn it on with rigel-net on");
            return;
        }
        if !self.pacman && entry.source == Source::Arch {
            self.message = "pacman is not available on this system.".to_string();
            self.message_error = true;
            return;
        }
        self.start_job(entry, JobKind::Install);
    }

    pub fn handle_key(
        &mut self,
        code: u16,
        shift: bool,
        ctrl: bool,
        win_rect: Rect,
    ) -> bool {
        let lay = layout(win_rect, self.job.is_some());
        // Tab and Shift+Tab move between panes.
        if code == 15 {
            self.cycle_focus(shift);
            return true;
        }
        if ctrl && code == 33 {
            // Ctrl+F: search.
            self.focus = Focus::Search;
            return true;
        }
        if ctrl && (code == 19 || code == 63) {
            // Ctrl+R or F5: re-read installed state.
            self.refresh_system();
            self.message = "Installed state refreshed.".to_string();
            self.message_error = false;
            return true;
        }
        if ctrl {
            return false;
        }
        if code == 1 {
            // Esc: clear search, cancel a pending remove, or step back.
            if self.confirm_remove.is_some() {
                self.confirm_remove = None;
                self.message.clear();
            } else if self.focus == Focus::Search && !self.query.is_empty() {
                self.query.clear();
                self.selected = 0;
                self.list_scroll = 0;
                self.refresh_visible();
                self.message.clear();
            } else {
                self.focus = match self.focus {
                    Focus::Search => Focus::List,
                    Focus::Categories => Focus::Categories,
                    Focus::List => Focus::Categories,
                    Focus::Detail => Focus::List,
                };
            }
            return true;
        }
        if code == 53 && self.focus != Focus::Search {
            // '/' jumps to search, keeping the current query for editing.
            self.focus = Focus::Search;
            return true;
        }
        let ch = key_to_char(code, shift).filter(|c| !c.is_control());
        match self.focus {
            Focus::Search => match code {
                14 => {
                    self.query.pop();
                    self.selected = 0;
                    self.list_scroll = 0;
                    self.refresh_visible();
                    self.message.clear();
                }
                28 => {
                    if !self.visible.is_empty() {
                        self.focus = Focus::List;
                    }
                }
                108 => {
                    if !self.visible.is_empty() {
                        self.focus = Focus::List;
                    }
                }
                103 => {
                    self.focus = Focus::Categories;
                }
                111 => {
                    self.query.clear();
                    self.selected = 0;
                    self.list_scroll = 0;
                    self.refresh_visible();
                    self.message.clear();
                }
                _ => {
                    if let Some(ch) = ch {
                        self.query.push(ch);
                        self.selected = 0;
                        self.list_scroll = 0;
                        self.refresh_visible();
                        self.message.clear();
                        self.confirm_remove = None;
                    }
                }
            },
            Focus::Categories => match code {
                103 => {
                    let next = (self.category as i32 - 1).rem_euclid(self.categories.len() as i32);
                    self.set_category(next as usize);
                }
                108 => {
                    let next = (self.category as i32 + 1).rem_euclid(self.categories.len() as i32);
                    self.set_category(next as usize);
                }
                106 | 28 => {
                    if !self.visible.is_empty() {
                        self.focus = Focus::List;
                    }
                }
                _ => {
                    if let Some(ch) = ch {
                        self.start_fresh_search(ch);
                    }
                }
            },
            Focus::List => {
                let rows = lay.list_rows();
                match code {
                    103 => self.move_selection(-1, rows),
                    108 => self.move_selection(1, rows),
                    104 => self.move_selection(-(rows as i32), rows),
                    109 => self.move_selection(rows as i32, rows),
                    102 => self.move_selection(-100000, rows),
                    107 => self.move_selection(100000, rows),
                    105 => self.focus = Focus::Categories,
                    106 | 28 => {
                        if !self.visible.is_empty() {
                            self.focus = Focus::Detail;
                        }
                    }
                    _ => {
                        if let Some(ch) = ch {
                            self.start_fresh_search(ch);
                        }
                    }
                }
            }
            Focus::Detail => match code {
                105 => self.focus = Focus::List,
                28 | 57 => {
                    self.activate_primary();
                }
                _ => {
                    if let Some(ch) = ch {
                        self.start_fresh_search(ch);
                    }
                }
            },
        }
        true
    }

    pub fn handle_click(&mut self, x: i32, y: i32, win_rect: Rect) {
        let lay = layout(win_rect, self.job.is_some());
        if lay.search.contains(x, y) {
            self.focus = Focus::Search;
            return;
        }
        if lay.refresh.contains(x, y) {
            self.refresh_system();
            self.message = "Installed state refreshed.".to_string();
            self.message_error = false;
            return;
        }
        if lay.sidebar.contains(x, y) {
            let rows_y = lay.sidebar.y + SIDEBAR_HEADER_H;
            if y >= rows_y {
                let row = ((y - rows_y) / SIDEBAR_ROW_H) as usize;
                if row < self.categories.len() {
                    self.set_category(row);
                    self.focus = Focus::Categories;
                }
            }
            return;
        }
        if lay.list.contains(x, y) {
            let rows_y = lay.list.y + LIST_HEADER_H;
            if y >= rows_y {
                let row = ((y - rows_y) / LIST_ROW_H) as usize;
                let idx = self.list_scroll + row;
                if idx < self.visible.len() {
                    if self.selected == idx && self.focus == Focus::List {
                        self.focus = Focus::Detail;
                    } else {
                        self.selected = idx;
                        self.focus = Focus::List;
                        self.confirm_remove = None;
                        self.message.clear();
                    }
                }
            }
            return;
        }
        if lay.detail.contains(x, y) {
            self.focus = Focus::Detail;
            if action_rect(lay.detail).contains(x, y) {
                self.activate_primary();
            }
        }
    }

    /// Poll the background job and animate the progress strip. Returns true
    /// when the desktop should redraw.
    pub fn tick(&mut self, net_on: bool) -> bool {
        let mut changed = false;
        if self.net_on != net_on {
            self.net_on = net_on;
            changed = true;
        }
        let mut done: Option<(String, String, String, JobKind, Result<(), String>)> = None;
        if let Some(job) = self.job.as_mut() {
            loop {
                match job.rx.try_recv() {
                    Ok(JobEvent::Stage(stage)) => {
                        job.stage = stage;
                        changed = true;
                    }
                    Ok(JobEvent::Line(line)) => {
                        job.lines.push_back(line);
                        while job.lines.len() > 8 {
                            job.lines.pop_front();
                        }
                        changed = true;
                    }
                    Ok(JobEvent::Done(result)) => {
                        done = Some((
                            job.app_id.clone(),
                            job.name.clone(),
                            job.command.clone(),
                            job.kind,
                            result,
                        ));
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        done = Some((
                            job.app_id.clone(),
                            job.name.clone(),
                            job.command.clone(),
                            job.kind,
                            Err("The package tool stopped without a result.".to_string()),
                        ));
                        break;
                    }
                }
            }
        }
        if let Some((id, name, command, kind, result)) = done {
            self.job = None;
            self.last_busy_paint = None;
            self.refresh_system();
            match result {
                Ok(()) => {
                    self.message_error = false;
                    match kind {
                        JobKind::Install => {
                            self.message = format!(
                                "{name} is installed. Command: {command}."
                            );
                            log_line(&format!("Rigel Store: install {id} ok"));
                        }
                        JobKind::Remove => {
                            self.message = format!("{name} is removed.");
                            log_line(&format!("Rigel Store: remove {id} ok"));
                        }
                    }
                }
                Err(err) => {
                    self.message = err.clone();
                    self.message_error = true;
                    log_line(&format!(
                        "Rigel Store: {} {id} failed: {err}",
                        kind.verb()
                    ));
                }
            }
            changed = true;
        }
        if self.job.is_some() {
            self.anim = self.anim.wrapping_add(1);
            let paint = self
                .last_busy_paint
                .map(|last| last.elapsed() >= Duration::from_millis(140))
                .unwrap_or(true);
            if paint {
                self.last_busy_paint = Some(Instant::now());
                changed = true;
            }
        }
        changed
    }

    /// Local preview state for `--render-store` (no real package work).
    pub fn preview(&mut self, query: &str, category: &str, focus_detail: bool) {
        self.query = query.to_string();
        if !category.is_empty() {
            if let Some(pos) = self
                .categories
                .iter()
                .position(|c| c.eq_ignore_ascii_case(category))
            {
                self.category = pos;
            }
        }
        self.selected = 0;
        self.list_scroll = 0;
        self.refresh_visible();
        self.focus = if focus_detail && !self.visible.is_empty() {
            Focus::Detail
        } else if !self.visible.is_empty() && !query.is_empty() {
            Focus::List
        } else {
            Focus::Search
        };
        self.open = true;
        self.message.clear();
        self.message_error = false;
        self.confirm_remove = None;
        self.refresh_system();
    }

    // -----------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------

    pub fn draw(&self, canvas: &mut Canvas, win_rect: Rect, active: bool) {
        let body = Rect::new(
            win_rect.x,
            win_rect.y + TITLE_HEIGHT,
            win_rect.w,
            win_rect.h - TITLE_HEIGHT,
        );
        canvas.fill_rect(Rect::new(body.x + 1, body.y, body.w - 2, body.h - 1), SURFACE());
        let lay = layout(win_rect, self.job.is_some());
        self.draw_search(canvas, &lay, active);
        self.draw_sidebar(canvas, &lay, active);
        self.draw_list(canvas, &lay, active);
        self.draw_detail(canvas, &lay, active);
        if let Some(job_rect) = lay.job {
            self.draw_job(canvas, job_rect);
        }
        self.draw_hint(canvas, &lay);
    }

    fn draw_search(&self, canvas: &mut Canvas, lay: &StoreLayout, active: bool) {
        let focused = active && self.focus == Focus::Search;
        let r = (RADIUS() - 2).clamp(0, 8);
        canvas.fill_round_rect(lay.search, r, FIELD());
        canvas.stroke_round_rect(lay.search, r, if focused { ACCENT() } else { HAIRLINE() });
        let clip = lay.search.inset(1, 1);
        let label = "Search: ";
        let ty = lay.search.y + (lay.search.h - 18) / 2;
        canvas.draw_text_clip(lay.search.x + 14, ty, label, MUTED(), Font::Body, clip);
        let lx = lay.search.x + 14 + text_width(label, Font::Body);
        let query_clip = Rect::new(lx, lay.search.y, (clip.right() - lx).max(0), clip.h);
        if self.query.is_empty() {
            canvas.draw_text_clip(
                lx,
                ty,
                "type to search apps, or / and Ctrl+F",
                FAINT(),
                Font::Body,
                query_clip,
            );
        } else {
            canvas.draw_text_clip(lx, ty, &self.query, TEXT(), Font::Body, query_clip);
        }
        if focused {
            let cx = lx + text_width(&self.query, Font::Body) + 1;
            if cx < query_clip.right() - 3 {
                canvas.fill_rect_clip(Rect::new(cx, ty, 2, 18), query_clip, ACCENT());
            }
        }
        // Refresh is a quiet secondary rectangle: hairline border, white text.
        canvas.fill_round_rect(lay.refresh, r, PANEL());
        canvas.stroke_round_rect(lay.refresh, r, HAIRLINE());
        canvas.draw_text_center(
            lay.refresh.x + lay.refresh.w / 2,
            lay.refresh.y + (lay.refresh.h - 18) / 2,
            "Refresh",
            TEXT(),
            Font::Body,
            lay.refresh,
        );
    }

    fn draw_sidebar(&self, canvas: &mut Canvas, lay: &StoreLayout, active: bool) {
        let _ = active;
        let area = lay.sidebar;
        let r = RADIUS().clamp(0, 14);
        canvas.fill_round_rect(area, r, FIELD());
        canvas.stroke_round_rect(area, r, HAIRLINE());
        let clip = area.inset(1, 1);
        // Section header with one hairline under it.
        canvas.draw_text_clip(area.x + 16, area.y + 11, "CATEGORIES", FAINT(), Font::Body, clip);
        canvas.fill_rect_clip(
            Rect::new(area.x, area.y + SIDEBAR_HEADER_H - 1, area.w, 1),
            clip,
            HAIRLINE(),
        );
        let rows_y = area.y + SIDEBAR_HEADER_H;
        for (idx, name) in self.categories.iter().enumerate() {
            let ry = rows_y + idx as i32 * SIDEBAR_ROW_H;
            if ry + SIDEBAR_ROW_H > area.bottom() {
                break;
            }
            let row = Rect::new(area.x + 8, ry + 1, area.w - 16, SIDEBAR_ROW_H - 2);
            let chosen = idx == self.category;
            // Selected category: accent fill with ink text.
            if chosen {
                canvas.fill_round_rect_clip(row, clip, (r - 3).clamp(0, 8), ACCENT());
            }
            let count = if idx == 0 {
                catalogue().apps.len()
            } else {
                catalogue().category_count(name)
            };
            let ty = ry + (SIDEBAR_ROW_H - 18) / 2;
            canvas.draw_text_clip(
                row.x + 8,
                ty,
                name,
                if chosen { INK() } else { TEXT() },
                Font::Body,
                clip,
            );
            canvas.draw_text_right(
                row.right() - 8,
                ty,
                &count.to_string(),
                if chosen { INK() } else { FAINT() },
                Font::Body,
                clip,
            );
        }
        // Quiet privacy note at the bottom of the sidebar when there is room.
        let note_y = area.bottom() - 78;
        if note_y > rows_y + self.categories.len() as i32 * SIDEBAR_ROW_H + 16 {
            let note_clip = Rect::new(area.x + 16, note_y, area.w - 32, 66);
            canvas.fill_rect_clip(Rect::new(note_clip.x, note_y - 12, note_clip.w, 1), clip, HAIRLINE());
            canvas.draw_text_clip(note_clip.x, note_y, "Local only.", FAINT(), Font::Body, note_clip);
            canvas.draw_text_clip(note_clip.x, note_y + 20, "No account.", FAINT(), Font::Body, note_clip);
            canvas.draw_text_clip(note_clip.x, note_y + 40, "No ratings.", FAINT(), Font::Body, note_clip);
        }
    }

    fn draw_list(&self, canvas: &mut Canvas, lay: &StoreLayout, active: bool) {
        let _ = active;
        let area = lay.list;
        let r = RADIUS().clamp(0, 14);
        canvas.fill_round_rect(area, r, FIELD());
        canvas.stroke_round_rect(area, r, HAIRLINE());
        let clip = area.inset(1, 1);
        // Section header with one hairline under it.
        let header = format!("APPS ({})", self.visible.len());
        canvas.draw_text_clip(area.x + 16, area.y + 11, &header, FAINT(), Font::Body, clip);
        canvas.fill_rect_clip(
            Rect::new(area.x, area.y + LIST_HEADER_H - 1, area.w, 1),
            clip,
            HAIRLINE(),
        );
        let rows_y = area.y + LIST_HEADER_H;
        let rows = lay.list_rows();
        if self.visible.is_empty() {
            canvas.draw_text_clip(
                area.x + 16,
                rows_y + 16,
                "No apps match.",
                MUTED(),
                Font::Body,
                clip,
            );
            canvas.draw_text_clip(
                area.x + 16,
                rows_y + 40,
                "Esc clears the search.",
                FAINT(),
                Font::Body,
                clip,
            );
            return;
        }
        let start = self.list_scroll;
        for (row, idx) in self.visible.iter().enumerate().skip(start).take(rows) {
            let Some(app) = catalogue().apps.get(*idx) else {
                continue;
            };
            let ry = rows_y + (row - start) as i32 * LIST_ROW_H;
            let row_rect = Rect::new(area.x + 8, ry + 2, area.w - 20, LIST_ROW_H - 4);
            let selected = row == self.selected;
            // Selected app: accent rounded row with ink text.
            if selected {
                canvas.fill_round_rect_clip(row_rect, clip, (r - 3).clamp(0, 8), ACCENT());
            }
            let primary = if selected { INK() } else { TEXT() };
            let secondary = if selected { INK() } else { MUTED() };
            let installed = self.installed.has(app);
            let installed_w = if installed {
                text_width("Installed", Font::Body) + 14
            } else {
                0
            };
            let name_x = row_rect.x + 12;
            let name_w = (row_rect.w - 24 - installed_w).max(40);
            let name_clip = Rect::new(name_x, row_rect.y, name_w, row_rect.h);
            canvas.draw_text_clip(
                name_x,
                ry + 6,
                &app.name,
                primary,
                Font::Title,
                name_clip,
            );
            if installed {
                canvas.draw_text_right(
                    row_rect.right() - 12,
                    ry + 9,
                    "Installed",
                    secondary,
                    Font::Body,
                    Rect::new(row_rect.x, clip.y, row_rect.w, clip.h),
                );
            }
            let badge = if (row_rect.w - 24) >= 28 * char_width(Font::Body) {
                app.badge()
            } else {
                app.badge_short()
            };
            let meta = if app.source == Source::ComingSoon {
                format!("{badge} · Coming soon")
            } else {
                format!("{badge} · {}", app.section)
            };
            canvas.draw_text_clip(
                row_rect.x + 12,
                ry + 28,
                &meta,
                secondary,
                Font::Body,
                Rect::new(row_rect.x + 12, clip.y, row_rect.w - 24, clip.h),
            );
        }
        // Quiet scroll marker when there are more apps than fit.
        if self.visible.len() > rows {
            let track = Rect::new(area.right() - 10, rows_y + 2, 3, rows as i32 * LIST_ROW_H - 8);
            canvas.fill_rect_clip(track, clip, HAIRLINE());
            let max_scroll = self.visible.len().saturating_sub(rows).max(1);
            let thumb_h = ((rows * track.h as usize) / self.visible.len()).max(12) as i32;
            let max_top = (track.h - thumb_h).max(0);
            let top = track.y + ((self.list_scroll.min(max_scroll) as i32 * max_top) / max_scroll as i32);
            canvas.fill_round_rect_clip(Rect::new(track.x, top, 3, thumb_h), clip, 2, ACCENT());
        }
    }

    fn draw_detail(&self, canvas: &mut Canvas, lay: &StoreLayout, active: bool) {
        let area = lay.detail;
        let r = RADIUS().clamp(0, 14);
        canvas.fill_round_rect(area, r, FIELD());
        canvas.stroke_round_rect(area, r, HAIRLINE());
        let clip = area.inset(1, 1);
        let Some(app) = self.selected_entry() else {
            canvas.draw_text_clip(
                area.x + 20,
                area.y + 22,
                "Select an app from the list.",
                MUTED(),
                Font::Body,
                clip,
            );
            return;
        };
        let installed = self.installed.has(app);
        let di = Rect::new(area.x + 20, area.y + 18, area.w - 40, area.h - 36);
        let action = action_rect(area);
        let msg_rect = Rect::new(di.x, action.y - 48, di.w, 42);
        let top_clip = Rect::new(di.x, di.y, di.w, (msg_rect.y - di.y - 6).max(24));
        let cw = char_width(Font::Body).max(1);
        let max_chars = (di.w / cw).max(8) as usize;
        let mut y = di.y;

        // App name is the detail heading: same mono, 24 px bold.
        canvas.draw_text_clip(di.x, y, &app.name, TEXT(), Font::Heading, top_clip);
        y += 34;

        // Quiet rectangular tags. Written in Rust is inverted; the rest use
        // hairline outlines, so no coloured pills remain.
        let mut x = di.x;
        if app.rust {
            x = draw_tag(canvas, x, y, "Written in Rust", INK(), ACCENT(), ACCENT(), top_clip);
        } else {
            x = draw_tag(canvas, x, y, "Standard app", TEXT(), PANEL(), HAIRLINE(), top_clip);
        }
        x = draw_tag(
            canvas,
            x,
            y,
            if app.open_source { "Open source" } else { "Proprietary" },
            if app.open_source { MUTED() } else { TEXT() },
            PANEL(),
            if app.open_source { ACCENT() } else { HAIRLINE_STRONG() },
            top_clip,
        );
        if installed {
            let label = match app.source {
                Source::Setup => "Installed by Setup",
                _ => "Installed",
            };
            let _ = draw_tag(canvas, x, y, label, ACCENT(), FIELD(), ACCENT(), top_clip);
        }
        y += 32;

        // Description.
        let desc_lines = wrap_text(&app.description, max_chars);
        for line in desc_lines.iter().take(3) {
            if y + 18 > top_clip.bottom() {
                break;
            }
            canvas.draw_text_clip(di.x, y, line, TEXT(), Font::Body, top_clip);
            y += 19;
        }
        y += 4;
        if y + 8 < top_clip.bottom() {
            canvas.fill_rect_clip(Rect::new(di.x, y, di.w, 1), top_clip, HAIRLINE());
        }
        y += 8;

        // Plain facts: muted label column, white value column, aligned rows.
        let mut source_text = app.source.label().to_string();
        if app.source == Source::Aur && self.aur.is_some() {
            source_text = format!("AUR (helper: {})", self.aur.as_deref().unwrap_or("yay"));
        }
        draw_field(canvas, di, top_clip, cw, "Source", &source_text, &mut y);
        draw_field(
            canvas,
            di,
            top_clip,
            cw,
            "Category",
            &format!("{} / {}", app.category, app.section),
            &mut y,
        );
        if app.package != "-" {
            draw_field(canvas, di, top_clip, cw, "Package", &app.package, &mut y);
        }
        draw_field(canvas, di, top_clip, cw, "Command", &app.command, &mut y);
        // Licence can be long: wrap it instead of cutting it off silently.
        if y + 18 <= top_clip.bottom() {
            canvas.draw_text_clip(di.x, y, "Licence", MUTED(), Font::Body, top_clip);
            let vx = di.x + 9 * cw;
            let vclip = Rect::new(vx, top_clip.y, di.right() - vx, top_clip.h);
            let value_chars = ((di.right() - vx) / cw).max(8) as usize;
            let lic_lines = wrap_text(&app.license, value_chars);
            for line in lic_lines.iter().take(2) {
                if y + 18 > top_clip.bottom() {
                    break;
                }
                canvas.draw_text_clip(vx, y, line, TEXT(), Font::Body, vclip);
                y += 19;
            }
        }
        draw_field(
            canvas,
            di,
            top_clip,
            cw,
            "State",
            state_text(app, &self.installed),
            &mut y,
        );
        y += 2;

        // Notes use words, not colour: warnings are white, quiet notes muted.
        let mut notes: Vec<(String, u32)> = Vec::new();
        match app.source {
            Source::Aur if !installed && self.aur.is_none() => notes.push((
                "Needs AUR helper. Install yay or paru in the Terminal first.".to_string(),
                TEXT(),
            )),
            Source::Flatpak if !installed && !self.flatpak => notes.push((
                "Needs Flatpak. Install flatpak first.".to_string(),
                TEXT(),
            )),
            Source::Setup => notes.push((
                "Installed and signed in by you through Rigel Setup. Rigel never stores keys or tokens."
                    .to_string(),
                MUTED(),
            )),
            Source::ComingSoon => notes.push((
                "Rigel Browser is not installable yet. It will use the Servo engine.".to_string(),
                TEXT(),
            )),
            Source::Arch | Source::Aur | Source::Flatpak if !installed && !self.net_on => {
                notes.push((NETWORK_NOTE.to_string(), TEXT()));
            }
            _ => {}
        }
        if app.rust {
            notes.push((
                "Rigel picks Rust apps first when a real one exists.".to_string(),
                MUTED(),
            ));
        } else {
            notes.push((
                "Standard app: no Rust app covers this yet, so Rigel falls back to the normal version."
                    .to_string(),
                MUTED(),
            ));
        }
        if !notes.is_empty() && y + 6 < top_clip.bottom() {
            canvas.fill_rect_clip(Rect::new(di.x, y, di.w, 1), top_clip, HAIRLINE());
            y += 8;
        }
        for (note, color) in notes {
            for line in wrap_text(&note, max_chars).into_iter().take(2) {
                if y + 18 > top_clip.bottom() {
                    break;
                }
                canvas.draw_text_clip(di.x, y, &line, color, Font::Body, top_clip);
                y += 19;
            }
            y += 2;
        }

        // Message area above the action button. Errors and confirmations are
        // distinguished by wording, not colour.
        if !self.message.is_empty() {
            let color = if self.message_error { ERROR() } else { ACCENT() };
            let mclip = Rect::new(msg_rect.x, msg_rect.y, msg_rect.w, msg_rect.h);
            let lines = wrap_text(&self.message, (msg_rect.w / cw).max(8) as usize);
            for (i, line) in lines.iter().take(2).enumerate() {
                canvas.draw_text_clip(msg_rect.x, msg_rect.y + i as i32 * 20, line, color, Font::Body, mclip);
            }
        }

        // Primary action: accent-filled rounded button; muted when disabled.
        let primary = self.primary_for(app);
        let enabled = primary.kind != PrimaryKind::Disabled;
        let (bg, fg, border) = if enabled {
            (ACCENT(), INK(), ACCENT())
        } else {
            (PANEL(), DISABLED(), HAIRLINE())
        };
        let _ = active;
        canvas.fill_round_rect(action, RADIUS().clamp(0, 12), bg);
        canvas.stroke_round_rect(action, RADIUS().clamp(0, 12), border);
        canvas.draw_text_center(
            action.x + action.w / 2,
            action.y + (action.h - 18) / 2,
            &primary.label,
            fg,
            Font::Body,
            action,
        );
    }

    fn draw_job(&self, canvas: &mut Canvas, area: Rect) {
        let Some(job) = self.job.as_ref() else {
            return;
        };
        let r = RADIUS().clamp(0, 14);
        canvas.fill_round_rect(area, r, PANEL());
        canvas.stroke_round_rect(area, r, HAIRLINE());
        let clip = area.inset(1, 1);
        let secs = job.started.elapsed().as_secs();
        let dots = ".".repeat((self.anim % 4) as usize);
        let top = format!("{}: {} ({secs}s){dots}", job.kind.verb(), job.stage);
        canvas.draw_text_clip(area.x + 16, area.y + 9, &top, ACCENT(), Font::Body, clip);
        // Indeterminate progress bar: real work is running, no fake percentage.
        let bar = Rect::new(area.x + 16, area.y + 34, area.w - 32, 3);
        canvas.fill_rect_clip(bar, clip, HAIRLINE());
        let seg_w = (bar.w / 5).max(24);
        let span = (bar.w - seg_w).max(1);
        let pos = ((job.started.elapsed().as_millis() as i32) / 12) % (span + seg_w);
        let seg_x = bar.x + (pos - seg_w).clamp(0, span);
        let seg_w2 = (bar.right() - seg_x).min(seg_w);
        canvas.fill_round_rect_clip(Rect::new(seg_x, bar.y, seg_w2, bar.h), clip, 2, ACCENT());
        let detail = job.last_line();
        if !detail.is_empty() {
            canvas.draw_text_clip(area.x + 16, area.y + 42, &detail, MUTED(), Font::Body, clip);
        } else {
            canvas.draw_text_clip(
                area.x + 16,
                area.y + 42,
                &format!("Using real package tools for {}.", job.package),
                FAINT(),
                Font::Body,
                clip,
            );
        }
    }

    fn draw_hint(&self, canvas: &mut Canvas, lay: &StoreLayout) {
        let hint = lay.hint;
        let left = "Type: search  Tab: panes  Enter: act  Esc: back";
        let left_clip = if hint.w > 900 {
            Rect::new(hint.x, hint.y, hint.w - 380, hint.h)
        } else {
            hint
        };
        canvas.draw_text_clip(hint.x, hint.y + 1, left, FAINT(), Font::Body, left_clip);
        if hint.w > 900 {
            canvas.draw_text_right(
                hint.right(),
                hint.y + 1,
                "Local only. No account. No telemetry.",
                FAINT(),
                Font::Body,
                hint,
            );
        }
    }
}

fn draw_field(
    canvas: &mut Canvas,
    di: Rect,
    top_clip: Rect,
    cw: i32,
    label: &str,
    value: &str,
    y: &mut i32,
) {
    if *y + 18 > top_clip.bottom() {
        return;
    }
    canvas.draw_text_clip(di.x, *y, label, MUTED(), Font::Body, top_clip);
    let vx = di.x + 9 * cw;
    let vclip = Rect::new(vx, top_clip.y, di.right() - vx, top_clip.h);
    canvas.draw_text_clip(vx, *y, value, TEXT(), Font::Body, vclip);
    *y += 19;
}

/// A rounded tag: strong tags use the accent fill, quiet tags a hairline.
fn draw_tag(
    canvas: &mut Canvas,
    x: i32,
    y: i32,
    text: &str,
    fg: u32,
    bg: u32,
    border: u32,
    clip: Rect,
) -> i32 {
    let w = text_width(text, Font::Body) + 16;
    let rect = Rect::new(x, y, w, 24);
    let r = RADIUS().clamp(0, 12);
    canvas.fill_round_rect_clip(rect, clip, r, bg);
    canvas.stroke_round_rect(rect, r, border);
    canvas.draw_text_clip(x + 8, y + 3, text, fg, Font::Body, clip);
    x + w + 8
}

fn wrap_text(text: &str, max_chars: usize) -> Vec<String> {
    let max_chars = max_chars.max(4);
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let word_len = word.chars().count();
        if word_len > max_chars {
            if !line.is_empty() {
                out.push(std::mem::take(&mut line));
            }
            for ch in word.chars() {
                if line.chars().count() >= max_chars {
                    out.push(std::mem::take(&mut line));
                }
                line.push(ch);
            }
            continue;
        }
        let extra = if line.is_empty() { 0 } else { 1 };
        if line.chars().count() + extra + word_len > max_chars {
            out.push(std::mem::take(&mut line));
            line.push_str(word);
        } else {
            if extra == 1 {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    if !line.is_empty() || out.is_empty() {
        out.push(line);
    }
    out
}

// ---------------------------------------------------------------------------
// Layout geometry
// ---------------------------------------------------------------------------

const SIDEBAR_HEADER_H: i32 = 40;
const LIST_HEADER_H: i32 = 40;
const SIDEBAR_ROW_H: i32 = 30;
const LIST_ROW_H: i32 = 50;
const STORE_PAD_X: i32 = 20;
const STORE_PAD_Y: i32 = 16;
const STORE_GAP: i32 = 16;
const JOB_H: i32 = 58;

struct StoreLayout {
    search: Rect,
    refresh: Rect,
    sidebar: Rect,
    list: Rect,
    detail: Rect,
    job: Option<Rect>,
    hint: Rect,
}

impl StoreLayout {
    fn list_rows(&self) -> usize {
        let rows_y = self.list.y + LIST_HEADER_H;
        (((self.list.bottom() - 6 - rows_y).max(0)) / LIST_ROW_H).max(1) as usize
    }
}

fn layout(win_rect: Rect, busy: bool) -> StoreLayout {
    let body = Rect::new(
        win_rect.x,
        win_rect.y + TITLE_HEIGHT,
        win_rect.w,
        win_rect.h - TITLE_HEIGHT,
    );
    let inner = body.inset(STORE_PAD_X, STORE_PAD_Y);
    let header_h = 36;
    let refresh_w = 92;
    let search = Rect::new(inner.x, inner.y, (inner.w - refresh_w - 8).max(80), header_h);
    let refresh = Rect::new(search.right() + 8, inner.y, refresh_w, header_h);
    let hint = Rect::new(
        inner.x,
        inner.bottom() - 18,
        (inner.w - 4).max(40),
        18,
    );
    let job = if busy {
        Some(Rect::new(inner.x, hint.y - 12 - JOB_H, inner.w, JOB_H))
    } else {
        None
    };
    let below_header = 16;
    let content_y = search.bottom() + below_header;
    let content_bottom = if busy {
        job.map(|r| r.y - 10).unwrap_or(hint.y - 12)
    } else {
        hint.y - 12
    };
    let content_h = (content_bottom - content_y).max(120);
    let sidebar_w = (inner.w * 18 / 100).clamp(128, 184);
    let list_w = (inner.w * 30 / 100).clamp(220, 330);
    let sidebar = Rect::new(inner.x, content_y, sidebar_w, content_h);
    let list = Rect::new(sidebar.right() + STORE_GAP, content_y, list_w, content_h);
    let detail_x = list.right() + STORE_GAP;
    let detail = Rect::new(
        detail_x,
        content_y,
        (inner.right() - detail_x).max(160),
        content_h,
    );
    StoreLayout {
        search,
        refresh,
        sidebar,
        list,
        detail,
        job,
        hint,
    }
}

fn action_rect(detail: Rect) -> Rect {
    Rect::new(
        detail.x + 20,
        detail.bottom() - 18 - 40,
        detail.w - 40,
        40,
    )
}

// ---------------------------------------------------------------------------
// `rigel-store` command line (rigel-desktop --store-cli ...)
// ---------------------------------------------------------------------------

fn print_entry_line(app: &AppEntry, installed: &InstalledState) {
    let state = if installed.has(app) { " [installed]" } else { "" };
    println!(
        "{} | {} / {} | {} | {}{}",
        app.name,
        app.category,
        app.section,
        app.source.short(),
        app.description,
        state
    );
}

fn resolve<'a>(cat: &'a Catalogue, target: &str) -> Result<&'a AppEntry, String> {
    if let Some(idx) = cat.find(target) {
        return Ok(&cat.apps[idx]);
    }
    let found = cat.search(target, None);
    if found.len() == 1 {
        return Ok(&cat.apps[found[0]]);
    }
    if found.len() > 1 {
        let names: Vec<&str> = found
            .iter()
            .take(6)
            .map(|idx| cat.apps[*idx].name.as_str())
            .collect();
        return Err(format!(
            "'{target}' matches more than one app ({}). Use the app id.",
            names.join(", ")
        ));
    }
    Err(format!("Unknown app '{target}'. Try: rigel-store search {target}"))
}

fn usage() {
    println!("Rigel Store - a local, private app catalogue for Rigel.");
    println!("Usage:");
    println!("  rigel-store                         open the Store window in the desktop");
    println!("  rigel-store list [category]         list catalogue apps");
    println!("  rigel-store search QUERY            search names, commands and descriptions");
    println!("  rigel-store info APP                show details for an app id, package or name");
    println!("  rigel-store installed               list installed catalogue apps");
    println!("  rigel-store install APP...          install with real pacman (or AUR helper / Flatpak)");
    println!("  rigel-store remove APP...           remove with pacman -Rns --noconfirm (or helper / Flatpak)");
    println!("  rigel-store --help                  show this help");
    println!();
    println!("Coding apps install with pacman -S --noconfirm --needed <pkg> from the official Arch repos.");
    println!("AUR apps need yay or paru already installed. Flatpak apps need flatpak installed.");
    println!("Claude Code and Codex are installed by the Rigel Setup wizard (run rigel-setup).");
}

fn print_info(app: &AppEntry, installed: &InstalledState) {
    println!("Name: {}", app.name);
    println!("ID: {}", app.id);
    println!("Description: {}", app.description);
    println!("Category: {} / {}", app.category, app.section);
    println!("Source: {}", app.source.label());
    if app.package != "-" {
        println!("Package: {}", app.package);
    }
    println!("Command: {}", app.command);
    println!("Badge: {}", app.badge());
    println!("Open source: {}", if app.open_source { "yes" } else { "no" });
    println!("Licence: {}", app.license);
    println!("Installed: {}", if installed.has(app) { "yes" } else { "no" });
    println!("State: {}", state_text(app, installed));
    if app.rust {
        println!("Rigel note: Rust app. Rigel picks Rust apps first when a real one exists.");
    } else {
        println!("Rigel note: Standard app. No Rust app covers this yet, so Rigel falls back to the normal version.");
    }
    match app.source {
        Source::Aur => {
            if aur_helper().is_some() {
                println!("Note: installs with the AUR helper already installed on this system.");
            } else {
                println!("Note: needs an AUR helper (yay or paru) first. Nothing was installed.");
            }
        }
        Source::Flatpak => {
            if command_exists("flatpak") {
                println!("Note: installs with flatpak from Flathub.");
            } else {
                println!("Note: Flatpak is not installed on this system. Nothing was installed.");
            }
        }
        Source::Setup => {
            println!("Note: Claude Code and Codex are installed and signed in through Rigel Setup (rigel-setup).");
        }
        Source::ComingSoon => {
            println!("Note: Rigel Browser is coming soon on Servo and cannot be installed yet.");
        }
        Source::Arch => {}
    }
}

pub fn run_store_cli(args: &[String]) -> i32 {
    // Restore the default SIGPIPE behaviour so `rigel-store list | head` exits
    // quietly instead of panicking on a broken stdout pipe.
    unsafe {
        signal(13, 0);
    }
    let cat = catalogue();
    let Some(cmd) = args.first().map(|s| s.as_str()) else {
        usage();
        return 0;
    };
    match cmd {
        "-h" | "--help" | "help" => {
            usage();
            0
        }
        "list" => {
            let installed = InstalledState::refresh();
            let wanted = args.get(1).map(|s| s.as_str());
            let rows: Vec<&AppEntry> = cat
                .apps
                .iter()
                .filter(|app| match wanted {
                    None => true,
                    Some(value) => {
                        value.eq_ignore_ascii_case("all") || app.category.eq_ignore_ascii_case(value)
                    }
                })
                .collect();
            if rows.is_empty() {
                if let Some(value) = wanted {
                    eprintln!(
                        "Unknown category '{value}'. Categories: Coding, Browsers, Privacy, Media, Office, Utilities."
                    );
                    return 2;
                }
            }
            for app in rows {
                print_entry_line(app, &installed);
            }
            0
        }
        "search" => {
            if args.len() < 2 {
                eprintln!("rigel-store search: missing query");
                return 2;
            }
            let query = args[1..].join(" ");
            let installed = InstalledState::refresh();
            let found = cat.search(&query, None);
            if found.is_empty() {
                println!("No apps match '{query}'.");
                return 0;
            }
            for idx in found {
                print_entry_line(&cat.apps[idx], &installed);
            }
            0
        }
        "installed" => {
            let installed = InstalledState::refresh();
            let rows: Vec<&AppEntry> = cat.apps.iter().filter(|app| installed.has(app)).collect();
            if rows.is_empty() {
                println!("No catalogue apps are installed.");
                return 0;
            }
            for app in rows {
                print_entry_line(app, &installed);
            }
            0
        }
        "info" | "show" => {
            if args.len() < 2 {
                eprintln!("rigel-store info: missing app id or name");
                return 2;
            }
            let installed = InstalledState::refresh();
            match resolve(cat, &args[1..].join(" ")) {
                Ok(app) => {
                    print_info(app, &installed);
                    0
                }
                Err(err) => {
                    eprintln!("rigel-store: {err}");
                    2
                }
            }
        }
        "install" | "add" => {
            if args.len() < 2 {
                eprintln!("rigel-store install: missing app id or package");
                return 2;
            }
            let mut code = 0;
            for target in &args[1..] {
                let app = match resolve(cat, target) {
                    Ok(app) => app,
                    Err(err) => {
                        eprintln!("rigel-store: {err}");
                        return 2;
                    }
                };
                match app.source {
                    Source::Setup => {
                        println!(
                            "{} is installed by the Rigel Setup wizard. Run rigel-setup.",
                            app.name
                        );
                        continue;
                    }
                    Source::ComingSoon => {
                        eprintln!(
                            "rigel-store: {} is coming soon and cannot be installed yet.",
                            app.name
                        );
                        code = 1;
                        continue;
                    }
                    _ => {}
                }
                if package_installed_for(app) {
                    println!("{} is already installed.", app.name);
                    continue;
                }
                match app.source {
                    Source::Aur if aur_helper().is_none() => {
                        eprintln!(
                            "rigel-store: {} needs an AUR helper. Install yay or paru in the Terminal first. Nothing was installed.",
                            app.name
                        );
                        code = 1;
                        continue;
                    }
                    Source::Flatpak if !command_exists("flatpak") => {
                        eprintln!(
                            "rigel-store: {} needs Flatpak. Install flatpak first. Nothing was installed.",
                            app.name
                        );
                        code = 1;
                        continue;
                    }
                    _ => {}
                }
                if !network_is_on() {
                    eprintln!("rigel-store: network is off, turn it on with rigel-net on");
                    return 1;
                }
                println!("Installing {} ({})...", app.name, app.badge());
                match run_job_sync(app.clone(), JobKind::Install) {
                    Ok(()) => {
                        println!("Installed {}. Command: {}", app.name, app.command);
                    }
                    Err(err) => {
                        eprintln!("rigel-store: install failed: {err}");
                        code = 1;
                        break;
                    }
                }
            }
            code
        }
        "remove" | "uninstall" => {
            if args.len() < 2 {
                eprintln!("rigel-store remove: missing app id or package");
                return 2;
            }
            let mut code = 0;
            for target in &args[1..] {
                let app = match resolve(cat, target) {
                    Ok(app) => app,
                    Err(err) => {
                        eprintln!("rigel-store: {err}");
                        return 2;
                    }
                };
                match app.source {
                    Source::Setup => {
                        eprintln!(
                            "rigel-store: {} is managed by Rigel Setup and npm, not pacman. Remove it in the Terminal (npm uninstall -g --prefix ~/.local) if you no longer want it.",
                            app.name
                        );
                        code = 1;
                        continue;
                    }
                    Source::ComingSoon => {
                        eprintln!("rigel-store: {} is not installed.", app.name);
                        code = 1;
                        continue;
                    }
                    _ => {}
                }
                if !package_installed_for(app) {
                    eprintln!("rigel-store: {} is not installed.", app.name);
                    code = 1;
                    continue;
                }
                match app.source {
                    Source::Aur if aur_helper().is_none() => {
                        eprintln!(
                            "rigel-store: {} needs an AUR helper to remove it. Install yay or paru first.",
                            app.name
                        );
                        code = 1;
                        continue;
                    }
                    Source::Flatpak if !command_exists("flatpak") => {
                        eprintln!("rigel-store: {} needs Flatpak to remove it.", app.name);
                        code = 1;
                        continue;
                    }
                    _ => {}
                }
                println!("Removing {}...", app.name);
                match run_job_sync(app.clone(), JobKind::Remove) {
                    Ok(()) => println!("Removed {}.", app.name),
                    Err(err) => {
                        eprintln!("rigel-store: remove failed: {err}");
                        code = 1;
                        break;
                    }
                }
            }
            code
        }
        other => {
            eprintln!("rigel-store: unknown command '{other}' (try --help)");
            2
        }
    }
}

fn package_installed_for(app: &AppEntry) -> bool {
    match app.source {
        Source::Arch | Source::Aur => package_installed(&app.package),
        Source::Flatpak => Command::new("flatpak")
            .args(["info", &app.package])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false),
        Source::Setup => setup_agent_installed(&app.package),
        Source::ComingSoon => false,
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn required_ids() -> Vec<&'static str> {
        vec![
            "zed", "lapce", "helix", "neovim", "vscodium", "vscode", "alacritty", "kitty",
            "wezterm", "ghostty", "lazygit", "gitui", "github-cli", "ripgrep", "fd", "bat",
            "fzf", "zellij", "starship", "bottom", "just", "mise", "rustup", "go", "nodejs",
            "python", "bun", "deno", "sqlite", "pgcli", "lazydocker", "podman", "distrobox",
            "claude-code", "codex", "firefox", "rigel-browser",
        ]
    }

    #[test]
    fn compiled_catalogue_is_valid() {
        let cat = Catalogue::parse(CATALOGUE_TSV).expect("compiled catalogue must parse");
        assert!(!cat.apps.is_empty());
        let mut seen = HashSet::new();
        for app in &cat.apps {
            assert!(seen.insert(app.id.clone()), "duplicate id {}", app.id);
            assert!(CATEGORIES.contains(&app.category.as_str()));
            assert!(!app.name.is_empty());
            assert!(!app.description.is_empty());
            assert!(app.description.chars().count() <= 120);
            assert!(!app.command.is_empty());
            assert!(!app.license.is_empty());
            match app.source {
                Source::Arch | Source::Aur => {
                    assert!(app.package != "-");
                    assert!(!app.package.contains(char::is_whitespace));
                }
                Source::Flatpak => assert!(app.package.contains('.')),
                Source::Setup => assert!(app.package != "-"),
                Source::ComingSoon => assert_eq!(app.package, "-"),
            }
            if app.category == "Coding" {
                assert!(CODING_SECTIONS.contains(&app.section.as_str()));
            }
            assert_eq!(app.badge(), if app.rust { "Written in Rust" } else { "Standard app" });
        }
        for id in required_ids() {
            assert!(cat.apps.iter().any(|app| app.id == id), "missing required app {id}");
        }
    }

    #[test]
    fn rust_and_standard_badges_are_honest() {
        let cat = Catalogue::parse(CATALOGUE_TSV).unwrap();
        let get = |id: &str| cat.apps.iter().find(|a| a.id == id).unwrap();
        for id in ["ripgrep", "zed", "helix", "alacritty", "zellij", "starship", "gitui", "codex", "deno", "rustup"] {
            assert!(get(id).rust, "{id} should be marked Written in Rust");
        }
        for id in ["firefox", "vscode", "kitty", "neovim", "lazygit", "fzf", "go", "nodejs", "python", "claude-code", "sqlite", "podman"] {
            assert!(!get(id).rust, "{id} should be marked Standard app");
            assert_eq!(get(id).badge(), "Standard app");
        }
        assert!(!get("vscode").open_source);
        assert!(!get("claude-code").open_source);
    }

    #[test]
    fn browsers_include_normal_firefox_and_servo_rigel_browser() {
        let cat = Catalogue::parse(CATALOGUE_TSV).unwrap();
        let browsers = cat.search("", Some("Browsers"));
        let names: Vec<&str> = browsers.iter().map(|i| cat.apps[*i].name.as_str()).collect();
        assert!(names.contains(&"Firefox"));
        assert!(names.contains(&"Rigel Browser"));
        let rigel = cat.apps.iter().find(|a| a.id == "rigel-browser").unwrap();
        assert_eq!(rigel.source, Source::ComingSoon);
        assert_eq!(rigel.rust, true);
        assert_eq!(rigel.command, "rigel-browser");
        assert!(rigel.description.to_lowercase().contains("coming soon"));
        assert!(rigel.description.to_lowercase().contains("servo"));
    }

    #[test]
    fn agents_link_to_setup_wizard() {
        let cat = Catalogue::parse(CATALOGUE_TSV).unwrap();
        for id in ["claude-code", "codex"] {
            let app = cat.apps.iter().find(|a| a.id == id).unwrap();
            assert_eq!(app.source, Source::Setup);
            assert_eq!(app.category, "Coding");
            assert_eq!(app.section, "Agents");
        }
    }

    #[test]
    fn search_is_case_insensitive_and_multi_word() {
        let cat = Catalogue::parse(CATALOGUE_TSV).unwrap();
        let upper = cat.search("RIPGREP", None);
        let lower = cat.search("ripgrep", None);
        assert_eq!(upper, lower);
        assert_eq!(cat.apps[upper[0]].id, "ripgrep");
        let both = cat.search("terminal rust", None);
        assert!(both.iter().any(|i| cat.apps[*i].id == "alacritty"));
        assert!(both.iter().all(|i| {
            let hay = cat.apps[*i].haystack();
            hay.contains("terminal") && hay.contains("rust")
        }));
        assert!(cat.search("zzzz-no-such-app", None).is_empty());
    }

    #[test]
    fn search_respects_category_filter() {
        let cat = Catalogue::parse(CATALOGUE_TSV).unwrap();
        let all_fast_hits = cat.search("fast", None);
        let fast_in_browsers = cat.search("fast", Some("Browsers"));
        assert!(fast_in_browsers.len() < all_fast_hits.len());
        assert!(fast_in_browsers.iter().all(|i| cat.apps[*i].category == "Browsers"));
        let browser_hits = cat.search("browser", Some("Browsers"));
        assert!(browser_hits.iter().all(|i| cat.apps[*i].category == "Browsers"));
        assert!(fast_in_browsers.iter().any(|i| cat.apps[*i].id == "firefox"));
        assert!(browser_hits.iter().any(|i| cat.apps[*i].id == "firefox"));
        assert!(browser_hits.iter().any(|i| cat.apps[*i].id == "rigel-browser"));
        let coding = cat.search("", Some("Coding"));
        assert!(coding.iter().all(|i| cat.apps[*i].category == "Coding"));
        assert_eq!(coding.len(), cat.category_count("Coding"));
        assert_eq!(cat.search("", None).len(), cat.apps.len());
    }

    #[test]
    fn rust_first_order_is_kept_inside_coding_sections() {
        let cat = Catalogue::parse(CATALOGUE_TSV).unwrap();
        let coding = cat.search("", Some("Coding"));
        let mut seen_standard: HashSet<&str> = HashSet::new();
        for idx in coding {
            let app = &cat.apps[idx];
            // Agents are two different agents, not alternative picks.
            if app.section == "Agents" {
                continue;
            }
            if !app.rust {
                seen_standard.insert(app.section.as_str());
            } else if seen_standard.contains(app.section.as_str()) {
                panic!(
                    "Rust app {} appears after a standard app in Coding / {}",
                    app.id, app.section
                );
            }
        }
        // At least the editors and terminals sections have a real Rust pick.
        let editors: Vec<&AppEntry> = cat
            .apps
            .iter()
            .filter(|a| a.category == "Coding" && a.section == "Editors")
            .collect();
        assert!(editors.first().map(|a| a.rust).unwrap_or(false));
        let terminals: Vec<&AppEntry> = cat
            .apps
            .iter()
            .filter(|a| a.category == "Coding" && a.section == "Terminals")
            .collect();
        assert!(terminals.first().map(|a| a.rust).unwrap_or(false));
    }

    #[test]
    fn find_accepts_id_package_name_and_command() {
        let cat = Catalogue::parse(CATALOGUE_TSV).unwrap();
        assert_eq!(cat.find("ripgrep").map(|i| cat.apps[i].id.as_str()), Some("ripgrep"));
        assert_eq!(cat.find("rg").map(|i| cat.apps[i].id.as_str()), Some("ripgrep"));
        assert_eq!(cat.find("Ripgrep").map(|i| cat.apps[i].id.as_str()), Some("ripgrep"));
        assert_eq!(cat.find("firefox").map(|i| cat.apps[i].id.as_str()), Some("firefox"));
        assert_eq!(cat.find("code").map(|i| cat.apps[i].id.as_str()), Some("vscode"));
        assert!(cat.find("definitely-not-an-app").is_none());
    }

    fn sample_rows() -> String {
        let mut rows = String::new();
        rows.push_str("demo\tDemo\tA demo app.\tCoding\tTools\tarch\tripgrep\trg\tyes\tyes\tMIT\n");
        rows.push_str("web\tWeb\tA web browser.\tBrowsers\tApps\tarch\tfirefox\tfirefox\tno\tyes\tMPL-2.0\n");
        rows.push_str("vault\tVault\tA local vault.\tPrivacy\tApps\tarch\tkeepassxc\tkeepassxc\tno\tyes\tGPL-3.0-only\n");
        rows.push_str("player\tPlayer\tA media player.\tMedia\tApps\tarch\tvlc\tvlc\tno\tyes\tGPL-2.0-or-later\n");
        rows.push_str("notes\tNotes\tA notes app.\tOffice\tApps\tarch\tobsidian\tobsidian\tno\tno\tProprietary\n");
        rows.push_str("disk\tDisk\tA disk tool.\tUtilities\tApps\tarch\tgparted\tgparted\tno\tyes\tGPL-2.0-or-later\n");
        rows
    }

    #[test]
    fn parser_rejects_bad_rows() {
        let header = "# comment\n";
        let rows = sample_rows();
        let first = "demo\tDemo\tA demo app.\tCoding\tTools\tarch\tripgrep\trg\tyes\tyes\tMIT\n";
        assert!(Catalogue::parse(&format!("{header}{rows}")).is_ok());

        let missing_col = "demo\tDemo\tA demo app.\tCoding\tTools\tarch\tripgrep\trg\tyes\tyes\n";
        assert!(Catalogue::parse(missing_col).unwrap_err().contains("11"));

        let dup = format!("{rows}{rows}");
        assert!(Catalogue::parse(&dup).unwrap_err().contains("duplicate id"));

        let bad_id = rows.replace("demo\t", "Demo App\t");
        assert!(Catalogue::parse(&bad_id).unwrap_err().contains("slug"));

        let bad_category = rows.replace("\tTools\t", "\tMisc\t");
        assert!(Catalogue::parse(&bad_category).unwrap_err().contains("section"));

        let bad_source = rows.replace("\tarch\t", "\tsnap\t");
        assert!(Catalogue::parse(&bad_source).unwrap_err().contains("source"));

        let bad_rust = rows.replace("\tyes\tyes\tMIT", "\tyes-ish\tyes\tMIT");
        assert!(Catalogue::parse(&bad_rust).unwrap_err().contains("rust"));

        let bad_coming = rows.replace(
            "\tarch\tripgrep\trg\tyes\tyes\tMIT",
            "\tcoming-soon\tfake\trg\tyes\tyes\tMIT",
        );
        assert!(Catalogue::parse(&bad_coming).unwrap_err().contains("coming-soon"));

        let bad_command = rows.replace("\trg\t", "\trg --json\t");
        assert!(Catalogue::parse(&bad_command).unwrap_err().contains("command"));

        let bad_first = first.replace("\tarch\t", "\tsnap\t");
        assert!(Catalogue::parse(&format!("{header}{bad_first}{}", sample_rows().lines().skip(1).map(|l| format!("{l}\n")).collect::<String>()))
            .unwrap_err()
            .contains("source"));

        let empty = "# only comments\n";
        assert!(Catalogue::parse(empty).is_err());
    }

    #[test]
    fn wrap_text_never_loses_words() {
        let lines = wrap_text("one two three four five six seven", 10);
        assert!(lines.len() > 1);
        assert!(lines.iter().all(|line| line.chars().count() <= 10));
        let joined = lines.join(" ");
        assert_eq!(joined, "one two three four five six seven");
        let long = wrap_text("abcdefghijklmnop", 6);
        assert_eq!(long.join(""), "abcdefghijklmnop");
    }
}

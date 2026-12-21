//! Rigel first-boot setup wizard (0.18 and later).
//!
//! The wizard is drawn by the same software renderer as the rest of the
//! desktop and is driven by the same evdev mouse/keyboard input. It talks to
//! `/usr/bin/rigel-setup-apply` for the real network and package work and
//! watches the helper's log file for progress, so the UI never blocks.
//!
//! No API keys or tokens are ever read, shown, asked for or written here.

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use crate::app::{log_line, version};
use crate::gfx::{
    ACCENT, ACCENT_DIM, BACKDROP, Canvas, DISABLED, ERROR, FAINT, FIELD, Font, HAIRLINE,
    HAIRLINE_STRONG, HOVER, INK, MUTED, PANEL, RADIUS, Rect, SURFACE, TEXT, TITLE_BAR, WHITE,
    char_width, text_width,
};

const HELPER: &str = "/usr/bin/rigel-setup-apply";
const ALL_KEYS: [&str; 11] = [
    "git", "node", "npm", "python", "curl", "pnpm", "bun", "typescript", "vite", "claude",
    "codex",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Welcome,
    Network,
    Coding,
    Agents,
    Privacy,
    Install,
    Finish,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Step::Welcome => "welcome",
            Step::Network => "network",
            Step::Coding => "coding",
            Step::Agents => "agents",
            Step::Privacy => "privacy",
            Step::Install => "install",
            Step::Finish => "finish",
        }
    }

    fn number(self) -> &'static str {
        match self {
            Step::Welcome => "STEP 1 OF 6",
            Step::Network => "STEP 2 OF 6",
            Step::Coding => "STEP 3 OF 6",
            Step::Agents => "STEP 4 OF 6",
            Step::Privacy => "STEP 5 OF 6",
            Step::Install => "STEP 6 OF 6",
            Step::Finish => "FINISH",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    Basics,
    Web,
    Agent,
}

impl Profile {
    fn key(self) -> &'static str {
        match self {
            Profile::Basics => "basics",
            Profile::Web => "web",
            Profile::Agent => "agent",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Profile::Basics => "Just the basics",
            Profile::Web => "Web dev",
            Profile::Agent => "Agent coder preloaded",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Profile::Basics => "git, node, npm, python and curl. A clean start for any code.",
            Profile::Web => "Basics plus pnpm, bun, typescript and vite for web projects.",
            Profile::Agent => "Basics plus Claude Code and Codex. Network is needed to add agents.",
        }
    }

    fn tools(self) -> &'static [&'static str] {
        match self {
            Profile::Basics | Profile::Agent => &["git", "node", "npm", "python", "curl"],
            Profile::Web => &[
                "git", "node", "npm", "python", "curl", "pnpm", "bun", "typescript", "vite",
            ],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Pending,
    Running,
    Ok,
    Failed,
    Skipped,
}

impl Status {
    fn label(self) -> &'static str {
        match self {
            Status::Pending => "pending",
            Status::Running => "running",
            Status::Ok => "ok",
            Status::Failed => "failed",
            Status::Skipped => "skipped",
        }
    }

    fn toml(self) -> &'static str {
        self.label()
    }

    fn color(self) -> u32 {
        match self {
            Status::Ok => ACCENT(),
            Status::Failed => ERROR(),
            Status::Running => TEXT(),
            Status::Skipped => FAINT(),
            Status::Pending => MUTED(),
        }
    }
}

#[derive(Clone, Debug)]
struct ResultRow {
    key: &'static str,
    status: Status,
    detail: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Next,
    ChoiceOff,
    ChoiceOn,
    RetryNet,
    UseOffline,
    Back,
    Profile(usize),
    AgentClaude,
    AgentCodex,
    Continue,
    Install,
    RetryFailed,
    SkipFailed,
    Close,
    InstallRigel,
}

pub struct SetupWizard {
    pub open: bool,
    step: Step,
    focus: usize,
    home: PathBuf,
    setup_path: PathBuf,
    reopen_path: PathBuf,
    profile: Profile,
    online_choice: bool,
    network_ready: bool,
    network_busy: bool,
    network_detail: String,
    network_error: Option<String>,
    net_log: PathBuf,
    net_child: Option<Child>,
    net_done_handled: bool,
    agent_claude: bool,
    agent_codex: bool,
    install_log: PathBuf,
    install_busy: bool,
    install_child: Option<Child>,
    install_done_handled: bool,
    install_error: Option<String>,
    results: Vec<ResultRow>,
    hit_rects: Vec<(Rect, usize)>,
    pub install_requested: bool,
    pub just_reopened: bool,
}

impl SetupWizard {
    pub fn new(home: &Path) -> Self {
        let cfg = home.join(".config/rigel");
        let mut results = Vec::new();
        for key in ALL_KEYS {
            results.push(ResultRow {
                key,
                status: Status::Skipped,
                detail: "not in this profile".into(),
            });
        }
        Self {
            open: false,
            step: Step::Welcome,
            focus: 0,
            home: home.to_path_buf(),
            setup_path: cfg.join("setup.toml"),
            reopen_path: cfg.join("reopen"),
            profile: Profile::Basics,
            online_choice: false,
            network_ready: false,
            network_busy: false,
            network_detail: String::new(),
            network_error: None,
            net_log: PathBuf::from("/tmp/rigel-setup-network.log"),
            net_child: None,
            net_done_handled: false,
            agent_claude: true,
            agent_codex: true,
            install_log: PathBuf::from("/tmp/rigel-setup-install.log"),
            install_busy: false,
            install_child: None,
            install_done_handled: false,
            install_error: None,
            results,
            hit_rects: Vec::new(),
            install_requested: false,
            just_reopened: false,
        }
    }

    fn supported() -> bool {
        let ver = version();
        if ver != "0.18" && ver != "0.19" && ver != "0.20" && ver != "0.21" && ver != "0.22" && ver != "0.23" && ver != "0.24" {
            return false;
        }
        fs::metadata(HELPER)
            .map(|meta| meta.is_file() && (meta.permissions().mode() & 0o111) != 0)
            .unwrap_or(false)
    }

    fn setup_completed(&self) -> bool {
        fs::read_to_string(&self.setup_path)
            .map(|text| {
                text.lines()
                    .any(|line| line.trim().replace(' ', "") == "completed=true")
            })
            .unwrap_or(false)
    }

    /// Called once at desktop startup. Returns true when the wizard opened.
    pub fn auto_open(&mut self, force: bool) -> bool {
        if !Self::supported() {
            return false;
        }
        if force {
            self.open = true;
            self.reset_for_open();
            log_line("Rigel Setup: opened (--setup)");
            return true;
        }
        if self.setup_completed() {
            log_line("Rigel Setup: skipped (setup file exists)");
            return false;
        }
        self.open = true;
        self.reset_for_open();
        log_line("Rigel Setup: opened (first boot)");
        true
    }

    /// Render a named wizard screen without live hardware (for local previews
    /// and documentation screenshots). Not used by the live desktop flow.
    pub fn preview(&mut self, name: &str) {
        self.open = true;
        self.step = Step::Welcome;
        self.focus = 0;
        self.profile = Profile::Basics;
        self.online_choice = false;
        self.network_ready = false;
        self.network_busy = false;
        self.network_error = None;
        self.install_busy = false;
        self.install_error = None;
        for row in &mut self.results {
            row.status = Status::Skipped;
            row.detail = "not in this profile".into();
        }
        match name {
            "network" => self.step = Step::Network,
            "network_online" => {
                self.step = Step::Network;
                self.online_choice = true;
                self.focus = 3;
            }
            "network_error" => {
                self.step = Step::Network;
                self.online_choice = true;
                self.network_detail = "rigel-net on: no DHCP lease arrived".into();
                self.network_error = Some("Could not turn network on. Check that a network adapter exists and try again.".into());
            }
            "coding" => {
                self.step = Step::Coding;
                self.profile = Profile::Basics;
            }
            "coding_web" => {
                self.step = Step::Coding;
                self.profile = Profile::Web;
                self.focus = 1;
            }
            "coding_agent" => {
                self.step = Step::Coding;
                self.profile = Profile::Agent;
                self.focus = 2;
            }
            "agents" => {
                self.step = Step::Agents;
                self.network_ready = true;
                self.profile = Profile::Agent;
            }
            "agents_offline" => {
                self.step = Step::Agents;
                self.profile = Profile::Agent;
            }
            "privacy" => {
                self.step = Step::Privacy;
                self.focus = 1;
            }
            "install" => {
                self.step = Step::Install;
                self.profile = Profile::Agent;
                self.network_ready = true;
                self.install_busy = true;
                for key in ["git", "node", "npm", "python", "curl", "claude", "codex"] {
                    self.set_row(key, Status::Ok, "1.2.3 ready");
                }
                self.set_row("claude", Status::Running, "installing npm package...");
                self.set_row("codex", Status::Pending, "waiting...");
            }
            "install_error" => {
                self.step = Step::Install;
                self.profile = Profile::Agent;
                self.network_ready = true;
                for key in ["git", "node", "npm", "python", "curl"] {
                    self.set_row(key, Status::Ok, "ready");
                }
                self.set_row("claude", Status::Failed, "npm exited with code 1");
                self.set_row("codex", Status::Ok, "ready");
                self.install_error = Some("Some items failed: claude. Retry them, or skip them and finish.".into());
            }
            "finish" => {
                self.step = Step::Finish;
                self.profile = Profile::Agent;
                self.network_ready = true;
                for key in ["git", "node", "npm", "python", "curl", "claude", "codex"] {
                    self.set_row(key, Status::Ok, "ready");
                }
            }
            "finish_offline" => {
                self.step = Step::Finish;
                self.profile = Profile::Basics;
                for key in ["git", "node", "npm", "python", "curl"] {
                    self.set_row(key, Status::Ok, "ready");
                }
                self.set_row("claude", Status::Skipped, "network is off");
                self.set_row("codex", Status::Skipped, "network is off");
            }
            _ => {}
        }
    }

    fn reset_for_open(&mut self) {
        self.step = Step::Welcome;
        self.focus = 0;
        self.profile = Profile::Basics;
        self.online_choice = false;
        self.network_ready = false;
        self.network_busy = false;
        self.network_error = None;
        self.network_detail.clear();
        self.agent_claude = true;
        self.agent_codex = true;
        self.install_busy = false;
        self.install_error = None;
        self.install_done_handled = false;
        for row in &mut self.results {
            row.status = Status::Skipped;
            row.detail = "not in this profile".into();
        }
        log_line(&format!("Rigel Setup: step={}", self.step.name()));
    }

    fn open_reopened(&mut self) {
        self.open = true;
        self.just_reopened = true;
        self.reset_for_open();
        log_line("Rigel Setup: reopened");
    }

    fn set_step(&mut self, step: Step) {
        self.step = step;
        self.focus = self.initial_focus();
        log_line(&format!("Rigel Setup: step={}", step.name()));
    }

    fn initial_focus(&self) -> usize {
        match self.step {
            Step::Welcome => 0,
            Step::Network => {
                if self.network_error.is_some() {
                    0
                } else if self.network_busy {
                    0
                } else {
                    0
                }
            }
            Step::Coding => self.profile as usize,
            Step::Agents => 0,
            Step::Privacy => 1,
            Step::Install => 0,
            Step::Finish => 0,
        }
    }

    fn agents_enabled(&self) -> bool {
        self.network_ready && self.profile == Profile::Agent
    }

    fn selected_agents(&self) -> Vec<&'static str> {
        if !self.agents_enabled() {
            return Vec::new();
        }
        let mut agents = Vec::new();
        if self.agent_claude {
            agents.push("claude");
        }
        if self.agent_codex {
            agents.push("codex");
        }
        agents
    }

    fn controls(&self) -> Vec<Control> {
        match self.step {
            Step::Welcome => vec![Control::Next],
            Step::Network => {
                if self.network_busy {
                    Vec::new()
                } else if self.network_error.is_some() {
                    vec![Control::RetryNet, Control::UseOffline, Control::Back]
                } else {
                    vec![Control::ChoiceOff, Control::ChoiceOn, Control::Back, Control::Continue]
                }
            }
            Step::Coding => vec![
                Control::Profile(0),
                Control::Profile(1),
                Control::Profile(2),
                Control::Back,
                Control::Continue,
            ],
            Step::Agents => vec![
                Control::AgentClaude,
                Control::AgentCodex,
                Control::Back,
                Control::Continue,
            ],
            Step::Privacy => vec![Control::Back, Control::Install],
            Step::Install => {
                if self.install_error.is_some() && !self.install_busy {
                    vec![Control::RetryFailed, Control::SkipFailed]
                } else {
                    Vec::new()
                }
            }
            Step::Finish => vec![Control::Close, Control::InstallRigel],
        }
    }

    fn move_focus(&mut self, delta: i32) {
        let n = self.controls().len() as i32;
        if n == 0 {
            return;
        }
        let cur = (self.focus as i32).clamp(0, n - 1);
        self.focus = ((cur + delta).rem_euclid(n)) as usize;
    }

    fn row_index(key: &str) -> Option<usize> {
        ALL_KEYS.iter().position(|k| *k == key)
    }

    fn set_row(&mut self, key: &str, status: Status, detail: &str) {
        if let Some(idx) = Self::row_index(key) {
            self.results[idx].status = status;
            self.results[idx].detail = detail.trim().to_string();
        }
    }

    fn row(&self, key: &str) -> Option<&ResultRow> {
        Self::row_index(key).map(|idx| &self.results[idx])
    }

    fn relevant_keys(&self) -> Vec<&'static str> {
        let mut keys: Vec<&'static str> = self.profile.tools().to_vec();
        if self.profile == Profile::Agent {
            keys.push("claude");
            keys.push("codex");
        }
        keys
    }

    // -----------------------------------------------------------------------
    // Tick: helper log polling, reopen request
    // -----------------------------------------------------------------------

    /// Close the wizard window but keep the process ready for `rigel-setup`.
    pub fn dismiss(&mut self) {
        if self.open {
            self.open = false;
            log_line("Rigel Setup: closed");
        }
    }

    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        if Self::supported() && self.reopen_path.exists() {
            let _ = fs::remove_file(&self.reopen_path);
            if !self.open {
                self.open_reopened();
            } else {
                log_line("Rigel Setup: reopened");
                self.reset_for_open();
                self.open = true;
                self.just_reopened = true;
            }
            changed = true;
        }
        if self.network_busy {
            if self.poll_network() {
                changed = true;
            }
        } else if self.net_child.is_some() {
            if let Some(child) = self.net_child.as_mut() {
                if child.try_wait().ok().flatten().is_some() {
                    self.net_child = None;
                }
            }
        }
        if self.install_busy {
            if self.poll_install() {
                changed = true;
            }
        } else if self.install_child.is_some() {
            if let Some(child) = self.install_child.as_mut() {
                if child.try_wait().ok().flatten().is_some() {
                    self.install_child = None;
                }
            }
        }
        changed
    }

    fn read_log(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_default()
    }

    fn poll_network(&mut self) -> bool {
        let text = Self::read_log(&self.net_log);
        let mut changed = false;
        let mut net_ok = false;
        let mut net_failed: Option<String> = None;
        let mut done: Option<i32> = None;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("NET|") {
                let mut parts = rest.splitn(3, '|');
                let state = parts.next().unwrap_or("");
                let detail = parts.next().unwrap_or("").trim();
                match state {
                    "running" => {
                        let msg = if detail.is_empty() {
                            "Turning network on...".to_string()
                        } else {
                            detail.to_string()
                        };
                        if self.network_detail != msg {
                            self.network_detail = msg;
                            changed = true;
                        }
                    }
                    "ok" => {
                        net_ok = true;
                        if !detail.is_empty() {
                            self.network_detail = detail.to_string();
                        }
                    }
                    "failed" => {
                        net_failed = Some(if detail.is_empty() {
                            "Could not turn network on.".to_string()
                        } else {
                            detail.to_string()
                        });
                    }
                    _ => {}
                }
            } else if let Some(rest) = line.strip_prefix("DONE|") {
                done = rest.trim().parse::<i32>().ok().or(Some(1));
            }
        }
        if done.is_none() {
            if let Some(child) = self.net_child.as_mut() {
                if let Ok(Some(status)) = child.try_wait() {
                    let code = status.code().unwrap_or(1);
                    if let Some(c) = self.net_child.take() {
                        drop(c);
                    }
                    done = Some(code);
                }
            }
        }
        if let Some(code) = done {
            if !self.net_done_handled {
                self.net_done_handled = true;
                self.network_busy = false;
                if net_ok && code == 0 && net_failed.is_none() {
                    self.network_ready = true;
                    self.network_error = None;
                    self.online_choice = true;
                    log_line("Rigel Setup: network=on");
                    self.set_step(Step::Coding);
                } else {
                    self.network_ready = false;
                    let msg = net_failed.unwrap_or_else(|| {
                        if net_ok {
                            "Network setup ended with an error.".to_string()
                        } else {
                            "Could not turn network on. Check that a network adapter exists and try again.".to_string()
                        }
                    });
                    self.network_detail = msg.clone();
                    self.network_error = Some(msg);
                    log_line("Rigel Setup: network=failed");
                    self.focus = 0;
                }
                changed = true;
            }
        }
        changed
    }

    fn poll_install(&mut self) -> bool {
        let text = Self::read_log(&self.install_log);
        let mut changed = false;
        let mut done: Option<i32> = None;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("TOOL|") {
                let mut parts = rest.splitn(3, '|');
                let key = parts.next().unwrap_or("").trim();
                let state = parts.next().unwrap_or("").trim();
                let detail = parts.next().unwrap_or("").trim();
                let status = match state {
                    "running" => Status::Running,
                    "ok" => Status::Ok,
                    "failed" => Status::Failed,
                    "skipped" => Status::Skipped,
                    _ => continue,
                };
                if let Some(idx) = Self::row_index(key) {
                    let detail = if detail.is_empty() {
                        match status {
                            Status::Running => "working...".to_string(),
                            Status::Ok => "ready".to_string(),
                            Status::Failed => "failed".to_string(),
                            _ => String::new(),
                        }
                    } else {
                        detail.to_string()
                    };
                    if self.results[idx].status != status || self.results[idx].detail != detail {
                        self.results[idx].status = status;
                        self.results[idx].detail = detail;
                        changed = true;
                    }
                }
            } else if let Some(rest) = line.strip_prefix("DONE|") {
                done = rest.trim().parse::<i32>().ok().or(Some(1));
            }
        }
        if done.is_none() {
            if let Some(child) = self.install_child.as_mut() {
                if let Ok(Some(status)) = child.try_wait() {
                    let code = status.code().unwrap_or(1);
                    if let Some(c) = self.install_child.take() {
                        drop(c);
                    }
                    done = Some(code);
                }
            }
        }
        if let Some(code) = done {
            if !self.install_done_handled {
                self.install_done_handled = true;
                self.install_busy = false;
                for key in self.relevant_keys() {
                    if let Some(row) = self.row(key) {
                        if row.status == Status::Pending || row.status == Status::Running {
                            self.set_row(
                                key,
                                Status::Failed,
                                "the installer ended without a result",
                            );
                        }
                    }
                }
                let failed: Vec<&'static str> = self
                    .relevant_keys()
                    .into_iter()
                    .filter(|k| self.row(k).map(|r| r.status == Status::Failed).unwrap_or(false))
                    .collect();
                let ok_count = self
                    .relevant_keys()
                    .into_iter()
                    .filter(|k| self.row(k).map(|r| r.status == Status::Ok).unwrap_or(false))
                    .count();
                let skipped_count = self
                    .relevant_keys()
                    .into_iter()
                    .filter(|k| self.row(k).map(|r| r.status == Status::Skipped).unwrap_or(false))
                    .count();
                log_line(&format!(
                    "Rigel Setup: install done ok={} failed={} skipped={}",
                    ok_count,
                    failed.len(),
                    skipped_count
                ));
                if failed.is_empty() && code == 0 {
                    self.install_error = None;
                    self.save_setup();
                    self.set_step(Step::Finish);
                } else {
                    if failed.is_empty() {
                        // Helper returned an error code without naming failed tools.
                        for key in self.relevant_keys() {
                            if self.row(key).map(|r| r.status == Status::Pending).unwrap_or(false) {
                                self.set_row(key, Status::Failed, "installer exited with an error");
                            }
                        }
                    }
                    let msg = if failed.is_empty() {
                        "The installer reported an error. Retry or skip it.".to_string()
                    } else {
                        format!(
                            "Some items failed: {}. Retry them, or skip them and finish.",
                            failed.join(", ")
                        )
                    };
                    self.install_error = Some(msg);
                    self.focus = 0;
                }
                changed = true;
            }
        }
        changed
    }

    // -----------------------------------------------------------------------
    // Actions
    // -----------------------------------------------------------------------

    fn activate(&mut self) {
        let controls = self.controls();
        if controls.is_empty() {
            return;
        }
        let idx = self.focus.min(controls.len() - 1);
        let control = controls[idx];
        match control {
            Control::Next => self.set_step(Step::Network),
            Control::ChoiceOff => {
                self.online_choice = false;
                if let Some(pos) = self.controls().iter().position(|c| *c == Control::Continue) {
                    self.focus = pos;
                }
            }
            Control::ChoiceOn => {
                self.online_choice = true;
                if let Some(pos) = self.controls().iter().position(|c| *c == Control::Continue) {
                    self.focus = pos;
                }
            }
            Control::Continue => match self.step {
                Step::Network => {
                    if self.online_choice {
                        if self.network_ready {
                            log_line("Rigel Setup: network=on");
                            self.set_step(Step::Coding);
                        } else {
                            self.start_network();
                        }
                    } else {
                        if self.network_ready {
                            // Going Back and choosing offline after turning it
                            // on earlier should really turn the link off again.
                            let _ = Command::new("sudo")
                                .args(["-n", "/usr/bin/rigel-net", "off"])
                                .stdout(Stdio::null())
                                .stderr(Stdio::null())
                                .status();
                        }
                        self.network_ready = false;
                        self.network_error = None;
                        log_line("Rigel Setup: network=off");
                        self.set_step(Step::Coding);
                    }
                }
                Step::Coding => {
                    log_line(&format!("Rigel Setup: profile={}", self.profile.key()));
                    if self.profile == Profile::Agent && self.network_ready {
                        self.agent_claude = true;
                        self.agent_codex = true;
                    }
                    self.set_step(Step::Agents);
                }
                Step::Agents => {
                    log_line(&format!(
                        "Rigel Setup: agents={}",
                        if self.agents_enabled() {
                            let a = self.selected_agents();
                            if a.is_empty() {
                                "none".to_string()
                            } else {
                                a.join(",")
                            }
                        } else {
                            "none".to_string()
                        }
                    ));
                    self.set_step(Step::Privacy);
                }
                _ => {}
            },
            Control::RetryNet => {
                self.online_choice = true;
                self.start_network();
            }
            Control::UseOffline => {
                self.online_choice = false;
                self.network_ready = false;
                self.network_error = None;
                log_line("Rigel Setup: network=off");
                self.set_step(Step::Coding);
            }
            Control::Back => match self.step {
                Step::Network => {
                    if self.network_error.is_some() {
                        self.network_error = None;
                        self.online_choice = false;
                        self.focus = 0;
                    } else {
                        self.set_step(Step::Welcome);
                    }
                }
                Step::Coding => self.set_step(Step::Network),
                Step::Agents => self.set_step(Step::Coding),
                Step::Privacy => self.set_step(Step::Agents),
                _ => {}
            },
            Control::Profile(i) => {
                self.profile = match i {
                    0 => Profile::Basics,
                    1 => Profile::Web,
                    _ => Profile::Agent,
                };
                if let Some(pos) = self.controls().iter().position(|c| *c == Control::Continue) {
                    self.focus = pos;
                }
            }
            Control::AgentClaude => {
                if self.agents_enabled() {
                    self.agent_claude = !self.agent_claude;
                }
            }
            Control::AgentCodex => {
                if self.agents_enabled() {
                    self.agent_codex = !self.agent_codex;
                }
            }
            Control::Install => {
                self.set_step(Step::Install);
                self.begin_install();
            }
            Control::RetryFailed => self.retry_failed(),
            Control::SkipFailed => {
                if self.install_error.is_some() && !self.install_busy {
                    self.install_error = None;
                    self.save_setup();
                    self.set_step(Step::Finish);
                }
            }
            Control::Close => {
                self.open = false;
                log_line("Rigel Setup: finished");
            }
            Control::InstallRigel => {
                self.install_requested = true;
                log_line("Rigel Setup: install requested");
            }
        }
    }

    fn start_network(&mut self) {
        let _ = fs::write(&self.net_log, "");
        self.network_busy = true;
        self.network_error = None;
        self.network_detail = "Turning network on...".into();
        self.net_done_handled = false;
        if let Some(child) = self.net_child.as_mut() {
            let _ = child.try_wait();
        }
        self.net_child = None;
        log_line("Rigel Setup: network=starting");
        match Command::new(HELPER)
            .arg("--network-on")
            .arg("--log")
            .arg(&self.net_log)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => self.net_child = Some(child),
            Err(err) => {
                self.network_busy = false;
                let msg = format!("Could not start the network helper: {err}");
                self.network_error = Some(msg.clone());
                self.network_detail = msg;
                log_line("Rigel Setup: network=failed");
                self.focus = 0;
            }
        }
    }

    fn reset_results_for_install(&mut self) {
        for row in &mut self.results {
            row.status = Status::Skipped;
            row.detail = "not in this profile".into();
        }
        for key in self.profile.tools() {
            self.set_row(key, Status::Pending, "waiting...");
        }
        if self.profile == Profile::Agent {
            if self.network_ready {
                for key in ["claude", "codex"] {
                    let chosen = if key == "claude" {
                        self.agent_claude
                    } else {
                        self.agent_codex
                    };
                    if chosen {
                        self.set_row(key, Status::Pending, "waiting...");
                    } else {
                        self.set_row(key, Status::Skipped, "not selected");
                    }
                }
            } else {
                self.set_row("claude", Status::Skipped, "network is off");
                self.set_row("codex", Status::Skipped, "network is off");
            }
        }
    }

    fn begin_install(&mut self) {
        self.reset_results_for_install();
        self.install_error = None;
        self.install_busy = true;
        self.install_done_handled = false;
        let _ = fs::write(&self.install_log, "");
        self.spawn_install(None);
    }

    fn retry_failed(&mut self) {
        let failed: Vec<&'static str> = self
            .relevant_keys()
            .into_iter()
            .filter(|k| self.row(k).map(|r| r.status == Status::Failed).unwrap_or(false))
            .collect();
        if failed.is_empty() {
            return;
        }
        for key in &failed {
            self.set_row(key, Status::Pending, "waiting...");
        }
        self.install_error = None;
        self.install_busy = true;
        self.install_done_handled = false;
        let _ = fs::write(&self.install_log, "");
        self.spawn_install(Some(failed));
    }

    fn spawn_install(&mut self, only: Option<Vec<&'static str>>) {
        let agents = if self.agents_enabled() {
            let selected = self.selected_agents();
            if selected.is_empty() {
                "none".to_string()
            } else {
                selected.join(",")
            }
        } else {
            "none".to_string()
        };
        let mut cmd = Command::new(HELPER);
        cmd.arg("--profile")
            .arg(self.profile.key())
            .arg("--agents")
            .arg(&agents)
            .arg("--network")
            .arg(if self.network_ready { "on" } else { "off" });
        if let Some(keys) = only {
            if !keys.is_empty() {
                cmd.arg("--only").arg(keys.join(","));
            }
        }
        cmd.arg("--log")
            .arg(&self.install_log)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(child) = self.install_child.as_mut() {
            let _ = child.try_wait();
        }
        self.install_child = None;
        match cmd.spawn() {
            Ok(child) => {
                self.install_child = Some(child);
                log_line(&format!(
                    "Rigel Setup: install started profile={} agents={} network={}",
                    self.profile.key(),
                    agents,
                    if self.network_ready { "on" } else { "off" }
                ));
            }
            Err(err) => {
                self.install_busy = false;
                for key in self.relevant_keys() {
                    if self.row(key).map(|r| r.status == Status::Pending).unwrap_or(false) {
                        self.set_row(key, Status::Failed, &format!("helper not available: {err}"));
                    }
                }
                self.install_error = Some(format!("Could not start the setup helper: {err}"));
                self.install_done_handled = true;
                self.focus = 0;
                log_line(&format!("Rigel Setup: install error: {err}"));
            }
        }
    }

    // -----------------------------------------------------------------------
    // Setup file
    // -----------------------------------------------------------------------

    fn toml_escape(text: &str) -> String {
        let mut out = String::new();
        for ch in text.chars() {
            match ch {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' | '\r' => out.push(' '),
                c if c.is_control() => out.push(' '),
                c => out.push(c),
            }
        }
        out
    }

    fn save_setup(&mut self) {
        let dir = self.setup_path.parent().map(Path::to_path_buf).unwrap_or_else(|| self.home.clone());
        if fs::create_dir_all(&dir).is_err() {
            log_line(&format!("Rigel Setup: could not create {}", dir.display()));
            return;
        }
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
        let installed_agents: Vec<&str> = if self.agents_enabled() {
            let mut a = Vec::new();
            if self.agent_claude && self.row("claude").map(|r| r.status == Status::Ok).unwrap_or(false) {
                a.push("claude-code");
            }
            if self.agent_codex && self.row("codex").map(|r| r.status == Status::Ok).unwrap_or(false) {
                a.push("codex");
            }
            a
        } else {
            Vec::new()
        };
        let mut text = String::new();
        text.push_str(&format!(
            "# Rigel {} setup choices. Keep this file private to the live user.\n",
            version()
        ));
        text.push_str("version = 1\n");
        text.push_str("completed = true\n");
        text.push_str(&format!("profile = \"{}\"\n", self.profile.key()));
        text.push_str(&format!(
            "network = \"{}\"\n",
            if self.network_ready { "on" } else { "off" }
        ));
        if installed_agents.is_empty() {
            text.push_str("agents = []\n");
        } else {
            let list: Vec<String> = installed_agents
                .iter()
                .map(|a| format!("\"{a}\""))
                .collect();
            text.push_str(&format!("agents = [{}]\n", list.join(", ")));
        }
        text.push_str("\n[results]\n");
        for row in &self.results {
            text.push_str(&format!("{} = \"{}\"\n", row.key, row.status.toml()));
        }
        text.push_str("\n[details]\n");
        for row in &self.results {
            text.push_str(&format!(
                "{} = \"{}\"\n",
                row.key,
                Self::toml_escape(&row.detail)
            ));
        }
        let tmp = dir.join("setup.toml.tmp");
        let write_result = fs::File::create(&tmp).and_then(|mut file| {
            let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
            file.write_all(text.as_bytes())?;
            file.sync_all()
        });
        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp);
            log_line(&format!("Rigel Setup: could not write setup file: {err}"));
            return;
        }
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
        if let Err(err) = fs::rename(&tmp, &self.setup_path) {
            let _ = fs::remove_file(&tmp);
            log_line(&format!("Rigel Setup: could not save setup file: {err}"));
            return;
        }
        let _ = fs::set_permissions(&self.setup_path, fs::Permissions::from_mode(0o600));
        log_line(&format!("Rigel Setup: saved {}", self.setup_path.display()));
    }

    // -----------------------------------------------------------------------
    // Input
    // -----------------------------------------------------------------------

    pub fn handle_key(&mut self, code: u16, shift: bool, ctrl: bool, alt: bool, value: i32) {
        if !self.open || value != 1 {
            return;
        }
        let _ = (ctrl, alt);
        match code {
            // Up / Shift+Tab
            103 => self.move_focus(-1),
            15 if shift => self.move_focus(-1),
            // Down / Tab
            108 => self.move_focus(1),
            15 => self.move_focus(1),
            // Right / Left cycle through the same focus ring.
            106 => self.move_focus(1),
            105 => self.move_focus(-1),
            // Enter activates; Space toggles a checkbox or activates a button.
            28 => self.activate(),
            57 => {
                let controls = self.controls();
                if !controls.is_empty() {
                    let idx = self.focus.min(controls.len() - 1);
                    match controls[idx] {
                        Control::AgentClaude => self.activate(),
                        Control::AgentCodex => self.activate(),
                        _ => self.activate(),
                    }
                }
            }
            _ => {}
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
            .map(|(_, idx)| *idx);
        if let Some(idx) = hit {
            let controls = self.controls();
            if idx < controls.len() {
                self.focus = idx;
                self.activate();
            }
        }
    }

    // -----------------------------------------------------------------------
    // Drawing
    // -----------------------------------------------------------------------

    fn panel_rect(&self, width: i32, height: i32) -> Rect {
        let ww = (width - 100).clamp(640, 960).min((width - 24).max(320));
        let wh = (height - 90).clamp(520, 660).min((height - 24).max(360));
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
        // Rounded button: accent fill when focused/primary, panel otherwise.
        let (bg, border, fg) = if !enabled {
            (SURFACE(), HAIRLINE(), DISABLED())
        } else if focused {
            (ACCENT(), ACCENT(), INK())
        } else {
            (PANEL(), HAIRLINE_STRONG(), TEXT())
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
            cy += 22;
        }
        cy
    }

    /// A selectable row: flat panel, 1 px hairline, square radio, white
    /// outline for selected/focused, and a short white focus rule at the left.
    fn section_card(
        canvas: &mut Canvas,
        clip: Rect,
        rect: Rect,
        index: usize,
        title: &str,
        desc: &str,
        selected: bool,
        focused: bool,
        hit: &mut Vec<(Rect, usize)>,
    ) {
        let r = RADIUS().clamp(0, 14);
        let fill = if selected { ACCENT_DIM() } else if focused { HOVER() } else { PANEL() };
        canvas.fill_round_rect_clip(rect, clip, r, fill);
        canvas.stroke_round_rect(rect, r, if focused { ACCENT() } else if selected { ACCENT() } else { HAIRLINE() });
        if focused {
            canvas.fill_round_rect_clip(Rect::new(rect.x + 1, rect.y + 8, 4, rect.h - 16), clip, 2, ACCENT());
        }
        // Rounded radio: 18 px with an accent core when selected.
        let radio = Rect::new(rect.x + 20, rect.y + (rect.h - 18) / 2, 18, 18);
        canvas.fill_round_rect(radio, 9, FIELD());
        canvas.stroke_round_rect(radio, 9, if selected { ACCENT() } else { HAIRLINE_STRONG() });
        if selected {
            canvas.fill_round_rect(radio.inset(5, 5), 4, ACCENT());
        }
        canvas.draw_text_clip(
            rect.x + 52,
            rect.y + 10,
            title,
            if selected { WHITE() } else { TEXT() },
            Font::Title,
            clip,
        );
        let mut dy = rect.y + 38;
        for line in Self::wrap(desc, rect.w - 76, Font::Body).into_iter().take(2) {
            canvas.draw_text_clip(rect.x + 52, dy, &line, MUTED(), Font::Body, clip);
            dy += 21;
        }
        hit.push((rect, index));
    }

    /// A checkbox row: square box, white inner square when checked. The row
    /// itself gets a white outline and left focus rule instead of a double
    /// border.
    fn checkbox(
        canvas: &mut Canvas,
        clip: Rect,
        rect: Rect,
        index: usize,
        checked: bool,
        enabled: bool,
        focused: bool,
        label: &str,
        hit: &mut Vec<(Rect, usize)>,
    ) {
        let r = RADIUS().clamp(0, 14);
        canvas.fill_round_rect_clip(rect, clip, r, if focused && enabled { HOVER() } else { PANEL() });
        canvas.stroke_round_rect(rect, r, if !enabled { HAIRLINE() } else if focused { ACCENT() } else { HAIRLINE() });
        if focused && enabled {
            canvas.fill_round_rect_clip(Rect::new(rect.x + 1, rect.y + 8, 4, rect.h - 16), clip, 2, ACCENT());
        }
        let box_rect = Rect::new(rect.x + 20, rect.y + (rect.h - 24) / 2, 24, 24);
        canvas.fill_round_rect(box_rect, 5, FIELD());
        canvas.stroke_round_rect(
            box_rect,
            5,
            if !enabled {
                HAIRLINE()
            } else if checked || focused {
                ACCENT()
            } else {
                HAIRLINE_STRONG()
            },
        );
        if checked && enabled {
            canvas.fill_round_rect(box_rect.inset(6, 6), 2, ACCENT());
        }
        let fg = if !enabled {
            DISABLED()
        } else if focused || checked {
            WHITE()
        } else {
            TEXT()
        };
        canvas.draw_text_clip(rect.x + 60, rect.y + 10, label, fg, Font::Title, clip);
        hit.push((rect, index));
    }

    pub fn draw(&mut self, canvas: &mut Canvas) {
        self.hit_rects.clear();
        if !self.open {
            return;
        }
        let width = canvas.width as i32;
        let height = canvas.height as i32;
        // Dim backdrop with a soft shadow under the rounded wizard card.
        let full = Rect::new(0, 0, width, height);
        canvas.fill_rect_alpha(full, BACKDROP(), 190);
        let panel = self.panel_rect(width, height);
        let clip = Rect::new(panel.x + 2, panel.y + 2, panel.w - 4, panel.h - 4);
        let r = RADIUS().clamp(0, 16);
        canvas.fill_round_rect(Rect::new(panel.x + 2, panel.y + 5, panel.w, panel.h), r, BACKDROP());
        canvas.fill_round_rect(panel, r, SURFACE());
        canvas.stroke_round_rect(panel, r, HAIRLINE_STRONG());

        // Header: gradient title slab, mark, wordmark, step words.
        let header_h = 56;
        let gradient_top = TITLE_BAR();
        let gradient_bottom = crate::theme::blend(TITLE_BAR(), SURFACE(), 120);
        canvas.fill_round_rect_top(Rect::new(panel.x + 1, panel.y + 1, panel.w - 2, header_h - 1), (r - 1).clamp(0, 15), gradient_top);
        canvas.fill_round_rect_gradient(Rect::new(panel.x + 1, panel.y + 1, panel.w - 2, header_h - 1), (r - 1).clamp(0, 15), gradient_top, gradient_bottom);
        canvas.fill_rect(
            Rect::new(panel.x + 1, panel.y + header_h, panel.w - 2, 1),
            HAIRLINE(),
        );
        canvas.draw_mark(panel.x + 32, panel.y + 28, 14.0, 255);
        canvas.draw_text_clip(panel.x + 58, panel.y + 16, "Rigel Setup", TEXT(), Font::Title, clip);
        canvas.draw_text_right(panel.right() - 40, panel.y + 18, self.step.number(), MUTED(), Font::Body, clip);

        let title = match self.step {
            Step::Welcome => "Welcome to Rigel",
            Step::Network => "Network choice",
            Step::Coding => "Coding setup",
            Step::Agents => "Coding agents",
            Step::Privacy => "Privacy",
            Step::Install => "Install",
            Step::Finish => "Setup finished",
        };
        canvas.draw_text_clip(panel.x + 40, panel.y + 74, title, TEXT(), Font::Heading, clip);

        // Quiet linear progress rule (six square segments) instead of dots.
        let total_steps = 6;
        let active_step = match self.step {
            Step::Welcome => 0,
            Step::Network => 1,
            Step::Coding => 2,
            Step::Agents => 3,
            Step::Privacy => 4,
            Step::Install => 5,
            Step::Finish => 5,
        };
        let seg_w = 28;
        let seg_gap = 4;
        let progress_w = total_steps * seg_w + (total_steps - 1) * seg_gap;
        let progress_x = panel.right() - 40 - progress_w;
        let progress_y = panel.y + 88;
        for i in 0..total_steps {
            canvas.fill_round_rect(
                Rect::new(progress_x + i * (seg_w + seg_gap), progress_y, seg_w, 3),
                if i <= active_step { 1 } else { 0 }.min(RADIUS()),
                if i <= active_step { ACCENT() } else { HAIRLINE() },
            );
        }

        let content_x = panel.x + 40;
        let content_w = panel.w - 80;
        let content_y = panel.y + 122;
        let content_bottom = panel.bottom() - 100;
        let controls = self.controls();
        let focused_control = if controls.is_empty() {
            None
        } else {
            controls.get(self.focus.min(controls.len() - 1)).copied()
        };

        match self.step {
            Step::Welcome => self.draw_welcome(canvas, clip, content_x, content_y, content_w, content_bottom),
            Step::Network => self.draw_network(canvas, clip, content_x, content_y, content_w, content_bottom, focused_control),
            Step::Coding => self.draw_coding(canvas, clip, content_x, content_y, content_w, content_bottom, focused_control),
            Step::Agents => self.draw_agents(canvas, clip, content_x, content_y, content_w, content_bottom, focused_control),
            Step::Privacy => self.draw_privacy(canvas, clip, content_x, content_y, content_w, content_bottom),
            Step::Install => self.draw_install(canvas, clip, content_x, content_y, content_w, content_bottom, focused_control),
            Step::Finish => self.draw_finish(canvas, clip, content_x, content_y, content_w, content_bottom),
        }

        // Footer: one hairline, buttons bottom-right, quiet hint underneath.
        canvas.fill_rect(
            Rect::new(panel.x + 40, panel.bottom() - 86, panel.w - 80, 1),
            HAIRLINE(),
        );
        let footer_y = panel.bottom() - 68;
        let mut x = panel.right() - 40;
        let mut draw_right_button = |canvas: &mut Canvas, label: &str, control: Control, width: i32, enabled: bool| {
            x -= width;
            let rect = Rect::new(x, footer_y, width, 36);
            let focused = focused_control == Some(control);
            let idx = controls.iter().position(|c| *c == control).unwrap_or(0);
            Self::button(canvas, rect, label, focused, enabled, clip);
            self.hit_rects.push((rect, idx));
            x -= 16;
        };
        match self.step {
            Step::Welcome => draw_right_button(canvas, "Next  >", Control::Next, 156, true),
            Step::Network => {
                if self.network_busy {
                    // No buttons while the network helper is working.
                } else if self.network_error.is_some() {
                    // Right-to-left: Continue offline (right), Retry, Back (left).
                    draw_right_button(canvas, "Continue offline", Control::UseOffline, 208, true);
                    draw_right_button(canvas, "Retry", Control::RetryNet, 128, true);
                    draw_right_button(canvas, "Back", Control::Back, 120, true);
                } else {
                    draw_right_button(canvas, "Continue  >", Control::Continue, 176, true);
                    draw_right_button(canvas, "Back", Control::Back, 120, true);
                }
            }
            Step::Coding => {
                draw_right_button(canvas, "Continue  >", Control::Continue, 176, true);
                draw_right_button(canvas, "Back", Control::Back, 120, true);
            }
            Step::Agents => {
                draw_right_button(canvas, "Continue  >", Control::Continue, 176, true);
                draw_right_button(canvas, "Back", Control::Back, 120, true);
            }
            Step::Privacy => {
                draw_right_button(canvas, "Install  >", Control::Install, 176, true);
                draw_right_button(canvas, "Back", Control::Back, 120, true);
            }
            Step::Install => {
                if self.install_error.is_some() && !self.install_busy {
                    draw_right_button(canvas, "Retry failed", Control::RetryFailed, 160, true);
                    draw_right_button(canvas, "Skip failed & finish", Control::SkipFailed, 236, true);
                }
            }
            Step::Finish => {
                draw_right_button(canvas, "Close", Control::Close, 150, true);
                draw_right_button(canvas, "Install Rigel", Control::InstallRigel, 184, true);
            }
        }

        // Footer hint.
        let hint = match self.step {
            Step::Install if self.install_busy => "Installing. Up/Down and Enter are paused until it finishes.",
            Step::Welcome => "Enter: Next",
            Step::Finish => "Enter: Close    Right: Install Rigel",
            _ => "Up/Down/Tab: move    Enter: choose    Space: tick box",
        };
        canvas.draw_text_clip(panel.x + 40, panel.bottom() - 26, hint, FAINT(), Font::Body, clip);
    }

    fn draw_welcome(&mut self, canvas: &mut Canvas, clip: Rect, x: i32, y: i32, w: i32, bottom: i32) {
        let _ = bottom;
        canvas.draw_text_clip(x, y, &format!("Rigel {}", version()), ACCENT(), Font::Brand, clip);
        canvas.draw_text_clip(x, y + 46, "Ready to Code", TEXT(), Font::Title, clip);
        let mut ty = y + 86;
        ty = Self::paragraph(
            canvas,
            x,
            ty,
            w,
            "Private by default, ready to code.",
            TEXT(),
            clip,
        );
        ty += 8;
        ty = Self::paragraph(
            canvas,
            x,
            ty,
            w,
            "This short setup helps you choose a coding profile and, if you want, install Claude Code and Codex. Network starts OFF. Nothing is sent anywhere without your choice.",
            MUTED(),
            clip,
        );
        ty += 14;
        let card = Rect::new(x, ty, w.min(720), 136);
        let cr = RADIUS().clamp(0, 14);
        canvas.fill_round_rect_gradient(card, cr, PANEL(), crate::theme::blend(PANEL(), SURFACE(), 110));
        canvas.stroke_round_rect(card, cr, HAIRLINE());
        canvas.draw_text_clip(card.x + 20, card.y + 14, "What setup will do", WHITE(), Font::Title, clip);
        let mut ly = card.y + 50;
        for line in [
            "1. Keep the network off, or turn it on just for setup.",
            "2. Pick a coding profile. The default is Just the basics.",
            "3. Review privacy. Then install and finish.",
        ] {
            canvas.draw_text_clip(card.x + 20, ly, line, TEXT(), Font::Body, clip);
            ly += 26;
        }
        canvas.draw_text_clip(
            x,
            card.bottom() + 18,
            "Keyboard: Enter to start, or click Next with the mouse.",
            FAINT(),
            Font::Body,
            clip,
        );
    }

    fn draw_network(
        &mut self,
        canvas: &mut Canvas,
        clip: Rect,
        x: i32,
        y: i32,
        w: i32,
        bottom: i32,
        focused: Option<Control>,
    ) {
        let _ = bottom;
        canvas.draw_text_clip(
            x,
            y,
            "Choose how Rigel uses the network during setup.",
            TEXT(),
            Font::Body,
            clip,
        );
        canvas.draw_text_clip(
            x,
            y + 24,
            "Rigel keeps network interfaces DOWN at boot. The top bar badge starts as NET OFF.",
            MUTED(),
            Font::Body,
            clip,
        );
        let card_h = 96;
        let card_w = w.min(780);
        let rects = [
            Rect::new(x, y + 62, card_w, card_h),
            Rect::new(x, y + 62 + card_h + 12, card_w, card_h),
        ];
        let controls = self.controls();
        if self.network_error.is_some() {
            let err = self.network_error.clone().unwrap_or_default();
            let box_rect = Rect::new(x, y + 62, card_w, 132);
            let br = RADIUS().clamp(0, 14);
            canvas.fill_round_rect(box_rect, br, PANEL());
            canvas.stroke_round_rect(box_rect, br, ERROR());
            canvas.fill_round_rect(Rect::new(box_rect.x + 1, box_rect.y + 8, 4, box_rect.h - 16), 2, ERROR());
            canvas.draw_text_clip(box_rect.x + 20, box_rect.y + 16, "Network could not be turned on", WHITE(), Font::Title, clip);
            Self::paragraph(canvas, box_rect.x + 20, box_rect.y + 48, box_rect.w - 40, &err, TEXT(), clip);
            Self::paragraph(
                canvas,
                x,
                box_rect.bottom() + 18,
                w,
                "You can retry, continue offline, or go back. No network changes were kept if setup failed.",
                MUTED(),
                clip,
            );
            return;
        }
        if self.network_busy {
            let box_rect = Rect::new(x, y + 62, card_w, 150);
            let br = RADIUS().clamp(0, 14);
            canvas.fill_round_rect(box_rect, br, PANEL());
            canvas.stroke_round_rect(box_rect, br, ACCENT());
            canvas.draw_text_clip(box_rect.x + 20, box_rect.y + 18, "Turning network on...", WHITE(), Font::Title, clip);
            Self::paragraph(
                canvas,
                box_rect.x + 20,
                box_rect.y + 52,
                box_rect.w - 40,
                "Rigel is asking for a DHCP lease with rigel-net on. This can take a few seconds.",
                TEXT(),
                clip,
            );
            if !self.network_detail.is_empty() {
                Self::paragraph(canvas, box_rect.x + 20, box_rect.y + 106, box_rect.w - 40, &self.network_detail, MUTED(), clip);
            }
            return;
        }
        let options = [
            (
                Control::ChoiceOff,
                "Keep it offline",
                "Recommended. No DHCP, no network traffic. You can install the basics offline.",
            ),
            (
                Control::ChoiceOn,
                "Turn network on for setup",
                "Runs rigel-net on and gets a DHCP lease so setup can install coding agents from npm. You can turn it off later.",
            ),
        ];
        for (i, (control, title, desc)) in options.iter().enumerate() {
            let selected = if i == 0 {
                !self.online_choice
            } else {
                self.online_choice
            };
            let idx = controls.iter().position(|c| *c == *control).unwrap_or(i);
            Self::section_card(
                canvas,
                clip,
                rects[i],
                idx,
                title,
                desc,
                selected,
                focused == Some(*control),
                &mut self.hit_rects,
            );
        }
        Self::paragraph(
            canvas,
            x,
            rects[1].bottom() + 20,
            w,
            "Changing your mind is fine: you can go Back, or turn networking off from a shell with rigel-net off.",
            MUTED(),
            clip,
        );
    }

    fn draw_coding(
        &mut self,
        canvas: &mut Canvas,
        clip: Rect,
        x: i32,
        y: i32,
        w: i32,
        bottom: i32,
        focused: Option<Control>,
    ) {
        let _ = bottom;
        canvas.draw_text_clip(
            x,
            y,
            "Pick a coding profile. The default is Just the basics.",
            TEXT(),
            Font::Body,
            clip,
        );
        let profiles = [Profile::Basics, Profile::Web, Profile::Agent];
        let card_w = w.min(780);
        let card_h = 90;
        let gap = 10;
        for (i, profile) in profiles.iter().enumerate() {
            let rect = Rect::new(x, y + 40 + i as i32 * (card_h + gap), card_w, card_h);
            let control = Control::Profile(i);
            let idx = self.controls().iter().position(|c| *c == control).unwrap_or(i);
            Self::section_card(
                canvas,
                clip,
                rect,
                idx,
                profile.title(),
                profile.description(),
                self.profile == *profile,
                focused == Some(control),
                &mut self.hit_rects,
            );
        }
        let note_y = y + 40 + 3 * (card_h + gap) + 2;
        Self::paragraph(
            canvas,
            x,
            note_y,
            w,
            "Tools already in the live image are checked and marked ready. Extra tools and agents are installed with npm; you can change your choice later by reopening rigel-setup.",
            FAINT(),
            clip,
        );
    }

    fn draw_agents(
        &mut self,
        canvas: &mut Canvas,
        clip: Rect,
        x: i32,
        y: i32,
        w: i32,
        bottom: i32,
        focused: Option<Control>,
    ) {
        let _ = bottom;
        let enabled = self.agents_enabled();
        canvas.draw_text_clip(
            x,
            y,
            "Choose coding agents to install. Both are optional.",
            TEXT(),
            Font::Body,
            clip,
        );
        let note = if self.profile != Profile::Agent {
            "Coding agents are included in the Agent coder preloaded profile. Go Back to choose it if you want agents."
        } else if !self.network_ready {
            "Turn network on for setup to install coding agents."
        } else {
            "Network is on. Setup will install the selected agents with npm into your home folder."
        };
        let note_color = if enabled { TEXT() } else { MUTED() };
        let box_rect = Rect::new(x, y + 32, w.min(780), 68);
        let br = RADIUS().clamp(0, 14);
        canvas.fill_round_rect(box_rect, br, PANEL());
        canvas.stroke_round_rect(box_rect, br, if enabled { ACCENT() } else { HAIRLINE() });
        Self::paragraph(canvas, box_rect.x + 16, box_rect.y + 14, box_rect.w - 32, note, note_color, clip);

        let controls = self.controls();
        let rows = [
            (
                Control::AgentClaude,
                "Claude Code",
                self.agent_claude,
                "Official npm package @anthropic-ai/claude-code",
            ),
            (
                Control::AgentCodex,
                "Codex",
                self.agent_codex,
                "Official npm package @openai/codex",
            ),
        ];
        let row_h = 68;
        let row_gap = 8;
        for (i, (control, title, checked, pkg)) in rows.iter().enumerate() {
            let rect = Rect::new(x, y + 114 + i as i32 * (row_h + row_gap), w.min(780), row_h);
            let idx = controls.iter().position(|c| *c == *control).unwrap_or(i);
            Self::checkbox(
                canvas,
                clip,
                rect,
                idx,
                *checked && enabled,
                enabled,
                focused == Some(*control),
                title,
                &mut self.hit_rects,
            );
            canvas.draw_text_clip(
                rect.x + 60,
                rect.y + 40,
                pkg,
                if enabled { MUTED() } else { DISABLED() },
                Font::Body,
                clip,
            );
        }
        let explain_y = y + 114 + 2 * (row_h + row_gap) + 8;
        let mut ey = explain_y;
        ey = Self::paragraph(
            canvas,
            x,
            ey,
            w,
            "Setup downloads the packages from npm, installs them into ~/.local, and checks the real version command. Nothing is signed in for you: after setup, open the Terminal and run claude or codex to sign in yourself.",
            TEXT(),
            clip,
        );
        ey += 8;
        Self::paragraph(
            canvas,
            x,
            ey,
            w,
            "Rigel never asks for API keys or tokens, and setup does not read or save any sign-in data. Choose Skip or leave an agent unticked to install without it.",
            MUTED(),
            clip,
        );
    }

    fn draw_privacy(&mut self, canvas: &mut Canvas, clip: Rect, x: i32, y: i32, w: i32, bottom: i32) {
        let _ = bottom;
        let mut ty = y;
        ty = Self::paragraph(
            canvas,
            x,
            ty,
            w,
            "Rigel is private by default. These defaults stay in place unless you change them yourself.",
            TEXT(),
            clip,
        );
        ty += 10;
        let items = [
            ("Network stays off at boot", "No DHCP client runs at boot. The top bar shows NET OFF. Only rigel-net on (or this wizard, with your choice above) turns it on."),
            ("No telemetry", "Rigel has no analytics, crash reporter, updater or background upload. Setup writes only local files."),
            ("No secret logging", "Setup never asks for or stores API keys, tokens or sign-in data. Agent sign-in happens later in the Terminal, in the agent's own flow."),
            ("Live session", "This is a live ISO. Files saved in /home/rigel last until you power off; persistence arrives with the disk installer in a later milestone."),
            ("Your setup file", "Choices and results are saved to ~/.config/rigel/setup.toml, readable only by user rigel (mode 600)."),
        ];
        let card_h = 62;
        let card_gap = 4;
        for (title, body) in items {
            let card = Rect::new(x, ty, w.min(820), card_h);
            let cr = RADIUS().clamp(0, 12);
            canvas.fill_round_rect(card, cr, PANEL());
            canvas.stroke_round_rect(card, cr, HAIRLINE());
            canvas.draw_text_clip(card.x + 16, card.y + 5, title, WHITE(), Font::Body, clip);
            let mut ly = card.y + 24;
            for line in Self::wrap(body, card.w - 32, Font::Body).into_iter().take(2) {
                canvas.draw_text_clip(card.x + 16, ly, &line, MUTED(), Font::Body, clip);
                ly += 18;
            }
            ty += card_h + card_gap;
        }
        canvas.draw_text_clip(
            x,
            ty + 4,
            "Press Install to begin. You can go Back to change any choice.",
            FAINT(),
            Font::Body,
            clip,
        );
    }

    fn draw_row(
        canvas: &mut Canvas,
        clip: Rect,
        x: i32,
        y: i32,
        w: i32,
        row: &ResultRow,
        show_detail: bool,
    ) {
        // Table row, not a boxed card: flat panel with one hairline underneath.
        let line_rect = Rect::new(x, y, w, 27);
        let lr = (RADIUS() - 4).clamp(0, 6);
        canvas.fill_round_rect(line_rect, lr, PANEL());
        canvas.fill_rect(
            Rect::new(line_rect.x + lr, line_rect.bottom() - 1, (line_rect.w - lr * 2).max(0), 1),
            HAIRLINE(),
        );
        let status = row.status.label();
        canvas.draw_text_clip(x + 12, y + 4, row.key, TEXT(), Font::Body, clip);
        canvas.draw_text_clip(x + 122, y + 4, status, row.status.color(), Font::Body, clip);
        if show_detail && !row.detail.is_empty() {
            let max_chars = ((w - 230) / char_width(Font::Body).max(1)).max(4) as usize;
            let detail: String = row.detail.chars().take(max_chars).collect();
            canvas.draw_text_clip(x + 214, y + 4, &detail, MUTED(), Font::Body, clip);
        }
    }

    fn draw_install(
        &mut self,
        canvas: &mut Canvas,
        clip: Rect,
        x: i32,
        y: i32,
        w: i32,
        bottom: i32,
        focused: Option<Control>,
    ) {
        let _ = bottom;
        let keys = self.relevant_keys();
        let done_count = keys
            .iter()
            .filter(|k| {
                self.row(k)
                    .map(|r| matches!(r.status, Status::Ok | Status::Skipped | Status::Failed))
                    .unwrap_or(false)
            })
            .count();
        let total = keys.len().max(1);
        let header = if self.install_busy {
            format!("Installing {done_count} of {total} items...")
        } else if self.install_error.is_some() {
            "Install stopped with errors".to_string()
        } else {
            "Install complete".to_string()
        };
        canvas.draw_text_clip(x, y, &header, WHITE(), Font::Title, clip);
        // Hairline progress bar: black well, white fill, no accent colour.
        let bar = Rect::new(x, y + 34, w.min(800), 8);
        canvas.fill_round_rect(bar, 4, FIELD());
        canvas.stroke_round_rect(bar, 4, HAIRLINE());
        let inner_w = (bar.w - 2).max(0);
        let fill_w = (inner_w as f32 * (done_count as f32 / total as f32)).round() as i32;
        if fill_w > 0 {
            canvas.fill_round_rect(
                Rect::new(bar.x + 1, bar.y + 1, fill_w.min(inner_w), bar.h - 2),
                3,
                ACCENT(),
            );
        }
        let mut ly = y + 56;
        for key in &keys {
            if let Some(row) = self.row(key) {
                Self::draw_row(canvas, clip, x, ly, w.min(800), row, true);
                ly += 30;
            }
        }
        if let Some(err) = self.install_error.clone() {
            let err_y = (ly + 8).min(y + 330);
            let box_rect = Rect::new(x, err_y, w.min(800), 74);
            let br = RADIUS().clamp(0, 14);
            canvas.fill_round_rect(box_rect, br, PANEL());
            canvas.stroke_round_rect(box_rect, br, ERROR());
            canvas.fill_round_rect(Rect::new(box_rect.x + 1, box_rect.y + 8, 4, box_rect.h - 16), 2, ERROR());
            canvas.draw_text_clip(box_rect.x + 20, box_rect.y + 8, "Some items failed", WHITE(), Font::Title, clip);
            let mut ey = box_rect.y + 36;
            for line in Self::wrap(&err, box_rect.w - 28, Font::Body).into_iter().take(2) {
                canvas.draw_text_clip(box_rect.x + 14, ey, &line, TEXT(), Font::Body, clip);
                ey += 18;
            }
        } else if self.install_busy {
            let _ = focused;
            Self::paragraph(
                canvas,
                x,
                (ly + 8).min(y + 360),
                w,
                "Setup is running real install commands. Each row updates as the helper reports progress. Errors are shown here with a Retry option.",
                MUTED(),
                clip,
            );
        }
    }

    fn draw_finish(&mut self, canvas: &mut Canvas, clip: Rect, x: i32, y: i32, w: i32, bottom: i32) {
        let _ = bottom;
        let keys = self.relevant_keys();
        let mut ok_keys = Vec::new();
        let mut bad_keys = Vec::new();
        let mut skip_keys = Vec::new();
        for key in &keys {
            if let Some(row) = self.row(key) {
                match row.status {
                    Status::Ok => ok_keys.push(row),
                    Status::Failed => bad_keys.push(row),
                    Status::Skipped => skip_keys.push(row),
                    _ => bad_keys.push(row),
                }
            }
        }
        let mut ty = y;
        ty = Self::paragraph(
            canvas,
            x,
            ty,
            w,
            "Setup is saved. Here is exactly what happened.",
            TEXT(),
            clip,
        );
        ty += 6;
        let mut ly = ty;
        if !ok_keys.is_empty() {
            canvas.draw_text_clip(x, ly, &format!("Ready and verified ({})", ok_keys.len()), WHITE(), Font::Body, clip);
            ly += 22;
            for row in &ok_keys {
                Self::draw_row(canvas, clip, x, ly, w.min(800), row, true);
                ly += 30;
            }
            ly += 6;
        }
        if !bad_keys.is_empty() {
            canvas.draw_text_clip(x, ly, &format!("Failed ({})", bad_keys.len()), WHITE(), Font::Body, clip);
            ly += 22;
            for row in &bad_keys {
                Self::draw_row(canvas, clip, x, ly, w.min(800), row, true);
                ly += 30;
            }
            ly += 6;
        }
        if !skip_keys.is_empty() {
            canvas.draw_text_clip(x, ly, &format!("Skipped ({})", skip_keys.len()), MUTED(), Font::Body, clip);
            ly += 22;
            for row in &skip_keys {
                Self::draw_row(canvas, clip, x, ly, w.min(800), row, true);
                ly += 30;
            }
            ly += 6;
        }
        let note = if bad_keys.is_empty() {
            "Network stays as you chose it. Open Terminal to run claude or codex (sign in yourself), or start coding with the basic tools. The desktop stays usable offline."
        } else {
            "Some items did not install. You can reopen this wizard from the Terminal with: rigel-setup"
        };
        let note_end = Self::paragraph(canvas, x, ly + 10, w, note, MUTED(), clip);
        canvas.draw_text_clip(
            x,
            note_end + 6,
            "Saved to ~/.config/rigel/setup.toml (your user only).",
            FAINT(),
            Font::Body,
            clip,
        );
    }
}

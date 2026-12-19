//! Shell input editing and command parsing. Pure logic, so it can be tested
//! on the host.

pub const LINE_CAPACITY: usize = 128;

/// A small line editor for ASCII keyboard input.
pub struct LineEditor {
    buffer: [u8; LINE_CAPACITY],
    len: usize,
}

impl LineEditor {
    pub const fn new() -> Self {
        Self {
            buffer: [0; LINE_CAPACITY],
            len: 0,
        }
    }

    /// Adds one printable ASCII byte. Returns `false` if it was ignored.
    pub fn push(&mut self, byte: u8) -> bool {
        if !(0x20..=0x7e).contains(&byte) || self.len >= LINE_CAPACITY {
            return false;
        }
        self.buffer[self.len] = byte;
        self.len += 1;
        true
    }

    /// Removes the last byte. Returns `false` if the line was already empty.
    pub fn backspace(&mut self) -> bool {
        if self.len == 0 {
            return false;
        }
        self.len -= 1;
        true
    }

    /// Empties the line, for example after Enter.
    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn line(&self) -> &str {
        // Only printable ASCII bytes are ever pushed.
        core::str::from_utf8(&self.buffer[..self.len]).unwrap_or("")
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Default for LineEditor {
    fn default() -> Self {
        Self::new()
    }
}

/// A parsed shell command. Arguments borrow from the input line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command<'a> {
    Empty,
    Help,
    Clear,
    About,
    Mem,
    Memtest,
    Heap,
    Vmm,
    Tasks,
    Ls(&'a str),
    Cat(&'a str),
    Write { path: &'a str, text: &'a str },
    Append { path: &'a str, text: &'a str },
    Mkdir(&'a str),
    Rmdir(&'a str),
    Rm(&'a str),
    Tree,
    Df,
    Devices,
    Pci,
    Mouse,
    Disk,
    Crypt,
    Passwd,
    PasswdDisk,
    PasswdUser(&'a str),
    Whoami,
    Users,
    Useradd { name: &'a str, admin: bool },
    Userdel(&'a str),
    Su(&'a str),
    Logout,
    Stat(&'a str),
    Chmod { mode: &'a str, path: &'a str },
    Chown { user: &'a str, path: &'a str },
    NetStatus,
    NetOn,
    NetOff,
    NetConfig { ip: &'a str, prefix: &'a str, gateway: &'a str, dns: &'a str },
    NetInvalid,
    Ping(&'a str),
    Dns(&'a str),
    Arp,
    Udp { ip: &'a str, port: &'a str, text: &'a str },
    Http { host: &'a str, port: &'a str, path: &'a str, save: Option<&'a str> },
    Gui,
    Sync,
    Status,
    Format(bool),
    Run(&'a str),
    Put(&'a str),
    Ps,
    Kill(&'a str),
    Jobs,
    Wait(&'a str),
    Wc(&'a str),
    Ticks,
    Privacy,
    Version,
    Echo(&'a str),
    Unknown(&'a str),
}

/// Parses a line. Command names are case-insensitive. Extra words after a
/// command that takes no arguments are ignored.
pub fn parse(input: &str) -> Command<'_> {
    let trimmed = input.trim_start_matches(|c| c == ' ' || c == '\t');
    if trimmed.is_empty() {
        return Command::Empty;
    }
    let (name, rest) = match trimmed.find(|c: char| c == ' ' || c == '\t') {
        Some(index) => (&trimmed[..index], trimmed[index..].trim_start()),
        None => (trimmed, ""),
    };
    if name.eq_ignore_ascii_case("help") {
        Command::Help
    } else if name.eq_ignore_ascii_case("clear") {
        Command::Clear
    } else if name.eq_ignore_ascii_case("about") {
        Command::About
    } else if name.eq_ignore_ascii_case("mem") {
        Command::Mem
    } else if name.eq_ignore_ascii_case("memtest") {
        Command::Memtest
    } else if name.eq_ignore_ascii_case("heap") {
        Command::Heap
    } else if name.eq_ignore_ascii_case("vmm") {
        Command::Vmm
    } else if name.eq_ignore_ascii_case("tasks") {
        Command::Tasks
    } else if name.eq_ignore_ascii_case("ls") {
        Command::Ls(if rest.is_empty() { "/" } else { rest })
    } else if name.eq_ignore_ascii_case("cat") {
        Command::Cat(rest)
    } else if name.eq_ignore_ascii_case("write") {
        let (path, text) = split_first_word(rest);
        Command::Write { path, text }
    } else if name.eq_ignore_ascii_case("mkdir") {
        Command::Mkdir(rest)
    } else if name.eq_ignore_ascii_case("rmdir") {
        Command::Rmdir(rest)
    } else if name.eq_ignore_ascii_case("rm") {
        Command::Rm(rest)
    } else if name.eq_ignore_ascii_case("tree") {
        Command::Tree
    } else if name.eq_ignore_ascii_case("df") {
        Command::Df
    } else if name.eq_ignore_ascii_case("devices") {
        Command::Devices
    } else if name.eq_ignore_ascii_case("pci") {
        Command::Pci
    } else if name.eq_ignore_ascii_case("mouse") {
        Command::Mouse
    } else if name.eq_ignore_ascii_case("disk") {
        Command::Disk
    } else if name.eq_ignore_ascii_case("crypt") {
        Command::Crypt
    } else if name.eq_ignore_ascii_case("passwd") {
        let (target, _) = split_first_word(rest);
        if target.is_empty() {
            Command::Passwd
        } else if target.eq_ignore_ascii_case("disk") {
            Command::PasswdDisk
        } else {
            Command::PasswdUser(target)
        }
    } else if name.eq_ignore_ascii_case("whoami") {
        Command::Whoami
    } else if name.eq_ignore_ascii_case("users") {
        Command::Users
    } else if name.eq_ignore_ascii_case("useradd") {
        let (user, role) = split_first_word(rest);
        Command::Useradd {
            name: user,
            admin: role.trim().eq_ignore_ascii_case("admin"),
        }
    } else if name.eq_ignore_ascii_case("userdel") {
        let (user, _) = split_first_word(rest);
        Command::Userdel(user)
    } else if name.eq_ignore_ascii_case("su") {
        let (user, _) = split_first_word(rest);
        Command::Su(user)
    } else if name.eq_ignore_ascii_case("logout") || name.eq_ignore_ascii_case("exit") {
        Command::Logout
    } else if name.eq_ignore_ascii_case("stat") {
        Command::Stat(rest)
    } else if name.eq_ignore_ascii_case("chmod") {
        let (mode, path) = split_first_word(rest);
        Command::Chmod { mode, path }
    } else if name.eq_ignore_ascii_case("chown") {
        let (user, path) = split_first_word(rest);
        Command::Chown { user, path }
    } else if name.eq_ignore_ascii_case("net") {
        let (sub, subrest) = split_first_word(rest);
        if sub.is_empty() || sub.eq_ignore_ascii_case("status") {
            Command::NetStatus
        } else if sub.eq_ignore_ascii_case("on") {
            Command::NetOn
        } else if sub.eq_ignore_ascii_case("off") {
            Command::NetOff
        } else if sub.eq_ignore_ascii_case("config") {
            let (ip, r1) = split_first_word(subrest);
            let (prefix, r2) = split_first_word(r1);
            let (gateway, r3) = split_first_word(r2);
            let (dns, _) = split_first_word(r3);
            Command::NetConfig { ip, prefix, gateway, dns }
        } else {
            Command::NetInvalid
        }
    } else if name.eq_ignore_ascii_case("ping") {
        let (ip, _) = split_first_word(rest);
        Command::Ping(ip)
    } else if name.eq_ignore_ascii_case("dns") {
        let (host, _) = split_first_word(rest);
        Command::Dns(host)
    } else if name.eq_ignore_ascii_case("arp") {
        Command::Arp
    } else if name.eq_ignore_ascii_case("udp") {
        let (ip, r1) = split_first_word(rest);
        let (port, text) = split_first_word(r1);
        Command::Udp { ip, port, text }
    } else if name.eq_ignore_ascii_case("http") {
        let (host, r1) = split_first_word(rest);
        let (port, r2) = split_first_word(r1);
        let (path, r3) = split_first_word(r2);
        let (keyword, target) = split_first_word(r3);
        let save = if keyword.eq_ignore_ascii_case("save") && !target.is_empty() {
            Some(target)
        } else {
            None
        };
        Command::Http { host, port, path, save }
    } else if name.eq_ignore_ascii_case("gui") {
        Command::Gui
    } else if name.eq_ignore_ascii_case("status") {
        Command::Status
    } else if name.eq_ignore_ascii_case("sync") {
        Command::Sync
    } else if name.eq_ignore_ascii_case("format") {
        Command::Format(rest.trim().eq_ignore_ascii_case("confirm"))
    } else if name.eq_ignore_ascii_case("run") {
        Command::Run(rest)
    } else if name.eq_ignore_ascii_case("put") {
        let (path, _) = split_first_word(rest);
        Command::Put(path)
    } else if name.eq_ignore_ascii_case("ps") {
        Command::Ps
    } else if name.eq_ignore_ascii_case("kill") {
        Command::Kill(rest.trim())
    } else if name.eq_ignore_ascii_case("jobs") {
        Command::Jobs
    } else if name.eq_ignore_ascii_case("wait") {
        Command::Wait(rest.trim())
    } else if name.eq_ignore_ascii_case("wc") {
        Command::Wc(rest.trim())
    } else if name.eq_ignore_ascii_case("ticks")
        || name.eq_ignore_ascii_case("uptime")
    {
        Command::Ticks
    } else if name.eq_ignore_ascii_case("privacy") {
        Command::Privacy
    } else if name.eq_ignore_ascii_case("version") {
        Command::Version
    } else if name.eq_ignore_ascii_case("echo") {
        if let Some(index) = rest.find(">>") {
            let text = rest[..index].trim_end();
            let path = rest[index + 2..].trim_start();
            Command::Append { path, text }
        } else {
            Command::Echo(rest)
        }
    } else {
        Command::Unknown(name)
    }
}

fn split_first_word(input: &str) -> (&str, &str) {
    let trimmed = input.trim_start_matches(|c| c == ' ' || c == '\t');
    match trimmed.find(|c: char| c == ' ' || c == '\t') {
        Some(index) => (&trimmed[..index], trimmed[index..].trim_start()),
        None => (trimmed, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_and_backspace_edit_the_line() {
        let mut editor = LineEditor::new();
        for byte in b"helx" {
            assert!(editor.push(*byte));
        }
        assert_eq!(editor.line(), "helx");
        assert!(editor.backspace());
        assert!(editor.push(b'p'));
        assert_eq!(editor.line(), "help");
        assert_eq!(editor.len(), 4);
    }

    #[test]
    fn backspace_on_empty_line_is_ignored() {
        let mut editor = LineEditor::new();
        assert!(!editor.backspace());
        assert_eq!(editor.line(), "");
        assert!(editor.is_empty());
    }

    #[test]
    fn non_printable_input_is_ignored() {
        let mut editor = LineEditor::new();
        assert!(!editor.push(b'\n'));
        assert!(!editor.push(0x08));
        assert!(!editor.push(0x1b));
        assert!(!editor.push(0x80));
        assert!(editor.is_empty());
    }

    #[test]
    fn line_capacity_is_enforced() {
        let mut editor = LineEditor::new();
        for _ in 0..LINE_CAPACITY {
            assert!(editor.push(b'a'));
        }
        assert!(!editor.push(b'b'));
        assert_eq!(editor.len(), LINE_CAPACITY);
        editor.clear();
        assert!(editor.is_empty());
    }

    #[test]
    fn parses_built_in_commands_and_is_case_insensitive() {
        assert_eq!(parse("help"), Command::Help);
        assert_eq!(parse("  HeLp  "), Command::Help);
        assert_eq!(parse("clear"), Command::Clear);
        assert_eq!(parse("about"), Command::About);
        assert_eq!(parse("mem"), Command::Mem);
        assert_eq!(parse("memtest"), Command::Memtest);
        assert_eq!(parse("heap"), Command::Heap);
        assert_eq!(parse("vmm"), Command::Vmm);
        assert_eq!(parse("tasks"), Command::Tasks);
        assert_eq!(parse("ls"), Command::Ls("/"));
        assert_eq!(parse("ls /docs"), Command::Ls("/docs"));
        assert_eq!(parse("cat /a.txt"), Command::Cat("/a.txt"));
        assert_eq!(
            parse("write /a.txt hello world"),
            Command::Write { path: "/a.txt", text: "hello world" }
        );
        assert_eq!(parse("mkdir /docs"), Command::Mkdir("/docs"));
        assert_eq!(parse("rmdir /docs"), Command::Rmdir("/docs"));
        assert_eq!(parse("rm /a.txt"), Command::Rm("/a.txt"));
        assert_eq!(parse("tree"), Command::Tree);
        assert_eq!(parse("df"), Command::Df);
        assert_eq!(parse("devices"), Command::Devices);
        assert_eq!(parse("pci"), Command::Pci);
        assert_eq!(parse("mouse"), Command::Mouse);
        assert_eq!(parse("disk"), Command::Disk);
        assert_eq!(parse("crypt"), Command::Crypt);
        assert_eq!(parse("  CRYPT "), Command::Crypt);
        assert_eq!(parse("passwd"), Command::Passwd);
        assert_eq!(parse("  PASSWD "), Command::Passwd);
        assert_eq!(parse("net"), Command::NetStatus);
        assert_eq!(parse("net status"), Command::NetStatus);
        assert_eq!(parse("  NET ON "), Command::NetOn);
        assert_eq!(parse("net off"), Command::NetOff);
        assert_eq!(
            parse("net config 10.0.2.15 24 10.0.2.2 10.0.2.2:5353"),
            Command::NetConfig {
                ip: "10.0.2.15",
                prefix: "24",
                gateway: "10.0.2.2",
                dns: "10.0.2.2:5353",
            }
        );
        assert_eq!(parse("net config"), Command::NetConfig { ip: "", prefix: "", gateway: "", dns: "" });
        assert_eq!(parse("net bogus"), Command::NetInvalid);
        assert_eq!(parse("ping 10.0.2.2"), Command::Ping("10.0.2.2"));
        assert_eq!(parse("dns aegis.test"), Command::Dns("aegis.test"));
        assert_eq!(parse("arp"), Command::Arp);
        assert_eq!(
            parse("udp 10.0.2.2 7777 hello there"),
            Command::Udp { ip: "10.0.2.2", port: "7777", text: "hello there" }
        );
        assert_eq!(
            parse("http 10.0.2.2 8080 /hello"),
            Command::Http { host: "10.0.2.2", port: "8080", path: "/hello", save: None }
        );
        assert_eq!(
            parse("http aegis.test 8080 /hello save /net/hello.txt"),
            Command::Http {
                host: "aegis.test",
                port: "8080",
                path: "/hello",
                save: Some("/net/hello.txt"),
            }
        );
        assert_eq!(parse("gui"), Command::Gui);
        assert_eq!(parse("  GUI  "), Command::Gui);
        assert_eq!(parse("sync"), Command::Sync);
        assert_eq!(parse("format"), Command::Format(false));
        assert_eq!(parse("format confirm"), Command::Format(true));
        assert_eq!(parse("  FORMAT   ConFirm "), Command::Format(true));
        assert_eq!(parse("run hello"), Command::Run("hello"));
        assert_eq!(parse("run badptr"), Command::Run("badptr"));
        assert_eq!(parse("run"), Command::Run(""));
        assert_eq!(parse("run /bin/args one two"), Command::Run("/bin/args one two"));
        assert_eq!(parse("put /bin/hello"), Command::Put("/bin/hello"));
        assert_eq!(parse("  PS "), Command::Ps);
        assert_eq!(parse("kill 100"), Command::Kill("100"));
        assert_eq!(parse("kill"), Command::Kill(""));
        assert_eq!(parse("whoami"), Command::Whoami);
        assert_eq!(parse("users"), Command::Users);
        assert_eq!(parse("useradd alice"), Command::Useradd { name: "alice", admin: false });
        assert_eq!(parse("useradd bob admin"), Command::Useradd { name: "bob", admin: true });
        assert_eq!(parse("userdel alice"), Command::Userdel("alice"));
        assert_eq!(parse("su alice"), Command::Su("alice"));
        assert_eq!(parse("logout"), Command::Logout);
        assert_eq!(parse("exit"), Command::Logout);
        assert_eq!(parse("passwd"), Command::Passwd);
        assert_eq!(parse("passwd disk"), Command::PasswdDisk);
        assert_eq!(parse("passwd alice"), Command::PasswdUser("alice"));
        assert_eq!(parse("stat /a"), Command::Stat("/a"));
        assert_eq!(parse("chmod 640 /shared.txt"), Command::Chmod { mode: "640", path: "/shared.txt" });
        assert_eq!(parse("chown bob /shared.txt"), Command::Chown { user: "bob", path: "/shared.txt" });
        assert_eq!(parse("ticks"), Command::Ticks);
        assert_eq!(parse("uptime"), Command::Ticks);
        assert_eq!(parse("privacy"), Command::Privacy);
        assert_eq!(parse("version"), Command::Version);
        assert_eq!(parse("help me please"), Command::Help);
        assert_eq!(parse("   "), Command::Empty);
        assert_eq!(parse(""), Command::Empty);
    }

    #[test]
    fn echo_keeps_the_text_after_the_command() {
        assert_eq!(parse("echo hello aegis"), Command::Echo("hello aegis"));
        assert_eq!(parse("  echo   spaced  "), Command::Echo("spaced  "));
        assert_eq!(parse("ECHO"), Command::Echo(""));
        assert_eq!(
            parse("echo hello >> /notes.txt"),
            Command::Append { path: "/notes.txt", text: "hello" }
        );
        assert_eq!(
            parse("echo  more words  >>  /docs/a.txt"),
            Command::Append { path: "/docs/a.txt", text: "more words" }
        );
        assert_eq!(
            parse("echo >> /empty.txt"),
            Command::Append { path: "/empty.txt", text: "" }
        );
    }

    #[test]
    fn unknown_commands_report_their_name() {
        assert_eq!(parse("nope"), Command::Unknown("nope"));
        assert_eq!(parse("  frobnicate arg1 arg2"), Command::Unknown("frobnicate"));
    }
}

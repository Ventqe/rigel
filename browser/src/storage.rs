//! Plain-file storage for history and bookmarks.
//!
//! Files are simple tab-separated text so people can read or delete them with
//! any editor:
//!   history.tsv    unix_seconds <TAB> url <TAB> title
//!   bookmarks.tsv  url <TAB> title
//! Backslash, tab, newline and carriage return inside fields are escaped with
//! a backslash. Files are written atomically (temp file + rename) with mode
//! 0600 in a 0700 directory.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Keep the history file bounded; oldest entries are dropped first.
pub const MAX_HISTORY: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub timestamp: u64,
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone)]
pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Data directory: RIGEL_BROWSER_DATA_DIR, else XDG_DATA_HOME, else
    /// ~/.local/share/rigel-browser (a home directory is not required).
    pub fn default_dir() -> PathBuf {
        if let Some(dir) = std::env::var_os("RIGEL_BROWSER_DATA_DIR") {
            if !dir.is_empty() {
                return PathBuf::from(dir);
            }
        }
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg).join("rigel-browser");
            }
        }
        if let Some(home) = std::env::var_os("HOME") {
            if !home.is_empty() {
                return PathBuf::from(home).join(".local/share/rigel-browser");
            }
        }
        PathBuf::from(".rigel-browser")
    }

    #[allow(dead_code)]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn history_path(&self) -> PathBuf {
        self.dir.join("history.tsv")
    }

    pub fn bookmarks_path(&self) -> PathBuf {
        self.dir.join("bookmarks.tsv")
    }

    fn ensure_dir(&self) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }

    fn write_atomic(&self, path: &Path, content: &str) -> io::Result<()> {
        self.ensure_dir()?;
        let tmp = path.with_extension("tsv.tmp");
        fs::write(&tmp, content)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&tmp, path)
    }

    // ----- history -------------------------------------------------------

    /// Load history oldest-first. Bad lines are skipped, never fatal.
    pub fn load_history(&self) -> Vec<HistoryEntry> {
        let Ok(text) = fs::read_to_string(self.history_path()) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for line in text.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut parts = line.splitn(3, '\t');
            let (Some(ts), Some(url), Some(title)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            let Ok(timestamp) = ts.parse::<u64>() else {
                continue;
            };
            let url = unescape_field(url);
            if url.is_empty() {
                continue;
            }
            out.push(HistoryEntry {
                timestamp,
                url,
                title: unescape_field(title),
            });
        }
        out
    }

    /// Record a visit. A repeated visit to the same URL as the last entry
    /// updates that entry instead of adding a duplicate line.
    pub fn record_visit(&self, url: &str, title: &str, timestamp: u64) -> io::Result<()> {
        if url.is_empty() {
            return Ok(());
        }
        let mut entries = self.load_history();
        let fresh = HistoryEntry {
            timestamp,
            url: url.to_string(),
            title: title.to_string(),
        };
        if entries.last().map(|entry| entry.url == fresh.url).unwrap_or(false) {
            if let Some(last) = entries.last_mut() {
                *last = fresh;
            }
        } else {
            entries.push(fresh);
        }
        if entries.len() > MAX_HISTORY {
            let drop_count = entries.len() - MAX_HISTORY;
            entries.drain(0..drop_count);
        }
        let mut text = String::new();
        for entry in &entries {
            text.push_str(&format!(
                "{}\t{}\t{}\n",
                entry.timestamp,
                escape_field(&entry.url),
                escape_field(&entry.title)
            ));
        }
        self.write_atomic(&self.history_path(), &text)
    }

    /// Remove every history entry. The file stays as an empty plain file.
    pub fn clear_history(&self) -> io::Result<()> {
        self.write_atomic(&self.history_path(), "")
    }

    // ----- bookmarks -----------------------------------------------------

    pub fn load_bookmarks(&self) -> Vec<Bookmark> {
        let Ok(text) = fs::read_to_string(self.bookmarks_path()) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for line in text.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((url, title)) = line.split_once('\t') else {
                continue;
            };
            let url = unescape_field(url);
            if url.is_empty() {
                continue;
            }
            out.push(Bookmark {
                url,
                title: unescape_field(title),
            });
        }
        out
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.load_bookmarks().iter().any(|mark| mark.url == url)
    }

    fn save_bookmarks(&self, marks: &[Bookmark]) -> io::Result<()> {
        let mut text = String::new();
        for mark in marks {
            text.push_str(&format!(
                "{}\t{}\n",
                escape_field(&mark.url),
                escape_field(&mark.title)
            ));
        }
        self.write_atomic(&self.bookmarks_path(), &text)
    }

    /// Add a bookmark, or update its title when the URL is already saved.
    pub fn add_bookmark(&self, url: &str, title: &str) -> io::Result<()> {
        if url.is_empty() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "empty URL"));
        }
        let mut marks = self.load_bookmarks();
        if let Some(existing) = marks.iter_mut().find(|mark| mark.url == url) {
            existing.title = title.to_string();
        } else {
            marks.push(Bookmark {
                url: url.to_string(),
                title: title.to_string(),
            });
        }
        self.save_bookmarks(&marks)
    }

    /// Remove a bookmark. Returns true when one was removed.
    pub fn remove_bookmark(&self, url: &str) -> io::Result<bool> {
        let mut marks = self.load_bookmarks();
        let before = marks.len();
        marks.retain(|mark| mark.url != url);
        if marks.len() == before {
            return Ok(false);
        }
        self.save_bookmarks(&marks)?;
        Ok(true)
    }

    /// Toggle a bookmark. Returns true when the URL is now bookmarked.
    pub fn toggle_bookmark(&self, url: &str, title: &str) -> io::Result<bool> {
        if self.is_bookmarked(url) {
            self.remove_bookmark(url)?;
            Ok(false)
        } else {
            self.add_bookmark(url, title)?;
            Ok(true)
        }
    }
}

fn escape_field(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

fn unescape_field(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_store(tag: &str) -> Store {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "rigel-browser-test-{}-{}-{}",
            std::process::id(),
            tag,
            n
        ));
        let _ = fs::remove_dir_all(&dir);
        Store::new(dir)
    }

    #[test]
    fn history_roundtrip_and_plain_file_format() {
        let store = temp_store("history");
        store.record_visit("https://example.com/", "Example Domain", 100).unwrap();
        store
            .record_visit("https://example.org/a?b=1\tc", "Title with\ttab and\nnewline", 200)
            .unwrap();
        let loaded = store.load_history();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].url, "https://example.com/");
        assert_eq!(loaded[0].title, "Example Domain");
        assert_eq!(loaded[0].timestamp, 100);
        assert_eq!(loaded[1].url, "https://example.org/a?b=1\tc");
        assert_eq!(loaded[1].title, "Title with\ttab and\nnewline");

        let raw = fs::read_to_string(store.history_path()).unwrap();
        assert_eq!(
            raw,
            "100\thttps://example.com/\tExample Domain\n200\thttps://example.org/a?b=1\\tc\tTitle with\\ttab and\\nnewline\n"
        );
        // One visit per line, even when the title had a newline.
        assert_eq!(raw.lines().count(), 2);
    }

    #[test]
    fn history_repeated_visit_updates_last_entry() {
        let store = temp_store("dedupe");
        store.record_visit("https://example.com/", "Example", 1).unwrap();
        store.record_visit("https://example.com/", "Example Domain", 2).unwrap();
        store.record_visit("https://other.test/", "Other", 3).unwrap();
        store.record_visit("https://example.com/", "Example Domain", 4).unwrap();
        let loaded = store.load_history();
        assert_eq!(loaded.len(), 3);
        assert_eq!(loaded[0].title, "Example Domain");
        assert_eq!(loaded[0].timestamp, 2);
        assert_eq!(loaded[2].url, "https://example.com/");
        assert_eq!(loaded[2].timestamp, 4);
    }

    #[test]
    fn history_is_capped() {
        let store = temp_store("cap");
        for i in 0..(MAX_HISTORY as u64 + 5) {
            store
                .record_visit(&format!("https://example.com/{i}"), "Page", i)
                .unwrap();
        }
        let loaded = store.load_history();
        assert_eq!(loaded.len(), MAX_HISTORY);
        assert_eq!(loaded[0].url, "https://example.com/5");
        assert_eq!(loaded.last().unwrap().url, format!("https://example.com/{}", MAX_HISTORY as u64 + 4));
    }

    #[test]
    fn clear_history_empties_the_file() {
        let store = temp_store("clear");
        store.record_visit("https://example.com/", "Example", 1).unwrap();
        store.clear_history().unwrap();
        assert!(store.load_history().is_empty());
        assert_eq!(fs::read_to_string(store.history_path()).unwrap(), "");
    }

    #[test]
    fn bad_history_lines_are_skipped() {
        let store = temp_store("bad");
        fs::create_dir_all(store.dir()).unwrap();
        fs::write(
            store.history_path(),
            "# comment\ngarbage\nnotanumber\thttps://a.test/\tTitle\n12\thttps://b.test/\tGood\n",
        )
        .unwrap();
        let loaded = store.load_history();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].url, "https://b.test/");
        assert_eq!(loaded[0].title, "Good");
    }

    #[test]
    fn bookmarks_add_toggle_remove_and_reload() {
        let store = temp_store("bookmarks");
        assert!(store.load_bookmarks().is_empty());
        assert!(!store.is_bookmarked("https://example.com/"));

        assert!(store.toggle_bookmark("https://example.com/", "Example Domain").unwrap());
        assert!(store.is_bookmarked("https://example.com/"));
        assert!(store.toggle_bookmark("https://rust-lang.org/", "Rust\tLanguage").unwrap());
        assert_eq!(store.load_bookmarks().len(), 2);

        // Adding the same URL again only updates the title.
        store.add_bookmark("https://example.com/", "Example Domain!").unwrap();
        let marks = store.load_bookmarks();
        assert_eq!(marks.len(), 2);
        assert_eq!(marks[0].title, "Example Domain!");
        assert_eq!(marks[1].url, "https://rust-lang.org/");
        assert_eq!(marks[1].title, "Rust\tLanguage");

        // A fresh Store on the same directory reads the same plain files.
        let reopened = Store::new(store.dir().to_path_buf());
        assert!(reopened.is_bookmarked("https://rust-lang.org/"));

        assert!(!reopened.toggle_bookmark("https://example.com/", "x").unwrap());
        assert!(!reopened.is_bookmarked("https://example.com/"));
        assert!(!reopened.remove_bookmark("https://missing.test/").unwrap());
        assert_eq!(reopened.load_bookmarks().len(), 1);
    }

    #[test]
    fn files_are_private_on_unix() {
        use std::os::unix::fs::PermissionsExt;
        let store = temp_store("perms");
        store.record_visit("https://example.com/", "Example", 1).unwrap();
        let mode = fs::metadata(store.history_path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(store.dir()).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
    }

    #[test]
    fn field_escaping_roundtrip() {
        let raw = "back\\slash\ttab\nnew\rreturn";
        assert_eq!(unescape_field(&escape_field(raw)), raw);
        assert_eq!(escape_field("a\tb"), "a\\tb");
    }
}

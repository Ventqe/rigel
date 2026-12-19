//! Signals, per-process dispositions and wait status encoding.
//! Pure and host-testable. This milestone delivers default actions only:
//! SIGINT, SIGTERM and SIGKILL terminate the process, SIGCHLD is ignored,
//! and SIGKILL can never be ignored, blocked or caught.

/// Interrupt from the keyboard (Ctrl+C).
pub const SIGINT: u32 = 2;
/// Kill signal: cannot be ignored, blocked or caught.
pub const SIGKILL: u32 = 9;
/// Polite termination request.
pub const SIGTERM: u32 = 15;
/// Highest valid signal number supported.
pub const MAX_SIGNAL: u32 = 31;

/// What a process does when a pending signal is delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignalAction {
    Terminate,
    Ignore,
    Stop,
}

/// Default action for a signal number.
pub fn default_action(sig: u32) -> SignalAction {
    match sig {
        SIGINT | SIGTERM | SIGKILL => SignalAction::Terminate,
        // No user-space job control in this milestone; SIGCHLD is ignored.
        17 => SignalAction::Ignore,
        _ => SignalAction::Terminate,
    }
}

/// Per-process disposition. User-mode handlers are not part of milestone 14;
/// a signal is either handled by its default action or ignored (never SIGKILL).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    Default,
    Ignore,
}

/// True when `sig` is a valid signal number.
pub fn valid_signal(sig: u32) -> bool {
    (1..=MAX_SIGNAL).contains(&sig)
}

/// Human-readable signal name for status messages.
pub fn signal_name(sig: u32) -> &'static str {
    match sig {
        SIGINT => "SIGINT",
        SIGKILL => "SIGKILL",
        SIGTERM => "SIGTERM",
        11 => "SIGSEGV",
        8 => "SIGFPE",
        17 => "SIGCHLD",
        _ => "SIG?",
    }
}

/// Per-process signal state: a pending bitmask and dispositions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignalState {
    pending: u32,
    dispositions: [Disposition; (MAX_SIGNAL + 1) as usize],
}

impl Default for SignalState {
    fn default() -> Self {
        Self::new()
    }
}

impl SignalState {
    pub const fn new() -> Self {
        Self {
            pending: 0,
            dispositions: [Disposition::Default; (MAX_SIGNAL + 1) as usize],
        }
    }

    /// Queues a signal. Returns false for an invalid signal, or when a signal
    /// other than SIGKILL has been set to Ignore. SIGKILL is always queued.
    pub fn queue(&mut self, sig: u32) -> bool {
        if !valid_signal(sig) {
            return false;
        }
        if sig != SIGKILL && self.disposition(sig) == Disposition::Ignore {
            return false;
        }
        self.pending |= 1u32 << sig;
        true
    }

    /// Removes and returns the lowest pending signal, preferring SIGKILL.
    pub fn take_pending(&mut self) -> Option<u32> {
        if self.pending == 0 {
            return None;
        }
        if self.is_pending(SIGKILL) {
            self.pending &= !(1u32 << SIGKILL);
            return Some(SIGKILL);
        }
        for sig in 1..=MAX_SIGNAL {
            if self.is_pending(sig) {
                self.pending &= !(1u32 << sig);
                return Some(sig);
            }
        }
        None
    }

    pub fn is_pending(&self, sig: u32) -> bool {
        valid_signal(sig) && (self.pending & (1u32 << sig)) != 0
    }

    pub fn pending_mask(&self) -> u32 {
        self.pending
    }

    pub fn has_pending(&self) -> bool {
        self.pending != 0
    }

    pub fn clear(&mut self) {
        self.pending = 0;
    }

    pub fn clear_signal(&mut self, sig: u32) {
        if valid_signal(sig) {
            self.pending &= !(1u32 << sig);
        }
    }

    pub fn disposition(&self, sig: u32) -> Disposition {
        if valid_signal(sig) {
            self.dispositions[sig as usize]
        } else {
            Disposition::Default
        }
    }

    /// Sets the disposition. SIGKILL can never be ignored. Returns false when
    /// the signal number is invalid or the change is refused.
    pub fn set_disposition(&mut self, sig: u32, disposition: Disposition) -> bool {
        if !valid_signal(sig) {
            return false;
        }
        if sig == SIGKILL && disposition == Disposition::Ignore {
            return false;
        }
        self.dispositions[sig as usize] = disposition;
        if disposition == Disposition::Ignore {
            self.pending &= !(1u32 << sig);
        }
        true
    }

    /// Action to run for a signal: an ignored signal does nothing; everything
    /// else follows its default action (SIGKILL is always Terminate).
    pub fn action_for(&self, sig: u32) -> SignalAction {
        if sig == SIGKILL {
            return SignalAction::Terminate;
        }
        if valid_signal(sig) && self.disposition(sig) == Disposition::Ignore {
            SignalAction::Ignore
        } else {
            default_action(sig)
        }
    }
}

/// POSIX-like wait status encoding.
///
/// - Normal exit with code `c`: `(c & 0xff) << 8` (low 7 bits are 0).
/// - Killed by signal `s`: `s & 0x7f` (low 7 bits are the signal number).
///
/// Returned by `waitpid`; helper functions below decode it.
pub fn encode_exit(code: i32) -> i64 {
    ((code & 0xff) << 8) as i64
}

pub fn encode_signal(sig: u32) -> i64 {
    (sig & 0x7f) as i64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitStatus {
    Exited(i32),
    Signaled(u32),
}

pub fn decode_wait_status(status: i64) -> WaitStatus {
    let raw = status as u32;
    let low = raw & 0x7f;
    if low == 0 {
        WaitStatus::Exited(((raw >> 8) & 0xff) as i32)
    } else {
        WaitStatus::Signaled(low)
    }
}

pub fn wifexited(status: i64) -> bool {
    ((status as u32) & 0x7f) == 0
}

pub fn wexitstatus(status: i64) -> i32 {
    (((status as u32) >> 8) & 0xff) as i32
}

pub fn wifsignaled(status: i64) -> bool {
    let low = (status as u32) & 0x7f;
    low != 0 && low != 0x7f
}

pub fn wtermsig(status: i64) -> u32 {
    (status as u32) & 0x7f
}

/// Short text for wait/kill messages.
pub fn status_text(status: i64) -> alloc::string::String {
    use alloc::format;
    match decode_wait_status(status) {
        WaitStatus::Exited(code) => format!("exited with code {}", code),
        WaitStatus::Signaled(sig) => {
            format!("killed by signal {} ({})", sig, signal_name(sig))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_and_signal_status_encoding_round_trips() {
        assert_eq!(encode_exit(0), 0);
        assert!(wifexited(encode_exit(0)));
        assert!(!wifsignaled(encode_exit(0)));
        assert_eq!(wexitstatus(encode_exit(0)), 0);

        let status = encode_exit(42);
        assert_eq!(status, 42 << 8);
        assert!(wifexited(status));
        assert!(!wifsignaled(status));
        assert_eq!(wexitstatus(status), 42);
        assert_eq!(decode_wait_status(status), WaitStatus::Exited(42));

        // Codes are kept in eight bits like POSIX.
        assert_eq!(decode_wait_status(encode_exit(300)), WaitStatus::Exited(44));
        assert_eq!(decode_wait_status(encode_exit(-1)), WaitStatus::Exited(255));
    }

    #[test]
    fn signal_status_encoding_round_trips() {
        for sig in [SIGINT, SIGKILL, SIGTERM, 11u32] {
            let status = encode_signal(sig);
            assert_eq!(status, sig as i64);
            assert!(!wifexited(status));
            assert!(wifsignaled(status));
            assert_eq!(wtermsig(status), sig);
            assert_eq!(decode_wait_status(status), WaitStatus::Signaled(sig));
        }
        assert_eq!(status_text(encode_signal(SIGKILL)), "killed by signal 9 (SIGKILL)");
        assert_eq!(status_text(encode_exit(7)), "exited with code 7");
    }

    #[test]
    fn default_actions_match_milestone_14_rules() {
        assert_eq!(default_action(SIGINT), SignalAction::Terminate);
        assert_eq!(default_action(SIGTERM), SignalAction::Terminate);
        assert_eq!(default_action(SIGKILL), SignalAction::Terminate);
        assert_eq!(default_action(17), SignalAction::Ignore);
        assert!(valid_signal(1));
        assert!(valid_signal(MAX_SIGNAL));
        assert!(!valid_signal(0));
        assert!(!valid_signal(MAX_SIGNAL + 1));
        assert_eq!(signal_name(SIGTERM), "SIGTERM");
        assert_eq!(signal_name(SIGKILL), "SIGKILL");
        assert_eq!(signal_name(SIGINT), "SIGINT");
        assert_eq!(signal_name(31), "SIG?");
    }

    #[test]
    fn pending_signals_are_deduplicated_and_delivered_in_order() {
        let mut state = SignalState::new();
        assert!(!state.has_pending());
        assert_eq!(state.take_pending(), None);
        assert!(state.queue(SIGTERM));
        assert!(state.queue(SIGTERM));
        assert!(state.queue(SIGINT));
        assert!(state.is_pending(SIGTERM));
        assert_eq!(state.pending_mask().count_ones(), 2);
        // SIGINT is lower than SIGTERM, so it is delivered first.
        assert_eq!(state.take_pending(), Some(SIGINT));
        assert!(!state.is_pending(SIGINT));
        assert_eq!(state.take_pending(), Some(SIGTERM));
        assert_eq!(state.take_pending(), None);
        assert!(!state.queue(0));
        assert!(!state.queue(MAX_SIGNAL + 1));
    }

    #[test]
    fn sigkill_is_always_pending_and_preferred() {
        let mut state = SignalState::new();
        assert!(state.queue(SIGTERM));
        assert!(state.queue(SIGKILL));
        assert!(state.queue(SIGKILL));
        assert!(state.is_pending(SIGKILL));
        assert_eq!(state.take_pending(), Some(SIGKILL));
        assert_eq!(state.take_pending(), Some(SIGTERM));
    }

    #[test]
    fn dispositions_ignore_signals_but_never_sigkill() {
        let mut state = SignalState::new();
        assert_eq!(state.action_for(SIGTERM), SignalAction::Terminate);
        assert!(state.set_disposition(SIGTERM, Disposition::Ignore));
        assert_eq!(state.action_for(SIGTERM), SignalAction::Ignore);
        assert!(!state.queue(SIGTERM));
        assert!(!state.is_pending(SIGTERM));
        assert!(!state.set_disposition(SIGKILL, Disposition::Ignore));
        assert_eq!(state.disposition(SIGKILL), Disposition::Default);
        assert_eq!(state.action_for(SIGKILL), SignalAction::Terminate);
        assert!(state.queue(SIGKILL));
        // Ignoring a signal drops any pending copy; clearing works too.
        state.set_disposition(SIGINT, Disposition::Default);
        assert!(state.queue(SIGINT));
        assert!(state.set_disposition(SIGINT, Disposition::Ignore));
        assert!(!state.is_pending(SIGINT));
        assert!(!state.queue(SIGTERM));
        assert!(state.set_disposition(SIGTERM, Disposition::Default));
        assert!(state.queue(SIGTERM));
        assert!(state.is_pending(SIGTERM));
        state.clear_signal(SIGTERM);
        state.clear();
        assert!(!state.has_pending());
        assert!(!state.set_disposition(0, Disposition::Ignore));
        assert!(!state.set_disposition(99, Disposition::Ignore));
    }
}

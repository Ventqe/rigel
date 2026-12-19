//! Logged-in session, accounts inside the encrypted AegisFS and password rules.
//!
//! The account store lives in `/etc/users` (owner-only, uid 0) inside the
//! in-memory AegisFS, so it is only written to the encrypted data disk by
//! `sync`. Only PBKDF2-HMAC-SHA256 hashes with fresh random salts are stored;
//! plaintext passwords are never stored or logged.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use kernel::perms::Actor;
use kernel::users::{
    Account, Users, OWNER_GID, OWNER_NAME, OWNER_UID, PASSWORD_ITERATIONS, SALT_LEN, USERS_GID,
};

use crate::kfs;
use crate::rng;
use crate::sync::SpinLock;

const USERS_PATH: &str = "/etc/users";

#[derive(Clone)]
struct Session {
    name: String,
    uid: u32,
    gid: u32,
    is_admin: bool,
    logged_in: bool,
}

static USERS_STORE: SpinLock<Option<Users>> = SpinLock::new(None);
static SESSION: SpinLock<Option<Session>> = SpinLock::new(None);

fn owner_session() -> Session {
    Session {
        name: String::from(OWNER_NAME),
        uid: OWNER_UID,
        gid: OWNER_GID,
        is_admin: true,
        logged_in: true,
    }
}

fn ensure_initialized() {
    if USERS_STORE.lock().is_none() {
        *USERS_STORE.lock() = Some(Users::new());
    }
    if SESSION.lock().is_none() {
        *SESSION.lock() = Some(owner_session());
    }
}

fn with_users<R>(f: impl FnOnce(&mut Users) -> R) -> R {
    ensure_initialized();
    let mut guard = USERS_STORE.lock();
    let users = guard.get_or_insert_with(Users::new);
    f(users)
}

fn set_session(account: &Account) {
    *SESSION.lock() = Some(Session {
        name: account.name.clone(),
        uid: account.uid,
        gid: account.gid,
        is_admin: account.admin,
        logged_in: true,
    });
}

/// Loads `/etc/users` from the in-memory filesystem (after a disk restore or
/// unlock). Missing or unreadable stores start with only the built-in owner.
pub fn init_from_filesystem() {
    let mut loaded = Users::new();
    if let Ok(bytes) = kfs::read_raw(USERS_PATH) {
        if let Ok(text) = core::str::from_utf8(&bytes) {
            if let Ok(parsed) = Users::load(text) {
                loaded = parsed;
            }
        }
    }
    *USERS_STORE.lock() = Some(loaded);
    *SESSION.lock() = Some(owner_session());
}

/// Resets accounts after `format confirm` or a locked disk: only the built-in
/// owner remains and the session is the fresh-disk owner session.
pub fn reset_to_owner() {
    *USERS_STORE.lock() = Some(Users::new());
    *SESSION.lock() = Some(owner_session());
}

/// True when at least one account other than the built-in owner exists.
pub fn has_users() -> bool {
    with_users(|users| users.has_users())
}

/// Permission actor for the logged-in session.
pub fn actor() -> Actor {
    ensure_initialized();
    let guard = SESSION.lock();
    let session = guard.as_ref().expect("session is initialized");
    Actor {
        uid: session.uid,
        gid: session.gid,
        is_admin: session.is_admin,
    }
}

pub fn current_name() -> String {
    ensure_initialized();
    SESSION
        .lock()
        .as_ref()
        .map(|session| session.name.clone())
        .unwrap_or_else(|| String::from(OWNER_NAME))
}

pub fn current_uid() -> u32 {
    actor().uid
}

pub fn is_admin() -> bool {
    actor().is_admin
}

fn role_text(admin: bool) -> &'static str {
    if admin {
        "admin"
    } else {
        "normal user"
    }
}

/// Short description such as `alice (uid 1000, normal user)`.
pub fn current_description() -> String {
    let actor = actor();
    format!(
        "{} (uid {}, {})",
        current_name(),
        actor.uid,
        role_text(actor.is_admin)
    )
}

/// Account row for `users`; contains no salt or hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserRow {
    pub name: String,
    pub uid: u32,
    pub admin: bool,
    pub password_set: bool,
}

pub fn list_users() -> Vec<UserRow> {
    with_users(|users| {
        users
            .accounts()
            .iter()
            .map(|account| UserRow {
                name: account.name.clone(),
                uid: account.uid,
                admin: account.admin,
                password_set: account.password_set,
            })
            .collect()
    })
}

pub fn display_name_for_uid(uid: u32) -> String {
    with_users(|users| {
        users
            .find_uid(uid)
            .map(|account| account.name.clone())
            .unwrap_or_else(|| format!("uid{}", uid))
    })
}

pub fn group_name(gid: u32) -> String {
    match gid {
        OWNER_GID => String::from("owner"),
        USERS_GID => String::from("users"),
        other => format!("gid{}", other),
    }
}

/// Resolves a user name to `(uid, gid, admin)`.
pub fn lookup(name: &str) -> Option<(u32, u32, bool)> {
    with_users(|users| users.find(name).map(|a| (a.uid, a.gid, a.admin)))
}

fn verify_for_login(users: &Users, name: &str, password: &str) -> bool {
    if let Some(account) = users.find(name) {
        // The built-in owner with no password can only be used on a fresh
        // disk where no other account exists. Once accounts exist, owner needs
        // a password (set with `passwd owner` as admin).
        if name == OWNER_NAME && !account.password_set {
            return password.is_empty() && !users.has_users();
        }
        if !account.password_set {
            return false;
        }
        return users.verify(name, password);
    }
    false
}

/// Checks a password for the login prompt; on success the session becomes
/// that account.
pub fn login(name: &str, password: &str) -> Result<(), String> {
    let account = with_users(|users| {
        if verify_for_login(users, name, password) {
            users.find(name).cloned()
        } else {
            None
        }
    });
    match account {
        Some(account) => {
            set_session(&account);
            Ok(())
        }
        None => Err(String::from("wrong user name or password")),
    }
}

/// Switches user for `su`. An admin may switch without a password by passing
/// `None`; everyone else needs the target account's password.
pub fn su(name: &str, password: Option<&str>) -> Result<(), String> {
    ensure_initialized();
    let admin = is_admin();
    if admin && password.is_none() {
        let account = with_users(|users| users.find(name).cloned());
        return match account {
            Some(account) => {
                set_session(&account);
                Ok(())
            }
            None => Err(String::from("no such user")),
        };
    }
    let account = with_users(|users| {
        if verify_for_login(users, name, password.unwrap_or("")) {
            users.find(name).cloned()
        } else {
            None
        }
    });
    match account {
        Some(account) => {
            set_session(&account);
            Ok(())
        }
        None => Err(String::from("authentication failed")),
    }
}

pub fn logout() {
    ensure_initialized();
    if let Some(session) = SESSION.lock().as_mut() {
        session.logged_in = false;
    }
}

fn ensure_etc() -> Result<(), kernel::fs::FsError> {
    if kfs::meta_raw("/etc").is_err() {
        kfs::mkdir_system("/etc", OWNER_UID, OWNER_GID, 0o755)?;
    }
    Ok(())
}

fn ensure_home(name: &str, uid: u32, gid: u32) -> Result<(), kernel::fs::FsError> {
    if kfs::meta_raw("/home").is_err() {
        kfs::mkdir_system("/home", OWNER_UID, OWNER_GID, 0o755)?;
    }
    let path = format!("/home/{}", name);
    if kfs::meta_raw(&path).is_err() {
        kfs::mkdir_system(&path, uid, gid, 0o700)?;
    } else {
        kfs::set_meta_system(&path, uid, gid, 0o700)?;
    }
    Ok(())
}

fn save_store(users: &Users) -> Result<(), kernel::fs::FsError> {
    ensure_etc()?;
    kfs::write_file_system(USERS_PATH, users.encode().as_bytes(), OWNER_UID, OWNER_GID, 0o600)
}

/// Creates an account and its private home folder. Admin only. The password
/// is hashed with a fresh random salt; the plaintext is never stored.
pub fn useradd(name: &str, admin: bool, password: &str) -> Result<String, String> {
    if !is_admin() {
        return Err(String::from("only an admin can add users"));
    }
    let salt: [u8; SALT_LEN] = rng::random_bytes();
    ensure_initialized();
    let mut guard = USERS_STORE.lock();
    let users = guard.as_mut().ok_or_else(|| String::from("accounts are not ready"))?;
    let account = users
        .add_user(name, admin, password, salt, PASSWORD_ITERATIONS)
        .map_err(|error| error.as_str().to_string())?
        .clone();
    if let Err(error) = ensure_home(&account.name, account.uid, account.gid) {
        let _ = users.remove_user(name);
        return Err(format!("could not create home folder ({})", error.as_str()));
    }
    if let Err(error) = save_store(users) {
        let _ = users.remove_user(name);
        return Err(format!("could not save accounts ({})", error.as_str()));
    }
    Ok(format!(
        "Created user '{}' (uid {}, {}) with private home /home/{}.",
        account.name,
        account.uid,
        role_text(account.admin),
        account.name
    ))
}

/// Deletes an account. Admin only; the built-in owner and the last admin
/// cannot be removed.
pub fn userdel(name: &str) -> Result<String, String> {
    if !is_admin() {
        return Err(String::from("only an admin can remove users"));
    }
    if name == current_name() {
        return Err(String::from("cannot remove the logged-in user"));
    }
    ensure_initialized();
    let mut guard = USERS_STORE.lock();
    let users = guard.as_mut().ok_or_else(|| String::from("accounts are not ready"))?;
    let backup = users.clone();
    let removed = users
        .remove_user(name)
        .map_err(|error| error.as_str().to_string())?;
    if let Err(error) = save_store(users) {
        // Put the previous store back if the account file could not be saved.
        *users = backup;
        return Err(format!("could not save accounts ({})", error.as_str()));
    }
    Ok(format!(
        "Deleted user '{}' (uid {}). Home folder /home/{} was kept.",
        removed.name, removed.uid, removed.name
    ))
}

/// Verifies the current password of `name` for a password change.
pub fn verify_current_password(name: &str, password: &str) -> bool {
    with_users(|users| {
        let Some(account) = users.find(name) else {
            return false;
        };
        if !account.password_set {
            return name == OWNER_NAME && password.is_empty();
        }
        users.verify(name, password)
    })
}

/// Sets a new password with a fresh random salt and saves `/etc/users`.
/// A normal user may only change their own password; an admin may change any.
pub fn set_password(name: &str, new_password: &str) -> Result<String, String> {
    let self_change = name == current_name();
    if !self_change && !is_admin() {
        return Err(String::from("only an admin can change another user's password"));
    }
    let salt: [u8; SALT_LEN] = rng::random_bytes();
    ensure_initialized();
    let mut guard = USERS_STORE.lock();
    let users = guard.as_mut().ok_or_else(|| String::from("accounts are not ready"))?;
    users
        .set_password(name, new_password, salt, PASSWORD_ITERATIONS)
        .map_err(|error| error.as_str().to_string())?;
    if let Err(error) = save_store(users) {
        return Err(format!("could not save accounts ({})", error.as_str()));
    }
    Ok(format!("Password changed for '{}'.", name))
}

/// True when the named account exists.
/// True when the built-in owner account has a password set.
pub fn owner_password_set() -> bool {
    let guard = USERS_STORE.lock();
    guard
        .as_ref()
        .and_then(|users| users.find(OWNER_NAME))
        .map(|account| account.password_set)
        .unwrap_or(false)
}

pub fn exists(name: &str) -> bool {
    with_users(|users| users.find(name).is_some())
}

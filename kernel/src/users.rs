//! User accounts and password hashing for Aegis.
//!
//! Pure and host-testable. The account store lives in the encrypted AegisFS
//! file `/etc/users` (one text line per account) and holds only a fresh random
//! salt and a PBKDF2-HMAC-SHA256 hash for each password, never the plaintext.
//! The built-in `owner` account (uid 0, admin) always exists.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write;

use crate::crypto::{constant_time_eq, pbkdf2_hmac_sha256};

/// Name of the built-in admin account.
pub const OWNER_NAME: &str = "owner";
/// User id of the built-in owner / admin.
pub const OWNER_UID: u32 = 0;
/// Group id of the built-in owner group.
pub const OWNER_GID: u32 = 0;
/// Group id of the shared `users` group.
pub const USERS_GID: u32 = 100;
/// First user id assigned to a newly created account.
pub const FIRST_UID: u32 = 1000;
/// Salt length in bytes for each password hash.
pub const SALT_LEN: usize = 16;
/// Hash length in bytes (SHA-256 output).
pub const HASH_LEN: usize = 32;
/// PBKDF2 iteration count used for new password hashes.
pub const PASSWORD_ITERATIONS: u32 = 2_000;
/// Maximum user name length.
pub const MAX_NAME_LEN: usize = 24;
/// Maximum password length in bytes.
pub const MAX_PASSWORD_LEN: usize = 128;

const MAX_ITERATIONS: u32 = 1_000_000;

/// One stored user account. No plaintext password is kept here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub admin: bool,
    pub password_set: bool,
    pub salt: [u8; SALT_LEN],
    pub hash: [u8; HASH_LEN],
    pub iterations: u32,
}

impl Account {
    fn owner() -> Self {
        Self {
            name: String::from(OWNER_NAME),
            uid: OWNER_UID,
            gid: OWNER_GID,
            admin: true,
            password_set: false,
            salt: [0; SALT_LEN],
            hash: [0; HASH_LEN],
            iterations: PASSWORD_ITERATIONS,
        }
    }
}

/// Why a user operation was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserError {
    InvalidName,
    NameExists,
    NotFound,
    EmptyPassword,
    PasswordTooLong,
    WrongPassword,
    LastAdmin,
    OwnerProtected,
    BadStore,
}

impl UserError {
    pub fn as_str(self) -> &'static str {
        match self {
            UserError::InvalidName => "user name must be 1-24 lowercase letters, digits, '_' or '-'",
            UserError::NameExists => "user already exists",
            UserError::NotFound => "no such user",
            UserError::EmptyPassword => "password cannot be empty",
            UserError::PasswordTooLong => "password is too long",
            UserError::WrongPassword => "wrong password",
            UserError::LastAdmin => "cannot remove the last admin",
            UserError::OwnerProtected => "cannot remove the built-in owner",
            UserError::BadStore => "invalid user database",
        }
    }
}

impl core::fmt::Display for UserError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Hashes `password` with PBKDF2-HMAC-SHA256 and a per-user salt.
pub fn hash_password(password: &str, salt: &[u8; SALT_LEN], iterations: u32) -> [u8; HASH_LEN] {
    let mut out = [0u8; HASH_LEN];
    pbkdf2_hmac_sha256(password.as_bytes(), salt, iterations, &mut out);
    out
}

/// Checks `password` against a stored salt, iteration count and hash.
pub fn verify_hash(
    password: &str,
    salt: &[u8; SALT_LEN],
    iterations: u32,
    expected: &[u8; HASH_LEN],
) -> bool {
    let actual = hash_password(password, salt, iterations);
    constant_time_eq(&actual, expected)
}

fn is_valid_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_NAME_LEN {
        return false;
    }
    name.bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-')
}

fn validate_password(password: &str) -> Result<(), UserError> {
    if password.is_empty() {
        return Err(UserError::EmptyPassword);
    }
    if password.len() > MAX_PASSWORD_LEN {
        return Err(UserError::PasswordTooLong);
    }
    Ok(())
}

/// Encodes bytes as lowercase hexadecimal.
pub fn hex_encode(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Decodes lowercase (or uppercase) hexadecimal. Returns `None` on bad input.
pub fn hex_decode(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut index = 0usize;
    while index < bytes.len() {
        let high = hex_digit(bytes[index])?;
        let low = hex_digit(bytes[index + 1])?;
        out.push((high << 4) | low);
        index += 2;
    }
    Some(out)
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The account store. The built-in owner is always present.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Users {
    accounts: Vec<Account>,
}

impl Default for Users {
    fn default() -> Self {
        Self::new()
    }
}

impl Users {
    /// A fresh store with only the built-in owner account.
    pub fn new() -> Self {
        Self {
            accounts: alloc::vec![Account::owner()],
        }
    }

    /// Parses `/etc/users`. A missing owner record is inserted at the front so
    /// simple or old files still load.
    pub fn load(text: &str) -> Result<Self, UserError> {
        let mut accounts: Vec<Account> = Vec::new();
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.split(':').collect();
            if fields.len() != 7 {
                return Err(UserError::BadStore);
            }
            let name = fields[0];
            if !is_valid_name(name) {
                return Err(UserError::BadStore);
            }
            let uid: u32 = fields[1].parse().map_err(|_| UserError::BadStore)?;
            let admin = match fields[2] {
                "admin" => true,
                "user" => false,
                _ => return Err(UserError::BadStore),
            };
            let gid: u32 = fields[3].parse().map_err(|_| UserError::BadStore)?;
            let salt_bytes = hex_decode(fields[4]).ok_or(UserError::BadStore)?;
            if salt_bytes.len() != SALT_LEN {
                return Err(UserError::BadStore);
            }
            let mut salt = [0u8; SALT_LEN];
            salt.copy_from_slice(&salt_bytes);
            let (password_set, hash) = if fields[5] == "-" {
                (false, [0u8; HASH_LEN])
            } else {
                let hash_bytes = hex_decode(fields[5]).ok_or(UserError::BadStore)?;
                if hash_bytes.len() != HASH_LEN {
                    return Err(UserError::BadStore);
                }
                let mut hash = [0u8; HASH_LEN];
                hash.copy_from_slice(&hash_bytes);
                (true, hash)
            };
            let iterations: u32 = fields[6].parse().map_err(|_| UserError::BadStore)?;
            if iterations == 0 || iterations > MAX_ITERATIONS {
                return Err(UserError::BadStore);
            }
            if name == OWNER_NAME {
                if uid != OWNER_UID || gid != OWNER_GID || !admin {
                    return Err(UserError::BadStore);
                }
            } else if uid == OWNER_UID {
                return Err(UserError::BadStore);
            }
            if accounts.iter().any(|account| account.name == name || account.uid == uid) {
                return Err(UserError::BadStore);
            }
            accounts.push(Account {
                name: name.to_string(),
                uid,
                gid,
                admin,
                password_set,
                salt,
                hash,
                iterations,
            });
        }

        match accounts.iter().position(|account| account.name == OWNER_NAME) {
            Some(0) => {}
            Some(index) => {
                let owner = accounts.remove(index);
                accounts.insert(0, owner);
            }
            None => accounts.insert(0, Account::owner()),
        }
        Ok(Self { accounts })
    }

    /// Serialises the store. The result contains hashes and salts only.
    pub fn encode(&self) -> String {
        let mut out = String::new();
        let mut ordered: Vec<&Account> = self.accounts.iter().collect();
        ordered.sort_by_key(|account| if account.name == OWNER_NAME { 0 } else { account.uid });
        for account in ordered {
            let role = if account.admin { "admin" } else { "user" };
            let hash = if account.password_set {
                hex_encode(&account.hash)
            } else {
                String::from("-")
            };
            let _ = writeln!(
                &mut out,
                "{}:{}:{}:{}:{}:{}:{}",
                account.name,
                account.uid,
                role,
                account.gid,
                hex_encode(&account.salt),
                hash,
                account.iterations
            );
        }
        out
    }

    pub fn accounts(&self) -> &[Account] {
        &self.accounts
    }

    pub fn find(&self, name: &str) -> Option<&Account> {
        self.accounts.iter().find(|account| account.name == name)
    }

    pub fn find_uid(&self, uid: u32) -> Option<&Account> {
        self.accounts.iter().find(|account| account.uid == uid)
    }

    /// True when at least one account besides the built-in owner exists.
    pub fn has_users(&self) -> bool {
        self.accounts
            .iter()
            .any(|account| account.name != OWNER_NAME)
    }

    /// Number of admin accounts, including the built-in owner.
    pub fn admin_count(&self) -> usize {
        self.accounts.iter().filter(|account| account.admin).count()
    }

    /// Adds a user with a fresh password hash. New uids start at 1000.
    pub fn add_user(
        &mut self,
        name: &str,
        admin: bool,
        password: &str,
        salt: [u8; SALT_LEN],
        iterations: u32,
    ) -> Result<&Account, UserError> {
        if !is_valid_name(name) || name == OWNER_NAME {
            return Err(UserError::InvalidName);
        }
        if self.find(name).is_some() {
            return Err(UserError::NameExists);
        }
        validate_password(password)?;
        let iterations = if iterations == 0 {
            PASSWORD_ITERATIONS
        } else {
            iterations
        };
        let max_uid = self
            .accounts
            .iter()
            .map(|account| account.uid)
            .max()
            .unwrap_or(OWNER_UID);
        let uid = if max_uid >= FIRST_UID {
            max_uid.checked_add(1).ok_or(UserError::InvalidName)?
        } else {
            FIRST_UID
        };
        let hash = hash_password(password, &salt, iterations);
        self.accounts.push(Account {
            name: name.to_string(),
            uid,
            gid: USERS_GID,
            admin,
            password_set: true,
            salt,
            hash,
            iterations,
        });
        Ok(self.accounts.last().expect("account was just pushed"))
    }

    /// Removes a user. The last admin and the built-in owner are protected.
    pub fn remove_user(&mut self, name: &str) -> Result<Account, UserError> {
        let index = self
            .accounts
            .iter()
            .position(|account| account.name == name)
            .ok_or(UserError::NotFound)?;
        if self.accounts[index].admin && self.admin_count() <= 1 {
            return Err(UserError::LastAdmin);
        }
        if name == OWNER_NAME {
            return Err(UserError::OwnerProtected);
        }
        Ok(self.accounts.remove(index))
    }

    /// Sets a new password hash for `name` (used by admins and `su`).
    pub fn set_password(
        &mut self,
        name: &str,
        password: &str,
        salt: [u8; SALT_LEN],
        iterations: u32,
    ) -> Result<(), UserError> {
        validate_password(password)?;
        let iterations = if iterations == 0 {
            PASSWORD_ITERATIONS
        } else {
            iterations
        };
        let account = self
            .accounts
            .iter_mut()
            .find(|account| account.name == name)
            .ok_or(UserError::NotFound)?;
        account.salt = salt;
        account.hash = hash_password(password, &salt, iterations);
        account.iterations = iterations;
        account.password_set = true;
        Ok(())
    }

    /// Changes a user's own password after checking the current one.
    pub fn change_password(
        &mut self,
        name: &str,
        current: &str,
        new_password: &str,
        salt: [u8; SALT_LEN],
        iterations: u32,
    ) -> Result<(), UserError> {
        let password_set = {
            let account = self
                .accounts
                .iter()
                .find(|account| account.name == name)
                .ok_or(UserError::NotFound)?;
            account.password_set
        };
        if password_set {
            if !self.verify(name, current) {
                return Err(UserError::WrongPassword);
            }
        } else if !(name == OWNER_NAME && current.is_empty()) {
            return Err(UserError::WrongPassword);
        }
        self.set_password(name, new_password, salt, iterations)
    }

    /// Verifies a password. The owner with no password set accepts only an
    /// empty password; every other account with no password rejects all input.
    pub fn verify(&self, name: &str, password: &str) -> bool {
        let Some(account) = self.find(name) else {
            return false;
        };
        if !account.password_set {
            return name == OWNER_NAME && password.is_empty();
        }
        verify_hash(password, &account.salt, account.iterations, &account.hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn salt(seed: u8) -> [u8; SALT_LEN] {
        let mut out = [0u8; SALT_LEN];
        for (index, byte) in out.iter_mut().enumerate() {
            *byte = seed.wrapping_add(index as u8);
        }
        out
    }

    fn store_with_alice_bob() -> Users {
        let mut users = Users::new();
        users.add_user("alice", false, "alicepw", salt(1), PASSWORD_ITERATIONS).unwrap();
        users.add_user("bob", false, "bobpw", salt(2), PASSWORD_ITERATIONS).unwrap();
        users
    }

    #[test]
    fn hash_is_deterministic_and_salt_changes_it() {
        let first = hash_password("secret", &salt(1), 10);
        let again = hash_password("secret", &salt(1), 10);
        assert_eq!(first, again);
        let other_salt = hash_password("secret", &salt(2), 10);
        assert_ne!(first, other_salt);
        let other_password = hash_password("secret2", &salt(1), 10);
        assert_ne!(first, other_password);
        assert_eq!(first.len(), HASH_LEN);
    }

    #[test]
    fn verify_accepts_only_the_right_password() {
        let s = salt(3);
        let hash = hash_password("correct horse", &s, 20);
        assert!(verify_hash("correct horse", &s, 20, &hash));
        assert!(!verify_hash("correct hors", &s, 20, &hash));
        assert!(!verify_hash("Correct horse", &s, 20, &hash));
        assert!(!verify_hash("", &s, 20, &hash));
    }

    #[test]
    fn hex_round_trips_and_rejects_bad_input() {
        let bytes = [0u8, 1, 15, 16, 127, 128, 255];
        let text = hex_encode(&bytes);
        assert_eq!(text, "00010f107f80ff");
        assert_eq!(hex_decode(&text).unwrap(), bytes);
        assert_eq!(hex_decode("00010F"), Some(alloc::vec![0, 1, 15]));
        assert_eq!(hex_decode("0"), None);
        assert_eq!(hex_decode("zz"), None);
    }

    #[test]
    fn fresh_store_has_only_owner_with_no_users() {
        let users = Users::new();
        assert_eq!(users.accounts().len(), 1);
        assert_eq!(users.accounts()[0].name, OWNER_NAME);
        assert_eq!(users.accounts()[0].uid, OWNER_UID);
        assert!(users.accounts()[0].admin);
        assert!(!users.accounts()[0].password_set);
        assert!(!users.has_users());
        assert_eq!(users.admin_count(), 1);
        assert!(users.verify(OWNER_NAME, ""));
        assert!(!users.verify(OWNER_NAME, "anything"));
    }

    #[test]
    fn add_user_allocates_uids_gids_and_hashes_password() {
        let mut users = Users::new();
        let alice = users.add_user("alice", false, "alicepw", salt(1), 10).unwrap().clone();
        assert_eq!(alice.uid, FIRST_UID);
        assert_eq!(alice.gid, USERS_GID);
        assert!(!alice.admin);
        assert!(alice.password_set);
        let bob = users.add_user("bob-2", true, "bobpw", salt(2), 10).unwrap().clone();
        assert_eq!(bob.uid, FIRST_UID + 1);
        assert!(bob.admin);
        assert!(users.has_users());
        assert_eq!(users.admin_count(), 2);
        assert!(users.verify("alice", "alicepw"));
        assert!(!users.verify("alice", "wrong"));
        assert!(users.verify("bob-2", "bobpw"));
        assert!(users.find_uid(FIRST_UID).is_some());
        assert_eq!(users.find_uid(OWNER_UID).unwrap().name, OWNER_NAME);
    }

    #[test]
    fn add_user_rejects_bad_names_duplicates_and_bad_passwords() {
        let mut users = Users::new();
        assert_eq!(
            users.add_user("Alice", false, "pw", salt(1), 10).unwrap_err(),
            UserError::InvalidName
        );
        assert_eq!(
            users.add_user("", false, "pw", salt(1), 10).unwrap_err(),
            UserError::InvalidName
        );
        assert_eq!(
            users.add_user("owner", false, "pw", salt(1), 10).unwrap_err(),
            UserError::InvalidName
        );
        assert_eq!(
            users.add_user("bad name", false, "pw", salt(1), 10).unwrap_err(),
            UserError::InvalidName
        );
        assert_eq!(
            users.add_user("alice", false, "", salt(1), 10).unwrap_err(),
            UserError::EmptyPassword
        );
        let long = "x".repeat(MAX_PASSWORD_LEN + 1);
        assert_eq!(
            users.add_user("alice", false, &long, salt(1), 10).unwrap_err(),
            UserError::PasswordTooLong
        );
        users.add_user("alice", false, "pw", salt(1), 10).unwrap();
        assert_eq!(
            users.add_user("alice", false, "pw2", salt(2), 10).unwrap_err(),
            UserError::NameExists
        );
    }

    #[test]
    fn encode_never_contains_plaintext_and_round_trips() {
        let users = store_with_alice_bob();
        let text = users.encode();
        assert!(!text.contains("alicepw"));
        assert!(!text.contains("bobpw"));
        assert!(text.contains("alice:1000:user:100:"));
        assert!(text.contains("bob:1001:user:100:"));
        assert!(text.starts_with("owner:0:admin:0:"));
        let loaded = Users::load(&text).unwrap();
        assert_eq!(loaded, users);
        assert!(loaded.verify("alice", "alicepw"));
        assert!(loaded.verify("bob", "bobpw"));
    }

    #[test]
    fn load_of_legacy_store_without_owner_inserts_owner() {
        let salt_hex = hex_encode(&salt(9));
        let hash_hex = hex_encode(&hash_password("oldpw", &salt(9), 10));
        let text = format!("carol:4242:user:100:{}:{}:10\n", salt_hex, hash_hex);
        let loaded = Users::load(text.as_str()).unwrap();
        assert_eq!(loaded.accounts().len(), 2);
        assert_eq!(loaded.accounts()[0].name, OWNER_NAME);
        assert!(loaded.accounts()[0].admin);
        assert_eq!(loaded.find("carol").unwrap().uid, 4242);
        assert!(loaded.verify("carol", "oldpw"));
    }

    #[test]
    fn load_rejects_bad_lines_duplicates_and_bad_hex() {
        let good_salt = hex_encode(&salt(1));
        let good_hash = hex_encode(&hash_password("pw", &salt(1), 10));
        let line = |name: &str, uid: u32, hash: &str| {
            format!("{}:{}:user:100:{}:{}:10", name, uid, good_salt, hash)
        };
        assert_eq!(
            Users::load("not a valid line").unwrap_err(),
            UserError::BadStore
        );
        assert_eq!(
            Users::load(&line("Bad", 1000, &good_hash)).unwrap_err(),
            UserError::BadStore
        );
        assert_eq!(
            Users::load(&line("badhex", 1000, "zzzz")).unwrap_err(),
            UserError::BadStore
        );
        assert_eq!(
            Users::load(&format!("alice:1000:user:100:{}:{}:0", good_salt, good_hash)).unwrap_err(),
            UserError::BadStore
        );
        assert_eq!(
            Users::load(&format!("alice:1000:boss:100:{}:{}:10", good_salt, good_hash)).unwrap_err(),
            UserError::BadStore
        );
        let duplicate = format!(
            "{}\n{}\n",
            line("alice", 1000, &good_hash),
            line("alice", 1001, &good_hash)
        );
        assert_eq!(Users::load(&duplicate).unwrap_err(), UserError::BadStore);
        let duplicate_uid = format!(
            "{}\n{}\n",
            line("alice", 1000, &good_hash),
            line("bob", 1000, &good_hash)
        );
        assert_eq!(Users::load(&duplicate_uid).unwrap_err(), UserError::BadStore);
        let reserved_uid = line("mallory", 0, &good_hash);
        assert_eq!(Users::load(&reserved_uid).unwrap_err(), UserError::BadStore);
        let empty_owner = "owner:0:user:0:00000000000000000000000000000000:-:2000";
        assert_eq!(Users::load(empty_owner).unwrap_err(), UserError::BadStore);
    }

    #[test]
    fn remove_user_enforces_owner_and_admin_rules() {
        let mut users = store_with_alice_bob();
        assert_eq!(users.remove_user("missing").unwrap_err(), UserError::NotFound);
        // The owner is the only admin here, so removing it is a last-admin error.
        assert_eq!(
            users.remove_user(OWNER_NAME).unwrap_err(),
            UserError::LastAdmin
        );
        users.add_user("carol", true, "carolpw", salt(4), 10).unwrap();
        // With another admin present the owner is still protected.
        assert_eq!(
            users.remove_user(OWNER_NAME).unwrap_err(),
            UserError::OwnerProtected
        );
        users.remove_user("carol").unwrap();
        let removed = users.remove_user("alice").unwrap();
        assert_eq!(removed.name, "alice");
        assert!(users.find("alice").is_none());
        assert_eq!(users.accounts().len(), 2);

        // A store whose only admin is a single account cannot lose that admin.
        let mut single = Users {
            accounts: alloc::vec![Account {
                name: String::from("onlyadmin"),
                uid: 1000,
                gid: USERS_GID,
                admin: true,
                password_set: true,
                salt: salt(1),
                hash: hash_password("pw", &salt(1), 10),
                iterations: 10,
            }],
        };
        assert_eq!(
            single.remove_user("onlyadmin").unwrap_err(),
            UserError::LastAdmin
        );
        assert!(single.find("onlyadmin").is_some());
    }

    #[test]
    fn set_and_change_password() {
        let mut users = store_with_alice_bob();
        assert_eq!(
            users.set_password("nobody", "pw", salt(5), 10).unwrap_err(),
            UserError::NotFound
        );
        assert_eq!(
            users.set_password("alice", "", salt(5), 10).unwrap_err(),
            UserError::EmptyPassword
        );
        users.set_password("alice", "newpw", salt(5), 10).unwrap();
        assert!(!users.verify("alice", "alicepw"));
        assert!(users.verify("alice", "newpw"));

        assert_eq!(
            users
                .change_password("alice", "wrong", "another", salt(6), 10)
                .unwrap_err(),
            UserError::WrongPassword
        );
        assert!(users.verify("alice", "newpw"));
        users
            .change_password("alice", "newpw", "another", salt(6), 10)
            .unwrap();
        assert!(users.verify("alice", "another"));
        assert!(!users.verify("alice", "newpw"));
    }

    #[test]
    fn owner_password_can_be_set_and_then_is_required() {
        let mut users = Users::new();
        assert!(users.verify(OWNER_NAME, ""));
        users
            .change_password(OWNER_NAME, "", "ownerpw", salt(7), 10)
            .unwrap();
        assert!(!users.verify(OWNER_NAME, ""));
        assert!(users.verify(OWNER_NAME, "ownerpw"));
        assert_eq!(
            users
                .change_password(OWNER_NAME, "", "x", salt(8), 10)
                .unwrap_err(),
            UserError::WrongPassword
        );
        users
            .change_password(OWNER_NAME, "ownerpw", "x", salt(8), 10)
            .unwrap();
        assert!(users.verify(OWNER_NAME, "x"));
    }
}

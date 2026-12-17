//! Local sign-in credential for Protea OS.
//!
//! The user's PIN or password is never stored. Only an Argon2id hash in PHC
//! form (`$argon2id$v=19$m=…,t=…,p=…$salt$hash`) is kept, together with a
//! failed-attempt counter that drives a time-limited lock-out:
//!
//! * the first [`FREE_ATTEMPTS`] wrong attempts are only counted;
//! * each wrong attempt after that locks sign-in for 30 s, doubling every
//!   time, capped at [`MAX_LOCKOUT_SECS`] (15 min);
//! * while locked, attempts are refused without checking the hash, so the
//!   lock-out cannot be bypassed by guessing faster;
//! * a correct attempt resets the counter.
//!
//! The lock-out is never permanent, so it cannot be used to lock the owner
//! out for good (threat 2 in `docs/THREAT-MODEL.md`). With a 4-digit PIN,
//! trying all 10,000 PINs takes over 100 days.
//!
//! Time is passed in by the caller as Unix seconds so the policy is fully
//! testable; [`unix_now`] gives the real clock.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use argon2::password_hash::rand_core::OsRng;
use argon2::password_hash::{Error as HashError, PasswordHash, SaltString};
use argon2::{Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version};

pub mod service;

/// Wrong attempts allowed before the first lock-out.
pub const FREE_ATTEMPTS: u32 = 5;
/// Length of the first lock-out.
pub const FIRST_LOCKOUT_SECS: u64 = 30;
/// Longest single lock-out.
pub const MAX_LOCKOUT_SECS: u64 = 15 * 60;

/// PIN length limits (digits).
pub const PIN_LEN: std::ops::RangeInclusive<usize> = 4..=12;
/// Password length limits (characters).
pub const PASSWORD_LEN: std::ops::RangeInclusive<usize> = 8..=128;

const FORMAT_VERSION: u32 = 1;

/// What kind of secret the user signs in with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialKind {
    Pin,
    Password,
}

impl CredentialKind {
    fn as_str(self) -> &'static str {
        match self {
            CredentialKind::Pin => "pin",
            CredentialKind::Password => "password",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "pin" => Some(CredentialKind::Pin),
            "password" => Some(CredentialKind::Password),
            _ => None,
        }
    }
}

/// Why a new PIN or password was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyError {
    /// A PIN may contain only the digits 0-9.
    PinNotDigits,
    PinLength,
    PasswordLength,
}

impl PolicyError {
    /// A short message suitable for showing to the user.
    pub fn message(&self) -> String {
        match self {
            PolicyError::PinNotDigits => "A PIN can only contain numbers.".into(),
            PolicyError::PinLength => format!(
                "A PIN must be {} to {} digits.",
                PIN_LEN.start(),
                PIN_LEN.end()
            ),
            PolicyError::PasswordLength => format!(
                "A password must be {} to {} characters.",
                PASSWORD_LEN.start(),
                PASSWORD_LEN.end()
            ),
        }
    }
}

/// Checks a new secret against the PIN or password rules.
pub fn validate(kind: CredentialKind, secret: &str) -> Result<(), PolicyError> {
    match kind {
        CredentialKind::Pin => {
            if !secret.chars().all(|c| c.is_ascii_digit()) {
                return Err(PolicyError::PinNotDigits);
            }
            if !PIN_LEN.contains(&secret.len()) {
                return Err(PolicyError::PinLength);
            }
        }
        CredentialKind::Password => {
            if !PASSWORD_LEN.contains(&secret.chars().count()) {
                return Err(PolicyError::PasswordLength);
            }
        }
    }
    Ok(())
}

/// Argon2id cost settings used when a credential is set.
///
/// Verification always uses the settings stored inside the hash, so changing
/// these only affects credentials created afterwards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HashCost {
    /// Memory in KiB.
    pub memory_kib: u32,
    /// Number of passes over memory.
    pub passes: u32,
    /// Degree of parallelism.
    pub lanes: u32,
}

impl HashCost {
    /// OWASP's minimum recommendation for Argon2id (19 MiB, 2 passes,
    /// 1 lane): well under a second even on a 2 GB, low-end PC.
    pub const DEFAULT: HashCost = HashCost {
        memory_kib: 19 * 1024,
        passes: 2,
        lanes: 1,
    };

    fn hasher(self) -> Result<Argon2<'static>, AuthError> {
        let params = Params::new(self.memory_kib, self.passes, self.lanes, None)
            .map_err(|e| AuthError::Hash(e.to_string()))?;
        Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
    }
}

/// Result of a sign-in attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verification {
    /// The secret is correct. The failure counter has been reset.
    Accepted,
    /// Wrong secret. `attempts_left` more wrong attempts are allowed before
    /// sign-in is locked (0 means the next wrong attempt locks it).
    Rejected { attempts_left: u32 },
    /// Too many wrong attempts; try again after this many seconds.
    LockedOut { retry_after_secs: u64 },
}

#[derive(Debug)]
pub enum AuthError {
    Io(io::Error),
    /// No credential has been set yet.
    NotSet,
    /// A credential exists already; replacing it needs the current one.
    AlreadySet,
    /// The new secret breaks the PIN or password rules.
    Policy(PolicyError),
    /// The credential file exists but cannot be understood.
    Corrupt(String),
    /// The hashing library reported an error.
    Hash(String),
}

impl From<io::Error> for AuthError {
    fn from(value: io::Error) -> Self {
        AuthError::Io(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Record {
    kind: CredentialKind,
    phc: String,
    failed: u32,
    locked_until: u64,
}

/// The credential file and the rules for using it.
pub struct CredentialStore {
    path: PathBuf,
    cost: HashCost,
}

impl CredentialStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self::with_cost(path, HashCost::DEFAULT)
    }

    /// Uses a different hashing cost for newly set credentials (tests use a
    /// cheap one; production uses [`HashCost::DEFAULT`]).
    pub fn with_cost(path: impl Into<PathBuf>, cost: HashCost) -> Self {
        Self {
            path: path.into(),
            cost,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether a credential has been set.
    pub fn is_set(&self) -> bool {
        self.path.exists()
    }

    /// The kind of credential that is set, if any.
    pub fn kind(&self) -> Result<Option<CredentialKind>, AuthError> {
        match self.load() {
            Ok(record) => Ok(Some(record.kind)),
            Err(AuthError::NotSet) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Sets (or replaces) the credential and clears any lock-out.
    ///
    /// Replacing an existing credential should only be offered after
    /// [`CredentialStore::change`] or an authorised reset; this method does
    /// not check the old secret.
    pub fn set(&self, kind: CredentialKind, secret: &str) -> Result<(), AuthError> {
        validate(kind, secret).map_err(AuthError::Policy)?;
        let salt = SaltString::generate(&mut OsRng);
        let phc = self
            .cost
            .hasher()?
            .hash_password(secret.as_bytes(), &salt)
            .map_err(|e| AuthError::Hash(e.to_string()))?
            .to_string();
        self.save(&Record {
            kind,
            phc,
            failed: 0,
            locked_until: 0,
        })
    }

    /// Checks a sign-in attempt at time `now` (Unix seconds).
    pub fn verify(&self, secret: &str, now: u64) -> Result<Verification, AuthError> {
        let mut record = self.load()?;

        if record.locked_until > now {
            let retry_after_secs = (record.locked_until - now).min(MAX_LOCKOUT_SECS);
            return Ok(Verification::LockedOut { retry_after_secs });
        }

        let parsed = PasswordHash::new(&record.phc)
            .map_err(|e| AuthError::Corrupt(format!("stored hash unusable: {e}")))?;
        match Argon2::default().verify_password(secret.as_bytes(), &parsed) {
            Ok(()) => {
                if record.failed != 0 || record.locked_until != 0 {
                    record.failed = 0;
                    record.locked_until = 0;
                    self.save(&record)?;
                }
                Ok(Verification::Accepted)
            }
            Err(HashError::Password) => {
                record.failed = record.failed.saturating_add(1);
                let result = match lockout_secs(record.failed) {
                    Some(secs) => {
                        record.locked_until = now.saturating_add(secs);
                        Verification::LockedOut {
                            retry_after_secs: secs,
                        }
                    }
                    None => Verification::Rejected {
                        attempts_left: FREE_ATTEMPTS - record.failed,
                    },
                };
                self.save(&record)?;
                Ok(result)
            }
            Err(e) => Err(AuthError::Corrupt(format!("stored hash unusable: {e}"))),
        }
    }

    /// Replaces the credential after checking the current one. Wrong
    /// attempts here count towards the same lock-out as sign-in.
    pub fn change(
        &self,
        current: &str,
        new_kind: CredentialKind,
        new_secret: &str,
        now: u64,
    ) -> Result<Verification, AuthError> {
        validate(new_kind, new_secret).map_err(AuthError::Policy)?;
        let outcome = self.verify(current, now)?;
        if outcome == Verification::Accepted {
            self.set(new_kind, new_secret)?;
        }
        Ok(outcome)
    }

    /// Removes the credential, so the next sign-in asks for a new one.
    ///
    /// This is the reset path. Phase 1 will only expose it through the
    /// privilege broker (an administrator action), never from the lock
    /// screen.
    pub fn clear(&self) -> Result<(), AuthError> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    fn load(&self) -> Result<Record, AuthError> {
        let mut data = String::new();
        match File::open(&self.path) {
            Ok(mut file) => file.read_to_string(&mut data)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(AuthError::NotSet),
            Err(e) => return Err(e.into()),
        };
        parse(&data)
    }

    fn save(&self, record: &Record) -> Result<(), AuthError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = self.path.with_extension("tmp");
        let mut file = {
            let mut options = OpenOptions::new();
            options.create(true).truncate(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(&tmp)?
        };
        file.write_all(serialize(record).as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(tmp, &self.path)?;
        Ok(())
    }
}

/// Lock-out length after `failed` consecutive wrong attempts, or `None` if
/// that many failures are still allowed.
fn lockout_secs(failed: u32) -> Option<u64> {
    if failed <= FREE_ATTEMPTS {
        return None;
    }
    let doublings = (failed - FREE_ATTEMPTS - 1).min(16);
    Some((FIRST_LOCKOUT_SECS << doublings).min(MAX_LOCKOUT_SECS))
}

/// The current time in Unix seconds (0 if the clock is before 1970).
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn serialize(record: &Record) -> String {
    format!(
        "format={FORMAT_VERSION}\nkind={}\nhash={}\nfailed={}\nlocked_until={}\n",
        record.kind.as_str(),
        record.phc,
        record.failed,
        record.locked_until
    )
}

fn parse(data: &str) -> Result<Record, AuthError> {
    let corrupt = |what: &str| AuthError::Corrupt(what.to_string());
    let (mut format, mut kind, mut phc, mut failed, mut locked_until) = (None, None, None, 0, 0);

    for line in data.lines() {
        let (key, value) = line
            .split_once('=')
            .ok_or_else(|| corrupt("invalid line"))?;
        match key {
            "format" => format = value.parse::<u32>().ok(),
            "kind" => kind = CredentialKind::parse(value),
            "hash" => phc = Some(value.to_string()),
            "failed" => failed = value.parse().map_err(|_| corrupt("invalid failed"))?,
            "locked_until" => {
                locked_until = value.parse().map_err(|_| corrupt("invalid locked_until"))?
            }
            _ => {}
        }
    }

    if format != Some(FORMAT_VERSION) {
        return Err(corrupt("unsupported format version"));
    }
    let phc = phc.ok_or_else(|| corrupt("missing hash"))?;
    // Only Argon2id is accepted, so an edited file cannot downgrade the
    // stored hash to a weaker variant.
    if !phc.starts_with("$argon2id$") {
        return Err(corrupt("hash is not Argon2id"));
    }
    Ok(Record {
        kind: kind.ok_or_else(|| corrupt("missing or unknown kind"))?,
        phc,
        failed,
        locked_until,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cheap cost so tests run fast; production uses HashCost::DEFAULT.
    const TEST_COST: HashCost = HashCost {
        memory_kib: 64,
        passes: 1,
        lanes: 1,
    };

    fn store(tag: &str) -> CredentialStore {
        let id = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("protea-auth-{tag}-{id}"));
        CredentialStore::with_cost(path, TEST_COST)
    }

    #[test]
    fn pin_and_password_rules() {
        use CredentialKind::*;
        assert_eq!(validate(Pin, "1234"), Ok(()));
        assert_eq!(validate(Pin, "123456789012"), Ok(()));
        assert_eq!(validate(Pin, "123"), Err(PolicyError::PinLength));
        assert_eq!(validate(Pin, "1234567890123"), Err(PolicyError::PinLength));
        assert_eq!(validate(Pin, "12a4"), Err(PolicyError::PinNotDigits));
        assert_eq!(validate(Pin, "١٢٣٤"), Err(PolicyError::PinNotDigits));
        assert_eq!(validate(Password, "correct horse"), Ok(()));
        assert_eq!(
            validate(Password, "short"),
            Err(PolicyError::PasswordLength)
        );
        assert_eq!(
            validate(Password, &"x".repeat(129)),
            Err(PolicyError::PasswordLength)
        );
        // Counted in characters, not bytes.
        assert_eq!(validate(Password, "ṱhohoyandou"), Ok(()));
    }

    #[test]
    fn not_set_until_set() {
        let s = store("unset");
        assert!(!s.is_set());
        assert_eq!(s.kind().unwrap(), None);
        assert!(matches!(s.verify("1234", 0), Err(AuthError::NotSet)));
    }

    #[test]
    fn stores_only_an_argon2id_hash() {
        let s = store("hash");
        s.set(CredentialKind::Pin, "4821").unwrap();
        let text = fs::read_to_string(s.path()).unwrap();
        assert!(!text.contains("4821"));
        assert!(text.contains("hash=$argon2id$v=19$m=64,t=1,p=1$"));
        assert_eq!(s.kind().unwrap(), Some(CredentialKind::Pin));
        let _ = s.clear();
    }

    #[test]
    fn same_pin_gets_a_different_salt() {
        let (a, b) = (store("salt-a"), store("salt-b"));
        a.set(CredentialKind::Pin, "4821").unwrap();
        b.set(CredentialKind::Pin, "4821").unwrap();
        assert_ne!(
            fs::read_to_string(a.path()).unwrap(),
            fs::read_to_string(b.path()).unwrap()
        );
        let _ = (a.clear(), b.clear());
    }

    #[test]
    fn accepts_right_and_rejects_wrong() {
        let s = store("verify");
        s.set(CredentialKind::Password, "correct horse").unwrap();
        assert_eq!(
            s.verify("correct horse", 100).unwrap(),
            Verification::Accepted
        );
        assert_eq!(
            s.verify("Correct horse", 100).unwrap(),
            Verification::Rejected { attempts_left: 4 }
        );
        let _ = s.clear();
    }

    #[test]
    fn locks_out_after_free_attempts_and_doubles() {
        let s = store("lockout");
        s.set(CredentialKind::Pin, "4821").unwrap();
        let t = 1_000;
        for left in (0..FREE_ATTEMPTS).rev() {
            assert_eq!(
                s.verify("0000", t).unwrap(),
                Verification::Rejected {
                    attempts_left: left
                }
            );
        }
        // Fifth wrong attempt was the last free one; the sixth locks.
        assert_eq!(
            s.verify("0000", t).unwrap(),
            Verification::LockedOut {
                retry_after_secs: 30
            }
        );
        // While locked, even the right PIN is refused without being checked.
        assert_eq!(
            s.verify("4821", t + 10).unwrap(),
            Verification::LockedOut {
                retry_after_secs: 20
            }
        );
        // After the lock-out, the next wrong attempt locks for twice as long.
        assert_eq!(
            s.verify("0000", t + 30).unwrap(),
            Verification::LockedOut {
                retry_after_secs: 60
            }
        );
        // A right attempt after that lock-out resets everything.
        assert_eq!(s.verify("4821", t + 90).unwrap(), Verification::Accepted);
        assert_eq!(
            s.verify("0000", t + 90).unwrap(),
            Verification::Rejected { attempts_left: 4 }
        );
        let _ = s.clear();
    }

    #[test]
    fn lockout_is_capped() {
        assert_eq!(lockout_secs(5), None);
        assert_eq!(lockout_secs(6), Some(30));
        assert_eq!(lockout_secs(7), Some(60));
        assert_eq!(lockout_secs(10), Some(480));
        assert_eq!(lockout_secs(11), Some(MAX_LOCKOUT_SECS));
        assert_eq!(lockout_secs(u32::MAX), Some(MAX_LOCKOUT_SECS));
    }

    #[test]
    fn clock_set_back_cannot_extend_a_lockout() {
        let s = store("clock");
        s.set(CredentialKind::Pin, "4821").unwrap();
        let mut record = s.load().unwrap();
        record.failed = FREE_ATTEMPTS;
        record.locked_until = 10_000_000;
        s.save(&record).unwrap();
        assert_eq!(
            s.verify("4821", 0).unwrap(),
            Verification::LockedOut {
                retry_after_secs: MAX_LOCKOUT_SECS
            }
        );
        let _ = s.clear();
    }

    #[test]
    fn change_needs_the_current_secret() {
        let s = store("change");
        s.set(CredentialKind::Pin, "4821").unwrap();
        assert_eq!(
            s.change("0000", CredentialKind::Password, "new password", 50)
                .unwrap(),
            Verification::Rejected { attempts_left: 4 }
        );
        assert_eq!(s.kind().unwrap(), Some(CredentialKind::Pin));
        assert!(matches!(
            s.change("4821", CredentialKind::Pin, "12", 50),
            Err(AuthError::Policy(PolicyError::PinLength))
        ));
        assert_eq!(
            s.change("4821", CredentialKind::Password, "new password", 50)
                .unwrap(),
            Verification::Accepted
        );
        assert_eq!(s.kind().unwrap(), Some(CredentialKind::Password));
        assert_eq!(
            s.verify("new password", 50).unwrap(),
            Verification::Accepted
        );
        let _ = s.clear();
    }

    #[test]
    fn clear_removes_the_credential() {
        let s = store("clear");
        s.set(CredentialKind::Pin, "4821").unwrap();
        s.clear().unwrap();
        assert!(!s.is_set());
        s.clear().unwrap(); // clearing twice is fine
    }

    #[test]
    fn rejects_tampered_files() {
        let s = store("tamper");
        s.set(CredentialKind::Pin, "4821").unwrap();
        let good = fs::read_to_string(s.path()).unwrap();

        fs::write(s.path(), good.replace("$argon2id$", "$argon2d$")).unwrap();
        assert!(matches!(s.verify("4821", 0), Err(AuthError::Corrupt(_))));

        fs::write(s.path(), good.replace("format=1", "format=2")).unwrap();
        assert!(matches!(s.verify("4821", 0), Err(AuthError::Corrupt(_))));

        fs::write(s.path(), good.replace("kind=pin", "kind=face")).unwrap();
        assert!(matches!(s.verify("4821", 0), Err(AuthError::Corrupt(_))));

        fs::write(s.path(), "garbage").unwrap();
        assert!(matches!(s.verify("4821", 0), Err(AuthError::Corrupt(_))));
        let _ = s.clear();
    }

    #[test]
    fn default_cost_is_accepted_by_argon2() {
        assert!(HashCost::DEFAULT.hasher().is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn credential_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let s = store("mode");
        s.set(CredentialKind::Pin, "4821").unwrap();
        let mode = fs::metadata(s.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = s.clear();
    }
}

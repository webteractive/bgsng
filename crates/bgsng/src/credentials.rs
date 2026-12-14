//! Where the token lives: `~/.config/bgsng/credentials`, sealed with
//! XChaCha20-Poly1305 under a random key in `~/.config/bgsng/key`. Both files are
//! 0600 in a 0700 folder.
//!
//! The key sits beside the file it unlocks, so this keeps the token out of anything
//! that reads or copies the credentials file alone (a `cat`, a grep, a pasted config
//! folder listing). Anything that can read both files as you can read the token.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::secret::Secret;

pub const CREDENTIALS_FILE: &str = "credentials";
pub const KEY_FILE: &str = "key";

/// File format: MAGIC, a random 24-byte nonce, then the sealed token. MAGIC is also
/// the associated data, so a file of another format or version cannot be opened as this one.
const MAGIC: &[u8; 8] = b"BGSNGC01";
const NONCE_LEN: usize = 24;
const KEY_LEN: usize = 32;
const TAG_LEN: usize = 16;
/// Neither file is ever near this; a larger one is not ours.
const MAX_LEN: u64 = 64 * 1024;

pub trait SecretStore {
    fn get(&self) -> Result<Option<Secret>>;
    fn set(&self, value: &Secret) -> Result<()>;
    fn delete(&self) -> Result<()>;
}

/// The encrypted token file and its key, in one folder.
pub struct FileStore {
    dir: PathBuf,
}

impl FileStore {
    pub fn new(dir: impl Into<PathBuf>) -> FileStore {
        FileStore { dir: dir.into() }
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(CREDENTIALS_FILE)
    }

    fn key_path(&self) -> PathBuf {
        self.dir.join(KEY_FILE)
    }
}

impl SecretStore for FileStore {
    fn get(&self) -> Result<Option<Secret>> {
        let path = self.path();
        let Some(sealed) = read_private(&path)? else {
            return Ok(None);
        };
        let key_path = self.key_path();
        let key = read_private(&key_path)?.ok_or_else(|| {
            relogin(format!(
                "{} is missing, so {} cannot be read",
                key_path.display(),
                path.display()
            ))
        })?;
        let unreadable = || relogin(format!("{} could not be decrypted", path.display()));
        if key.len() != KEY_LEN
            || sealed.len() < MAGIC.len() + NONCE_LEN + TAG_LEN
            || !sealed.starts_with(MAGIC)
        {
            return Err(unreadable());
        }
        let (nonce, body) = sealed[MAGIC.len()..].split_at(NONCE_LEN);
        let nonce = XNonce::try_from(nonce).map_err(|_| unreadable())?;
        let cipher = XChaCha20Poly1305::new_from_slice(&key).map_err(|_| unreadable())?;
        let plain = Zeroizing::new(
            cipher
                .decrypt(
                    &nonce,
                    Payload {
                        msg: body,
                        aad: MAGIC,
                    },
                )
                .map_err(|_| unreadable())?,
        );
        let text = std::str::from_utf8(&plain).map_err(|_| unreadable())?;
        Ok(Some(Secret::new(text)))
    }

    /// Keeps an existing private key, so other copies of the credentials file stay
    /// readable; makes a new one when there is none or it is unusable.
    fn set(&self, value: &Secret) -> Result<()> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .and_then(|()| fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700)))
            .map_err(|e| Error::Auth(format!("could not create {}: {e}", self.dir.display())))?;
        let key_path = self.key_path();
        let key = match read_private(&key_path) {
            Ok(Some(k)) if k.len() == KEY_LEN => k,
            _ => {
                let mut k = Zeroizing::new(vec![0u8; KEY_LEN]);
                random(&mut k)?;
                write_private(&key_path, &k)?;
                k
            }
        };
        let mut nonce = [0u8; NONCE_LEN];
        random(&mut nonce)?;
        let cipher = XChaCha20Poly1305::new_from_slice(&key)
            .map_err(|_| Error::Auth("the bgsng key is not usable".into()))?;
        let sealed = cipher
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: value.expose().as_bytes(),
                    aad: MAGIC,
                },
            )
            .map_err(|_| Error::Auth("could not encrypt the token".into()))?;
        let mut out = Vec::with_capacity(MAGIC.len() + NONCE_LEN + sealed.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&sealed);
        write_private(&self.path(), &out)
    }

    fn delete(&self) -> Result<()> {
        for p in [self.path(), self.key_path()] {
            match fs::remove_file(&p) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    return Err(Error::Auth(format!(
                        "could not remove {}: {e}",
                        p.display()
                    )));
                }
            }
        }
        Ok(())
    }
}

fn relogin(why: String) -> Error {
    Error::Auth(format!(
        "{why}; run `bgsng auth login` to store the token again"
    ))
}

fn random(buf: &mut [u8]) -> Result<()> {
    getrandom::fill(buf).map_err(|e| Error::Auth(format!("the system random source failed: {e}")))
}

/// A regular, non-symlinked file only its owner can read, or None when it is absent.
fn read_private(path: &Path) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let shown = path.display();
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::Auth(format!("could not read {shown}: {e}"))),
    };
    if !meta.file_type().is_file() {
        return Err(relogin(format!("{shown} is not a regular file")));
    }
    if meta.permissions().mode() & 0o077 != 0 {
        return Err(Error::Auth(format!(
            "{shown} can be read by other users; run `chmod 600 {shown}`, or `bgsng auth login` to replace it"
        )));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .map_err(|e| Error::Auth(format!("could not read {shown}: {e}")))?;
    let mut buf = Zeroizing::new(Vec::new());
    file.take(MAX_LEN)
        .read_to_end(&mut buf)
        .map_err(|e| Error::Auth(format!("could not read {shown}: {e}")))?;
    Ok(Some(buf))
}

/// Writes a 0600 file beside `path` and renames it over, so a reader never sees half a
/// file and an existing symlink at `path` is replaced, not followed.
fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = path.with_file_name(format!(".{name}.tmp-{}", std::process::id()));
    let _ = fs::remove_file(&tmp);
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&tmp, path));
    written.map_err(|e| {
        let _ = fs::remove_file(&tmp);
        Error::Auth(format!("could not write {}: {e}", path.display()))
    })
}

/// In-memory store for tests.
#[derive(Default)]
pub struct MemoryStore {
    item: Mutex<Option<String>>,
}

impl SecretStore for MemoryStore {
    fn get(&self) -> Result<Option<Secret>> {
        Ok(self
            .item
            .lock()
            .unwrap()
            .as_ref()
            .map(|v| Secret::new(v.clone())))
    }
    fn set(&self, value: &Secret) -> Result<()> {
        *self.item.lock().unwrap() = Some(value.expose().to_string());
        Ok(())
    }
    fn delete(&self) -> Result<()> {
        *self.item.lock().unwrap() = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const TOKEN: &str = "t0k-secret-value";

    fn store() -> (tempfile::TempDir, FileStore) {
        let tmp = tempfile::tempdir().unwrap();
        let s = FileStore::new(tmp.path().join("bgsng"));
        (tmp, s)
    }

    fn mode(p: &Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn nothing_stored_is_none() {
        let (_t, s) = store();
        assert!(s.get().unwrap().is_none());
    }

    #[test]
    fn round_trips_the_token() {
        let (_t, s) = store();
        s.set(&Secret::new(TOKEN)).unwrap();
        assert_eq!(s.get().unwrap().unwrap().expose(), TOKEN);
    }

    #[test]
    fn files_are_private_and_the_token_is_not_in_plain_text() {
        let (_t, s) = store();
        s.set(&Secret::new(TOKEN)).unwrap();
        assert_eq!(mode(&s.dir), 0o700);
        assert_eq!(mode(&s.path()), 0o600);
        assert_eq!(mode(&s.key_path()), 0o600);
        let raw = std::fs::read(s.path()).unwrap();
        assert!(!raw.windows(TOKEN.len()).any(|w| w == TOKEN.as_bytes()));
        assert_eq!(std::fs::read(s.key_path()).unwrap().len(), 32);
    }

    #[test]
    fn replacing_keeps_the_key_and_uses_a_fresh_nonce() {
        let (_t, s) = store();
        s.set(&Secret::new(TOKEN)).unwrap();
        let key = std::fs::read(s.key_path()).unwrap();
        let first = std::fs::read(s.path()).unwrap();
        s.set(&Secret::new(TOKEN)).unwrap();
        assert_eq!(std::fs::read(s.key_path()).unwrap(), key);
        assert_ne!(std::fs::read(s.path()).unwrap(), first);
        s.set(&Secret::new("other")).unwrap();
        assert_eq!(s.get().unwrap().unwrap().expose(), "other");
    }

    #[test]
    fn delete_removes_both_files_and_is_idempotent() {
        let (_t, s) = store();
        s.set(&Secret::new(TOKEN)).unwrap();
        s.delete().unwrap();
        assert!(!s.path().exists() && !s.key_path().exists());
        assert!(s.get().unwrap().is_none());
        s.delete().unwrap();
    }

    #[test]
    fn a_tampered_file_is_an_auth_error_that_says_to_log_in() {
        let (_t, s) = store();
        s.set(&Secret::new(TOKEN)).unwrap();
        let mut raw = std::fs::read(s.path()).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 1;
        std::fs::write(s.path(), raw).unwrap();
        let err = s.get().unwrap_err();
        assert_eq!(err.exit_code(), 3);
        assert!(
            err.message().contains("bgsng auth login"),
            "{}",
            err.message()
        );
    }

    #[test]
    fn a_missing_key_is_an_auth_error() {
        let (_t, s) = store();
        s.set(&Secret::new(TOKEN)).unwrap();
        std::fs::remove_file(s.key_path()).unwrap();
        assert_eq!(s.get().unwrap_err().exit_code(), 3);
    }

    #[test]
    fn files_others_can_read_are_refused() {
        for which in [KEY_FILE, CREDENTIALS_FILE] {
            let (_t, s) = store();
            s.set(&Secret::new(TOKEN)).unwrap();
            let p = s.dir.join(which);
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
            let err = s.get().unwrap_err();
            assert!(
                err.message().contains("chmod 600"),
                "{which}: {}",
                err.message()
            );
            assert!(!err.message().contains(TOKEN));
        }
    }

    #[test]
    fn a_symlinked_credentials_file_is_refused() {
        let (t, s) = store();
        s.set(&Secret::new(TOKEN)).unwrap();
        let elsewhere = t.path().join("elsewhere");
        std::fs::rename(s.path(), &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, s.path()).unwrap();
        assert!(s.get().is_err());
    }

    #[test]
    fn errors_never_show_the_token() {
        let (_t, s) = store();
        s.set(&Secret::new(TOKEN)).unwrap();
        std::fs::write(s.path(), b"garbage").unwrap();
        let err = s.get().unwrap_err();
        assert!(!err.message().contains(TOKEN));
    }
}

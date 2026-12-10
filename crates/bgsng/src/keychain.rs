//! Where the token lives: one generic-password item, service `bgsng`, account
//! `default`, written by this binary so other processes reading it get a macOS prompt.

use core_foundation::data::CFData;
use security_framework::item::{ItemAddOptions, ItemAddValue, ItemClass};
use security_framework::passwords::{delete_generic_password, get_generic_password};
use std::sync::Mutex;
use zeroize::Zeroizing;

use crate::error::{Error, Result};
use crate::secret::Secret;

pub const SERVICE: &str = "bgsng";
pub const ACCOUNT: &str = "default";
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;

pub trait SecretStore {
    fn get(&self) -> Result<Option<Secret>>;
    fn set(&self, value: &Secret) -> Result<()>;
    fn delete(&self) -> Result<()>;
}

pub struct Keychain;

impl SecretStore for Keychain {
    fn get(&self) -> Result<Option<Secret>> {
        match get_generic_password(SERVICE, ACCOUNT) {
            Ok(bytes) => {
                let bytes = Zeroizing::new(bytes);
                let text = std::str::from_utf8(&bytes).map_err(|_| {
                    Error::Auth(
                        "the Keychain item for bgsng is not valid UTF-8; run `bgsng auth login`"
                            .into(),
                    )
                })?;
                Ok(Some(Secret::new(text)))
            }
            Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(e) => Err(Error::Auth(format!(
                "Keychain read failed (OSStatus {})",
                e.code()
            ))),
        }
    }

    /// Deletes and re-adds rather than updating in place: an update keeps the existing
    /// item's access list, so an item planted by another process could keep reading
    /// the token without a prompt. If the old item cannot be deleted, nothing is written.
    fn set(&self, value: &Secret) -> Result<()> {
        self.delete()?;
        let mut add = ItemAddOptions::new(ItemAddValue::Data {
            class: ItemClass::generic_password(),
            data: CFData::from_buffer(value.expose().as_bytes()),
        });
        add.set_service(SERVICE).set_account_name(ACCOUNT);
        match add.add().err().map_or(0, |e| e.code()) {
            0 => Ok(()),
            ERR_SEC_DUPLICATE_ITEM => Err(Error::Auth(
                "a bgsng Keychain item reappeared while it was being replaced, so another process may be planting it; nothing was written. Remove it in Keychain Access and try again".into(),
            )),
            code => Err(Error::Auth(format!("Keychain write failed (OSStatus {code})"))),
        }
    }

    fn delete(&self) -> Result<()> {
        match delete_generic_password(SERVICE, ACCOUNT) {
            Ok(()) => Ok(()),
            Err(e) if e.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(()),
            Err(e) => Err(Error::Auth(format!(
                "the existing bgsng Keychain item could not be removed (OSStatus {}); remove it in Keychain Access and try again",
                e.code()
            ))),
        }
    }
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

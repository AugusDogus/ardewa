use std::collections::BTreeMap;
use std::path::PathBuf;

use parking_lot::Mutex;

pub const KEYCHAIN_SERVICE: &str = "Ardia Connected Accounts";
pub const ISOLATED_FILE: &str = "Connected Accounts.json";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SecretRead {
    Found(String),
    Missing,
    Error,
}

pub struct SecretStore {
    isolated: Option<PathBuf>,
    lock: Mutex<()>,
}

impl SecretStore {
    pub fn keychain() -> SecretStore {
        SecretStore {
            isolated: None,
            lock: Mutex::new(()),
        }
    }

    pub fn isolated(dir: PathBuf) -> SecretStore {
        SecretStore {
            isolated: Some(dir.join(ISOLATED_FILE)),
            lock: Mutex::new(()),
        }
    }

    pub fn for_instance(data_dir: Option<&std::path::Path>, scratch: bool) -> SecretStore {
        match (data_dir, scratch) {
            (Some(dir), true) => SecretStore::isolated(dir.to_path_buf()),
            (Some(_), false) => SecretStore::keychain(),
            (None, _) => SecretStore::for_launch(),
        }
    }

    pub fn for_launch() -> SecretStore {
        match std::env::var_os(crate::cli::DATA_DIR_ENV).filter(|d| !d.is_empty()) {
            Some(dir) => SecretStore::isolated(PathBuf::from(dir)),
            None => SecretStore::keychain(),
        }
    }

    fn load(&self, path: &PathBuf) -> Option<BTreeMap<String, String>> {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(BTreeMap::new()),
            Err(_) => None,
        }
    }

    fn strict_kind(&self) -> ardia_profile::strict::Blocking {
        if self.isolated.is_some() {
            ardia_profile::strict::Blocking::File
        } else {
            ardia_profile::strict::Blocking::Keychain
        }
    }

    fn save(&self, path: &PathBuf, all: &BTreeMap<String, String>) -> bool {
        let Ok(json) = serde_json::to_vec_pretty(all) else {
            return false;
        };
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, json).is_ok() && std::fs::rename(&temp, path).is_ok()
    }

    #[cfg_attr(debug_assertions, track_caller)]
    pub fn read(&self, account: &str) -> SecretRead {
        let _guard = ardia_profile::strict::lock(|| self.lock.lock());
        ardia_profile::strict::blocking(self.strict_kind());
        match &self.isolated {
            Some(path) => match self.load(path) {
                Some(all) => match all.get(account).filter(|s| !s.is_empty()) {
                    Some(value) => SecretRead::Found(value.clone()),
                    None => SecretRead::Missing,
                },
                None => SecretRead::Error,
            },
            None => keychain::read(account),
        }
    }

    #[cfg_attr(debug_assertions, track_caller)]
    pub fn get(&self, account: &str) -> Option<String> {
        match self.read(account) {
            SecretRead::Found(value) => Some(value),
            SecretRead::Missing | SecretRead::Error => None,
        }
    }

    #[cfg_attr(debug_assertions, track_caller)]
    pub fn set(&self, account: &str, secret: &str) -> bool {
        let _guard = ardia_profile::strict::lock(|| self.lock.lock());
        ardia_profile::strict::blocking(self.strict_kind());
        match &self.isolated {
            Some(path) => {
                let Some(mut all) = self.load(path) else {
                    return false;
                };
                all.insert(account.to_owned(), secret.to_owned());
                self.save(path, &all)
            }
            None => keychain::set(account, secret),
        }
    }

    #[cfg_attr(debug_assertions, track_caller)]
    pub fn delete(&self, account: &str) -> bool {
        let _guard = ardia_profile::strict::lock(|| self.lock.lock());
        ardia_profile::strict::blocking(self.strict_kind());
        match &self.isolated {
            Some(path) => {
                let Some(mut all) = self.load(path) else {
                    return false;
                };
                all.remove(account);
                self.save(path, &all)
            }
            None => keychain::delete(account),
        }
    }
}

#[cfg(target_os = "macos")]
mod keychain {
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    use super::{KEYCHAIN_SERVICE, SecretRead};

    const NOT_FOUND: i32 = -25300;

    pub fn read(account: &str) -> SecretRead {
        match get_generic_password(KEYCHAIN_SERVICE, account) {
            Ok(bytes) => match String::from_utf8(bytes) {
                Ok(value) if !value.is_empty() => SecretRead::Found(value),
                Ok(_) => SecretRead::Missing,
                Err(_) => SecretRead::Error,
            },
            Err(e) if e.code() == NOT_FOUND => SecretRead::Missing,
            Err(_) => SecretRead::Error,
        }
    }

    pub fn set(account: &str, secret: &str) -> bool {
        set_generic_password(KEYCHAIN_SERVICE, account, secret.as_bytes()).is_ok()
    }

    pub fn delete(account: &str) -> bool {
        match delete_generic_password(KEYCHAIN_SERVICE, account) {
            Ok(()) => true,
            Err(e) => e.code() == NOT_FOUND,
        }
    }
}

#[cfg(target_os = "linux")]
mod keychain {
    use super::SecretRead;
    use crate::os_secrets::secret_service::{self, CONNECTED_ACCOUNTS};

    pub fn read(account: &str) -> SecretRead {
        match secret_service::lookup(&CONNECTED_ACCOUNTS, account) {
            Ok(Some(bytes)) => match std::str::from_utf8(&bytes) {
                Ok(value) if !value.is_empty() => SecretRead::Found(value.to_owned()),
                Ok(_) => SecretRead::Missing,
                Err(_) => SecretRead::Error,
            },
            Ok(None) => SecretRead::Missing,
            Err(failure) => {
                log::warn!("[secrets] a connected account couldn't be read: {failure}");
                SecretRead::Error
            }
        }
    }

    pub fn set(account: &str, secret: &str) -> bool {
        secret_service::store(&CONNECTED_ACCOUNTS, account, secret.as_bytes())
            .inspect_err(|failure| {
                log::warn!("[secrets] a connected account couldn't be saved: {failure}")
            })
            .is_ok()
    }

    pub fn delete(account: &str) -> bool {
        secret_service::clear(&CONNECTED_ACCOUNTS, account)
            .inspect_err(|failure| {
                log::warn!("[secrets] a connected account couldn't be removed: {failure}")
            })
            .is_ok()
    }
}

#[cfg(windows)]
mod keychain {
    use super::SecretRead;
    use crate::os_secrets::sealed_folder::CONNECTED_ACCOUNTS;

    fn folder() -> crate::os_secrets::sealed_folder::SealedFolder {
        crate::os_secrets::real_folder(CONNECTED_ACCOUNTS)
    }

    pub fn read(account: &str) -> SecretRead {
        match folder().load(account) {
            Ok(Some(bytes)) => match std::str::from_utf8(&bytes) {
                Ok(value) if !value.is_empty() => SecretRead::Found(value.to_owned()),
                Ok(_) => SecretRead::Missing,
                Err(_) => SecretRead::Error,
            },
            Ok(None) => SecretRead::Missing,
            Err(problem) => {
                log::warn!("[secrets] a connected account couldn't be read: {problem}");
                SecretRead::Error
            }
        }
    }

    pub fn set(account: &str, secret: &str) -> bool {
        folder()
            .save(account, secret.as_bytes())
            .inspect_err(|problem| {
                log::warn!("[secrets] a connected account couldn't be saved: {problem}")
            })
            .is_ok()
    }

    pub fn delete(account: &str) -> bool {
        folder()
            .delete(account)
            .inspect_err(|problem| {
                log::warn!("[secrets] a connected account couldn't be removed: {problem}")
            })
            .is_ok()
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod keychain {
    use super::SecretRead;

    pub fn read(_account: &str) -> SecretRead {
        SecretRead::Missing
    }

    pub fn set(_account: &str, _secret: &str) -> bool {
        false
    }

    pub fn delete(_account: &str) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scratch_instance_never_reaches_the_real_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = SecretStore::for_instance(Some(dir.path()), true);
        assert_eq!(
            store.isolated.as_deref(),
            Some(dir.path().join(ISOLATED_FILE).as_path())
        );
        assert!(store.set("github", "scratch-token"));
        assert!(dir.path().join(ISOLATED_FILE).is_file());
        assert_eq!(
            SecretStore::for_instance(Some(dir.path()), false).isolated,
            None
        );
    }

    #[test]
    fn isolated_store_round_trips_without_touching_the_keychain() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let store = SecretStore::isolated(dir.path().to_path_buf());
        assert_eq!(store.get("github"), None);
        assert!(store.set("github", "tok"));
        assert_eq!(store.get("github").as_deref(), Some("tok"));
        assert!(dir.path().join(ISOLATED_FILE).exists());
        assert!(store.delete("github"));
        assert_eq!(store.get("github"), None);
    }
}

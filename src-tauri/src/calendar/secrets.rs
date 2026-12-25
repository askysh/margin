//! Calendar links and account keys, in the Keychain of macOS or the Credential Manager of
//! Windows (D118).
//!
//! Whoever has a calendar link can read the calendar. So a link is in this store, in memory,
//! and nowhere else: not in a settings file, a log line, an error or an event. `Secret` has no
//! way to print itself or to become JSON, so a slip does not compile or shows "(secret)".
//!
//! A sandbox (`MARGIN_HOME`), the developer CLI and the tests use a store in memory. They must
//! never touch the Keychain of the person who runs them.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Windows keeps at most 2560 bytes in one entry. Real links have about 150 characters.
pub const MAX_BYTES: usize = 2_500;

#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Secret(text.into())
    }

    /// The text itself. Use it for a request and for nothing else.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("(secret)")
    }
}

/// Why the store gave nothing. It says no more: the errors of the store can hold the secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// The store has no such entry.
    Missing,
    /// The store is locked, or the person said no.
    Locked,
}

/// Delete every entry of Margin and stop.
pub const FORGET_FLAG: &str = "--forget-calendar-links";

const SERVICE: &str = "com.akashmishra.margin.calendar";

/// What was read or written since the start. The Keychain is asked once for each entry.
fn known() -> &'static Mutex<HashMap<String, Secret>> {
    static KNOWN: OnceLock<Mutex<HashMap<String, Secret>>> = OnceLock::new();
    KNOWN.get_or_init(Default::default)
}

fn in_memory() -> bool {
    cfg!(test) || std::env::var_os("MARGIN_HOME").is_some() || std::env::args().nth(1).is_some_and(|a| a == "--dev")
}

pub fn save(id: &str, secret: &Secret) -> Result<(), Trouble> {
    if !in_memory() {
        system::save(SERVICE, id, secret)?;
    }
    known().lock().unwrap_or_else(|e| e.into_inner()).insert(id.into(), secret.clone());
    Ok(())
}

pub fn load(id: &str) -> Result<Secret, Trouble> {
    if let Some(secret) = known().lock().unwrap_or_else(|e| e.into_inner()).get(id) {
        return Ok(secret.clone());
    }
    if in_memory() {
        return Err(Trouble::Missing);
    }
    let secret = system::load(SERVICE, id)?;
    known().lock().unwrap_or_else(|e| e.into_inner()).insert(id.into(), secret.clone());
    Ok(secret)
}

pub fn forget(id: &str) -> Result<(), Trouble> {
    known().lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    if in_memory() {
        return Ok(());
    }
    match system::forget(SERVICE, id) {
        Err(Trouble::Missing) => Ok(()),
        other => other,
    }
}

/// Reset: every entry of Margin, also one that no settings file names any more.
pub fn forget_all() -> Result<(), Trouble> {
    #[cfg(test)]
    if tests::REFUSE.load(std::sync::atomic::Ordering::SeqCst) {
        return Err(Trouble::Locked);
    }
    known().lock().unwrap_or_else(|e| e.into_inner()).clear();
    if in_memory() {
        return Ok(());
    }
    system::forget_all(SERVICE)
}

/// The store of the operating system, through `keyring-core`.
#[cfg(any(target_os = "macos", windows))]
mod system {
    use super::{Secret, Trouble};
    use keyring_core::{CredentialStore, Entry, Error};
    use std::collections::HashMap;
    use std::sync::Arc;

    /// Never give this error to a log: `BadEncoding` holds the bytes of the entry.
    fn trouble(error: Error) -> Trouble {
        match error {
            Error::NoEntry => Trouble::Missing,
            _ => Trouble::Locked,
        }
    }

    fn store() -> Result<Arc<CredentialStore>, Trouble> {
        #[cfg(target_os = "macos")]
        let store = apple_native_keyring_store::keychain::Store::new();
        #[cfg(windows)]
        let store = windows_native_keyring_store::Store::new();
        store.map(|s| s as Arc<CredentialStore>).map_err(trouble)
    }

    fn entry(service: &str, id: &str) -> Result<Entry, Trouble> {
        // Windows copies an entry to the other PCs of a company account, unless it is local.
        let how = if cfg!(windows) { HashMap::from([("persistence", "Local")]) } else { HashMap::new() };
        Entry::new_in_store_with_modifiers(&store()?, service, id, &how).map_err(trouble)
    }

    pub fn save(service: &str, id: &str, secret: &Secret) -> Result<(), Trouble> {
        entry(service, id)?.set_secret(secret.expose().as_bytes()).map_err(trouble)
    }

    pub fn load(service: &str, id: &str) -> Result<Secret, Trouble> {
        let bytes = entry(service, id)?.get_secret().map_err(trouble)?;
        String::from_utf8(bytes).map(Secret::new).map_err(|_| Trouble::Missing)
    }

    pub fn forget(service: &str, id: &str) -> Result<(), Trouble> {
        entry(service, id)?.delete_credential().map_err(trouble)
    }

    pub fn forget_all(service: &str) -> Result<(), Trouble> {
        #[cfg(target_os = "macos")]
        let spec = HashMap::from([("service", service)]);
        #[cfg(windows)]
        let pattern = format!("\\.{}$", service.replace('.', "\\."));
        #[cfg(windows)]
        let spec = HashMap::from([("pattern", pattern.as_str())]);
        for entry in Entry::search_in_store(&store()?, &spec).map_err(trouble)? {
            match entry.delete_credential() {
                Ok(()) | Err(Error::NoEntry) => {}
                Err(error) => return Err(trouble(error)),
            }
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod system {
    use super::{Secret, Trouble};
    pub fn save(_: &str, _: &str, _: &Secret) -> Result<(), Trouble> {
        Err(Trouble::Locked)
    }
    pub fn load(_: &str, _: &str) -> Result<Secret, Trouble> {
        Err(Trouble::Missing)
    }
    pub fn forget(_: &str, _: &str) -> Result<(), Trouble> {
        Ok(())
    }
    pub fn forget_all(_: &str) -> Result<(), Trouble> {
        Ok(())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A Keychain that says no.
    pub static REFUSE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    #[test]
    fn a_secret_does_not_print_itself() {
        let secret = Secret::new("https://calendar.example.com/private-abc/basic.ics");
        assert_eq!(format!("{secret:?} {:?}", Some(&secret)), "(secret) Some((secret))");
    }

    #[test]
    fn a_link_is_kept_until_it_is_forgotten() {
        assert_eq!(load("t1"), Err(Trouble::Missing));
        save("t1", &Secret::new("a")).unwrap();
        save("t1", &Secret::new("b")).unwrap();
        assert_eq!(load("t1").unwrap().expose(), "b");
        forget("t1").unwrap();
        assert_eq!(load("t1"), Err(Trouble::Missing));
        assert_eq!(forget("t1"), Ok(()));
    }

    /// The real store of this computer. It asks for nothing on Windows. On a Mac, macOS can ask
    /// for the password of the Keychain, so it runs only by hand:
    /// `cargo test the_store_of_this_system -- --ignored`.
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    #[ignore = "writes one entry in the real Keychain or Credential Manager, and deletes it"]
    fn the_store_of_this_system_keeps_a_link() {
        let service = format!("com.akashmishra.margin.test.{}", std::process::id());
        let long = Secret::new("x".repeat(MAX_BYTES));
        let result = system::save(&service, "one", &long).and_then(|()| system::load(&service, "one"));
        let search = system::save(&service, "two", &Secret::new("y")).and_then(|()| system::forget_all(&service));
        let after = system::load(&service, "one");
        let _ = system::forget(&service, "one");
        let _ = system::forget(&service, "two");
        assert_eq!((result, search, after), (Ok(long), Ok(()), Err(Trouble::Missing)));
    }

    /// Windows refuses an entry over 2560 bytes. It must not keep a part of the link, and the
    /// entry of before must stay. Reset must leave the entries of other programs alone.
    #[cfg(windows)]
    #[test]
    #[ignore = "writes entries in the real Credential Manager, and deletes them"]
    fn the_store_of_this_system_refuses_a_long_link_and_reset_takes_only_its_own() {
        let service = format!("com.akashmishra.margin.test.long.{}", std::process::id());
        // The dots of the name must not match any letter, and the name must end there.
        let others = [service.replace('.', "-"), format!("{service}.other"), format!("x{service}")];
        let link = Secret::new("https://calendar.example.com/private-made-up/basic.ics");
        let too_long = Secret::new("x".repeat(2_561));
        let saved = system::save(&service, "one", &link).and_then(|()| system::load(&service, "one"));
        let refused = system::save(&service, "one", &too_long);
        let kept = system::load(&service, "one");
        let new = (system::save(&service, "two", &too_long), system::load(&service, "two"));
        let made: Vec<_> = others.iter().map(|o| system::save(o, "one", &link)).collect();
        let reset = system::forget_all(&service);
        let gone = system::load(&service, "one");
        let stay: Vec<_> = others.iter().map(|o| system::load(o, "one")).collect();
        for name in others.iter().chain([&service]) {
            let _ = system::forget(name, "one");
            let _ = system::forget(name, "two");
        }
        assert_eq!((saved, refused, kept), (Ok(link.clone()), Err(Trouble::Locked), Ok(link.clone())));
        assert_eq!(new, (Err(Trouble::Locked), Err(Trouble::Missing)));
        assert_eq!((made, reset, gone), (vec![Ok(()); 3], Ok(()), Err(Trouble::Missing)));
        assert_eq!(stay, vec![Ok(link); 3]);
    }
}

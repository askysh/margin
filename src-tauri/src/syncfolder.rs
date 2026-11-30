//! Says when the meetings folder is in a folder that syncs to the cloud (D101).
//!
//! Why: Margin saves each meeting and its audio, about 350 MB for each hour of a call, as
//! plain files. A sync service uploads them. The README says that audio stays on the Mac, so
//! Setup and Settings must say when it does not. Margin never moves files because of this.
//!
//! - Windows: OneDrive, found by `win::in_onedrive`.
//! - macOS: iCloud Drive in two forms. The first is a folder in `~/Library/Mobile Documents`
//!   or in an iCloud folder of `~/Library/CloudStorage`. It is found by its path. The second
//!   is "Desktop & Documents Folders": `~/Documents` keeps its path and still syncs. Only
//!   macOS knows that, so Margin asks Foundation for `NSURLIsUbiquitousItemKey` on the
//!   folder. That call reads no file in the folder.
//!
//! The answer is a hint for a note. A wrong "no" shows no note, and a wrong "yes" shows a
//! true sentence about a folder that could sync, so both fail quietly.

use std::path::{Path, PathBuf};

/// The sync service that holds the meetings folder. The UI reads the lower case name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SyncService {
    #[cfg_attr(not(windows), allow(dead_code))]
    OneDrive,
    ICloud,
}

/// The sync service for `folder`, or None. The folder does not need to exist yet.
pub fn detect(folder: &Path) -> Option<SyncService> {
    #[cfg(windows)]
    return crate::win::in_onedrive(folder).then_some(SyncService::OneDrive);
    #[cfg(not(windows))]
    {
        let real = real_path(folder);
        if icloud_by_path(&real, &crate::paths::home()) || is_ubiquitous(&real) {
            return Some(SyncService::ICloud);
        }
        None
    }
}

/// `folder` with symbolic links resolved. A folder that does not exist yet keeps its
/// missing tail and resolves its nearest parent that exists.
#[cfg(not(windows))]
fn real_path(folder: &Path) -> PathBuf {
    let mut tail = Vec::new();
    let mut base = folder;
    loop {
        if let Ok(real) = base.canonicalize() {
            return tail.iter().rev().fold(real, |path, name| path.join(name));
        }
        match (base.parent(), base.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name);
                base = parent;
            }
            _ => return folder.to_path_buf(),
        }
    }
}

/// True when `path` is in iCloud Drive by its place: `home/Library/Mobile Documents`
/// (iCloud Drive is `com~apple~CloudDocs`, and each app has a container there) or an
/// `iCloud` folder in `home/Library/CloudStorage`. The comparison is by whole names.
#[cfg_attr(windows, allow(dead_code))]
fn icloud_by_path(path: &Path, home: &Path) -> bool {
    let library = home.join("Library");
    if path.starts_with(library.join("Mobile Documents")) {
        return true;
    }
    path.strip_prefix(library.join("CloudStorage"))
        .ok()
        .and_then(|rest| rest.components().next())
        .is_some_and(|first| first.as_os_str().to_string_lossy().to_lowercase().starts_with("icloud"))
}

/// True when macOS says the nearest existing folder of `path` is an iCloud item. This is
/// how "Desktop & Documents Folders" shows: the path stays `~/Documents`.
#[cfg(target_os = "macos")]
fn is_ubiquitous(path: &Path) -> bool {
    use objc2::rc::autoreleasepool;
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let mut existing = path;
    while !existing.exists() {
        match existing.parent() {
            Some(parent) => existing = parent,
            None => return false,
        }
    }
    let (Ok(c_path), Some(string_class), Some(url_class)) = (CString::new(existing.as_os_str().as_bytes()), AnyClass::get(c"NSString"), AnyClass::get(c"NSURL")) else {
        return false;
    };
    // The key constant `NSURLIsUbiquitousItemKey` has the text of its own name.
    let key_text = c"NSURLIsUbiquitousItemKey";
    // SAFETY: each call is a documented Foundation call with these argument and return
    // types. `stringWithUTF8String:` and `fileURLWithPath:` return autoreleased objects, so
    // they live until the pool ends and nothing releases them here. Every pointer is checked
    // for null before use. The error argument stays null, so no error object is made.
    autoreleasepool(|_| unsafe {
        let path_string: *mut AnyObject = objc2::msg_send![string_class, stringWithUTF8String: c_path.as_ptr()];
        let key: *mut AnyObject = objc2::msg_send![string_class, stringWithUTF8String: key_text.as_ptr()];
        if path_string.is_null() || key.is_null() {
            return false;
        }
        let url: *mut AnyObject = objc2::msg_send![url_class, fileURLWithPath: path_string];
        if url.is_null() {
            return false;
        }
        let mut value: *mut AnyObject = std::ptr::null_mut();
        let ok: Bool = objc2::msg_send![url, getResourceValue: &mut value as *mut *mut AnyObject, forKey: key, error: std::ptr::null_mut::<*mut AnyObject>()];
        if !ok.as_bool() || value.is_null() {
            return false;
        }
        let yes: Bool = objc2::msg_send![value, boolValue];
        yes.as_bool()
    })
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn is_ubiquitous(_path: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: &str = "/Users/t";

    #[test]
    fn icloud_drive_and_app_containers_are_found_by_path() {
        let home = Path::new(HOME);
        assert!(icloud_by_path(Path::new("/Users/t/Library/Mobile Documents/com~apple~CloudDocs/Meetings"), home));
        assert!(icloud_by_path(Path::new("/Users/t/Library/Mobile Documents/iCloud~md~obsidian/Documents/v"), home));
        assert!(icloud_by_path(Path::new("/Users/t/Library/CloudStorage/iCloudDrive/Meetings"), home));
    }

    #[test]
    fn other_folders_are_not_icloud_by_path() {
        let home = Path::new(HOME);
        assert!(!icloud_by_path(Path::new("/Users/t/Documents/Meetings"), home));
        assert!(!icloud_by_path(Path::new("/Users/t/Library/CloudStorage/Dropbox/Meetings"), home));
        assert!(!icloud_by_path(Path::new("/Users/t/Library/CloudStorage"), home), "the folder itself holds no service");
        assert!(!icloud_by_path(Path::new("/Users/t/Library/Mobile Documents2/x"), home), "whole names only");
        assert!(!icloud_by_path(Path::new("/Users/other/Library/Mobile Documents/x"), home), "another account");
    }

    #[cfg(not(windows))]
    #[test]
    fn a_missing_folder_resolves_its_nearest_parent() {
        let base = std::env::temp_dir().join(format!("margin-sync-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let real_base = base.canonicalize().unwrap();
        assert_eq!(real_path(&base.join("a").join("b")), real_base.join("a").join("b"));
        assert_eq!(detect(&base.join("a").join("b")), None, "a temporary folder is not synced");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(not(windows))]
    #[test]
    fn a_link_into_icloud_drive_is_found() {
        let home = std::env::temp_dir().join(format!("margin-sync-home-{}", std::process::id()));
        let drive = home.join("Library/Mobile Documents/com~apple~CloudDocs");
        std::fs::create_dir_all(&drive).unwrap();
        let link = home.join("Meetings");
        std::os::unix::fs::symlink(&drive, &link).unwrap();
        let home_real = home.canonicalize().unwrap();
        assert!(icloud_by_path(&real_path(&link.join("new")), &home_real));
        std::fs::remove_dir_all(&home).unwrap();
    }
}

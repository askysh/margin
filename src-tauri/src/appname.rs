//! The name that the app shows: Margin on macOS, Margin Notes on Windows (D61). Each message
//! that a user can see takes it from here. Logs, code and files keep "Margin".

/// The name as a literal, for `concat!`. In `format!` use `{APP_NAME}`.
#[cfg(windows)]
macro_rules! app_name {
    () => {
        "Margin Notes"
    };
}
#[cfg(not(windows))]
macro_rules! app_name {
    () => {
        "Margin"
    };
}

pub const APP_NAME: &str = app_name!();

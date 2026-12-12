//! Where the editor keeps what is the user's rather than a model's.

use std::path::PathBuf;

/// The platform's per-user state directory: `$XDG_STATE_HOME` (else
/// `~/.local/state`) on Linux and other unixes, `~/Library/Application
/// Support` on macOS, `%LOCALAPPDATA%` on Windows, each with `catchlight`
/// under it. `CATCHLIGHT_STATE_DIR` replaces all of that. `None` when `var`
/// names none of them.
pub fn user_state_dir(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    // Relative values are ignored, as the XDG spec requires of its variables.
    let absolute = |name: &str| {
        var(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    if let Some(state) = absolute("CATCHLIGHT_STATE_DIR") {
        return Some(state);
    }
    let base = if cfg!(windows) {
        absolute("LOCALAPPDATA")?
    } else if cfg!(target_os = "macos") {
        absolute("HOME")?.join("Library/Application Support")
    } else {
        absolute("XDG_STATE_HOME").or_else(|| Some(absolute("HOME")?.join(".local/state")))?
    };
    Some(base.join("catchlight"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::OsString;

    fn dir_from(vars: &[(&str, &str)]) -> Option<PathBuf> {
        let vars: HashMap<&str, OsString> = vars.iter().map(|(k, v)| (*k, v.into())).collect();
        user_state_dir(|name| vars.get(name).cloned())
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn state_lives_under_xdg_state_home_else_the_home_state_directory() {
        assert_eq!(
            dir_from(&[("XDG_STATE_HOME", "/state"), ("HOME", "/h")]),
            Some(PathBuf::from("/state/catchlight"))
        );
        for ignored in ["", "relative/state"] {
            assert_eq!(
                dir_from(&[("XDG_STATE_HOME", ignored), ("HOME", "/h")]),
                Some(PathBuf::from("/h/.local/state/catchlight"))
            );
        }
        assert_eq!(dir_from(&[("XDG_STATE_HOME", "state")]), None);
        assert_eq!(dir_from(&[("HOME", "")]), None);
        assert_eq!(dir_from(&[]), None);
        assert_eq!(
            dir_from(&[("CATCHLIGHT_STATE_DIR", "/s"), ("XDG_STATE_HOME", "/state")]),
            Some(PathBuf::from("/s"))
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn state_lives_in_application_support() {
        assert_eq!(
            dir_from(&[("HOME", "/h"), ("XDG_STATE_HOME", "/state")]),
            Some(PathBuf::from("/h/Library/Application Support/catchlight"))
        );
        assert_eq!(dir_from(&[]), None);
    }

    #[cfg(windows)]
    #[test]
    fn state_lives_in_local_app_data() {
        assert_eq!(
            dir_from(&[("LOCALAPPDATA", r"C:\Users\u\AppData\Local")]),
            Some(PathBuf::from(r"C:\Users\u\AppData\Local\catchlight"))
        );
        assert_eq!(dir_from(&[("HOME", r"C:\Users\u")]), None);
    }
}

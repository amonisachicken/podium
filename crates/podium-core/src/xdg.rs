//! XDG base directory resolution.
//!
//! All environment access goes through [`XdgPaths::from_lookup`] so tests can
//! run without touching the process environment.

use std::path::{Path, PathBuf};

/// Resolved XDG base directories plus the application search roots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XdgPaths {
    data_home: PathBuf,
    config_home: PathBuf,
    cache_home: PathBuf,
    data_dirs: Vec<PathBuf>,
}

impl Default for XdgPaths {
    fn default() -> Self {
        Self::from_env()
    }
}

impl XdgPaths {
    /// Resolve the paths from the current process environment.
    pub fn from_env() -> Self {
        Self::from_lookup(|key| std::env::var(key).ok())
    }

    /// Resolve the paths from an arbitrary variable lookup.
    pub fn from_lookup(mut lookup: impl FnMut(&str) -> Option<String>) -> Self {
        let home = lookup("HOME")
            .filter(|value| !value.is_empty())
            .map_or_else(|| PathBuf::from("/"), PathBuf::from);

        let absolute = |value: Option<String>| -> Option<PathBuf> {
            // Per the spec, relative paths must be ignored.
            value
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };

        let data_home =
            absolute(lookup("XDG_DATA_HOME")).unwrap_or_else(|| home.join(".local").join("share"));
        let config_home =
            absolute(lookup("XDG_CONFIG_HOME")).unwrap_or_else(|| home.join(".config"));
        let cache_home = absolute(lookup("XDG_CACHE_HOME")).unwrap_or_else(|| home.join(".cache"));

        let mut data_dirs = Vec::new();
        if let Some(raw) = lookup("XDG_DATA_DIRS") {
            for entry in raw.split(':') {
                if entry.is_empty() {
                    continue;
                }
                let path = PathBuf::from(entry);
                if path.is_absolute() && !data_dirs.contains(&path) {
                    data_dirs.push(path);
                }
            }
        }
        if data_dirs.is_empty() {
            data_dirs.push(PathBuf::from("/usr/local/share"));
            data_dirs.push(PathBuf::from("/usr/share"));
        }

        Self {
            data_home,
            config_home,
            cache_home,
            data_dirs,
        }
    }

    pub fn data_home(&self) -> &Path {
        &self.data_home
    }

    pub fn config_home(&self) -> &Path {
        &self.config_home
    }

    pub fn cache_home(&self) -> &Path {
        &self.cache_home
    }

    pub fn data_dirs(&self) -> &[PathBuf] {
        &self.data_dirs
    }

    /// Every directory that may contain `.desktop` files, in precedence order.
    ///
    /// Earlier roots win when two files share a desktop id. Flatpak and Snap
    /// export directories are appended explicitly because plenty of sessions do
    /// not put them on `XDG_DATA_DIRS`.
    pub fn application_roots(&self) -> Vec<PathBuf> {
        let mut roots = Vec::with_capacity(self.data_dirs.len() + 4);
        roots.push(self.data_home.join("applications"));
        for dir in &self.data_dirs {
            roots.push(dir.join("applications"));
        }
        roots.push(
            self.data_home
                .join("flatpak")
                .join("exports")
                .join("share")
                .join("applications"),
        );
        roots.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));
        roots.push(PathBuf::from("/var/lib/snapd/desktop/applications"));

        let mut deduped: Vec<PathBuf> = Vec::with_capacity(roots.len());
        for root in roots {
            if !deduped.contains(&root) {
                deduped.push(root);
            }
        }
        deduped
    }

    /// `$XDG_CONFIG_HOME/podium`, the user-facing configuration directory.
    pub fn podium_config_dir(&self) -> PathBuf {
        self.config_home.join("podium")
    }

    /// `$XDG_CACHE_HOME/podium`, for icon and scan caches.
    pub fn podium_cache_dir(&self) -> PathBuf {
        self.cache_home.join("podium")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(vars: &[(&str, &str)]) -> XdgPaths {
        let owned: Vec<(String, String)> = vars
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        XdgPaths::from_lookup(|key| {
            owned
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        })
    }

    #[test]
    fn applies_defaults() {
        let xdg = paths(&[("HOME", "/home/alice")]);
        assert_eq!(xdg.data_home(), Path::new("/home/alice/.local/share"));
        assert_eq!(xdg.config_home(), Path::new("/home/alice/.config"));
        assert_eq!(
            xdg.data_dirs(),
            &[
                PathBuf::from("/usr/local/share"),
                PathBuf::from("/usr/share")
            ]
        );
    }

    #[test]
    fn ignores_relative_xdg_paths() {
        let xdg = paths(&[("HOME", "/home/alice"), ("XDG_DATA_HOME", "relative/dir")]);
        assert_eq!(xdg.data_home(), Path::new("/home/alice/.local/share"));
    }

    #[test]
    fn splits_and_dedupes_data_dirs() {
        let xdg = paths(&[
            ("HOME", "/home/alice"),
            ("XDG_DATA_DIRS", "/opt/share:/usr/share:/opt/share"),
        ]);
        assert_eq!(
            xdg.data_dirs(),
            &[PathBuf::from("/opt/share"), PathBuf::from("/usr/share")]
        );
    }

    #[test]
    fn application_roots_put_user_data_first() {
        let xdg = paths(&[("HOME", "/home/alice"), ("XDG_DATA_DIRS", "/usr/share")]);
        let roots = xdg.application_roots();
        assert_eq!(
            roots[0],
            PathBuf::from("/home/alice/.local/share/applications")
        );
        assert_eq!(roots[1], PathBuf::from("/usr/share/applications"));
        assert!(roots.contains(&PathBuf::from(
            "/var/lib/flatpak/exports/share/applications"
        )));
    }
}

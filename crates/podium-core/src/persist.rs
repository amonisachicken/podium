//! Saving and loading the layout.
//!
//! The layout lives in `$XDG_CONFIG_HOME/podium/layout.json`. Writes go through
//! a temporary file in the same directory followed by `rename`, so a crash can
//! never leave a half written layout behind.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::SCHEMA_VERSION;
use crate::model::Layout;
use crate::xdg::XdgPaths;

#[derive(Debug, Error)]
pub enum PersistError {
    #[error("failed to read {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to parse {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("layout schema {found} is newer than supported schema {supported}")]
    UnsupportedSchema { found: u32, supported: u32 },
    #[error("failed to write {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// `$XDG_CONFIG_HOME/podium/layout.json`.
pub fn layout_path(xdg: &XdgPaths) -> PathBuf {
    xdg.podium_config_dir().join("layout.json")
}

/// Load a layout. Returns `None` when the file does not exist yet.
pub fn load(path: &Path) -> Result<Option<Layout>, PersistError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(PersistError::Read {
                path: path.to_owned(),
                source,
            });
        }
    };

    let layout: Layout = serde_json::from_slice(&bytes).map_err(|source| PersistError::Parse {
        path: path.to_owned(),
        source,
    })?;

    if layout.schema > SCHEMA_VERSION {
        return Err(PersistError::UnsupportedSchema {
            found: layout.schema,
            supported: SCHEMA_VERSION,
        });
    }

    Ok(Some(layout))
}

/// Load the layout, or return an empty one when it is missing or unreadable.
///
/// A corrupt layout must not stop the launcher from starting; the error is
/// returned so the caller can show it and offer a reset.
pub fn load_or_default(path: &Path) -> (Layout, Option<PersistError>) {
    match load(path) {
        Ok(Some(layout)) => (layout, None),
        Ok(None) => (Layout::default(), None),
        Err(error) => (Layout::default(), Some(error)),
    }
}

/// Atomically write a layout.
pub fn save(path: &Path, layout: &Layout) -> Result<(), PersistError> {
    let mut layout = layout.clone();
    layout.schema = SCHEMA_VERSION;

    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|source| PersistError::Write {
        path: parent.to_owned(),
        source,
    })?;

    let temporary = temporary_path(path);
    let result = write_and_rename(&temporary, path, &layout);
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn write_and_rename(
    temporary: &Path,
    destination: &Path,
    layout: &Layout,
) -> Result<(), PersistError> {
    let json = serde_json::to_vec_pretty(layout).map_err(|source| PersistError::Parse {
        path: destination.to_owned(),
        source,
    })?;

    {
        let mut file = fs::File::create(temporary).map_err(|source| PersistError::Write {
            path: temporary.to_owned(),
            source,
        })?;
        file.write_all(&json)
            .map_err(|source| PersistError::Write {
                path: temporary.to_owned(),
                source,
            })?;
        file.write_all(b"\n")
            .map_err(|source| PersistError::Write {
                path: temporary.to_owned(),
                source,
            })?;
        file.sync_all().map_err(|source| PersistError::Write {
            path: temporary.to_owned(),
            source,
        })?;
    }

    fs::rename(temporary, destination).map_err(|source| PersistError::Write {
        path: destination.to_owned(),
        source,
    })
}

fn temporary_path(path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .map_or_else(|| "layout.json".into(), |name| name.to_os_string());
    let mut name = file_name;
    name.push(format!(".tmp-{}-{counter}", std::process::id()));
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::DesktopId;
    use crate::model::{AppSlot, Slot};

    fn layout_with_apps(ids: &[&str]) -> Layout {
        let mut layout = Layout::default();
        for id in ids {
            layout
                .items
                .push(Slot::App(AppSlot::new(DesktopId::new(*id))));
        }
        layout
    }

    #[test]
    fn round_trips_a_layout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.json");
        let layout = layout_with_apps(&["a.desktop", "b.desktop"]);

        save(&path, &layout).unwrap();
        let loaded = load(&path).unwrap().expect("layout");
        assert_eq!(loaded, layout);
        assert!(path.with_file_name("layout.json").exists());
    }

    #[test]
    fn missing_file_is_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load(&dir.path().join("layout.json")).unwrap().is_none());
        let (layout, error) = load_or_default(&dir.path().join("layout.json"));
        assert!(layout.is_empty());
        assert!(error.is_none());
    }

    #[test]
    fn corrupt_file_reports_an_error_and_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.json");
        fs::write(&path, "{not json").unwrap();

        assert!(matches!(load(&path), Err(PersistError::Parse { .. })));
        let (layout, error) = load_or_default(&path);
        assert!(layout.is_empty());
        assert!(error.is_some());
    }

    #[test]
    fn refuses_newer_schemas_instead_of_clobbering() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.json");
        fs::write(&path, r#"{"schema":999,"items":[]}"#).unwrap();

        assert!(matches!(
            load(&path),
            Err(PersistError::UnsupportedSchema { found: 999, .. })
        ));
    }

    #[test]
    fn write_leaves_no_temporary_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layout.json");
        save(&path, &layout_with_apps(&["a.desktop"])).unwrap();

        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn creates_missing_parent_directories() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("dir").join("layout.json");
        save(&path, &Layout::default()).unwrap();
        assert!(path.exists());
    }
}

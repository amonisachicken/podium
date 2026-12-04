//! End to end exercise of the core: scan a fake application root, build a
//! layout, persist it, simulate an uninstall and reload.

use std::fs;
use std::path::Path;

use podium_core::{
    FilterOptions, GridSpec, Layout, LoadOptions, LocaleChain, ResolvedItem, ScanOptions, Scanner,
    Slot, XdgPaths, load, reconcile, resolve, save,
};

struct World {
    dir: tempfile::TempDir,
}

impl World {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().expect("tempdir"),
        }
    }

    fn apps(&self) -> std::path::PathBuf {
        let root = self.dir.path().join("applications");
        fs::create_dir_all(&root).expect("create root");
        root
    }

    fn write(&self, root: &Path, relative: &str, contents: &str) {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, contents).expect("write desktop file");
    }

    fn scan(&self, root: &Path) -> podium_core::ScanSnapshot {
        let options = ScanOptions {
            xdg: XdgPaths::from_lookup(|_| None),
            load: LoadOptions {
                locales: LocaleChain::from_locale("zh_CN.UTF-8"),
                filter: FilterOptions::default(),
            },
            extra_roots: Vec::new(),
            roots: Some(vec![root.to_owned()]),
            max_depth: 4,
        };
        Scanner::new(options).scan()
    }
}

fn desktop(name: &str, exec: &str) -> String {
    format!("[Desktop Entry]\nType=Application\nName={name}\nExec={exec}\nIcon={name}\n")
}

#[test]
fn scan_build_layout_persist_and_survive_an_uninstall() {
    let world = World::new();
    let root = world.apps();

    world.write(
        &root,
        "files.desktop",
        "[Desktop Entry]\nType=Application\nName=Files\nName[zh_CN]=文件\n\
         Comment=Access and organize files\nExec=nautilus %U\nIcon=org.gnome.Nautilus\n",
    );
    world.write(&root, "sub/tool.desktop", &desktop("Tool", "/usr/bin/tool"));
    world.write(
        &root,
        "hidden.desktop",
        "[Desktop Entry]\nType=Application\nName=Hidden\nExec=x\nHidden=true\n",
    );
    world.write(
        &root,
        "link.desktop",
        "[Desktop Entry]\nType=Link\nName=Link\nURL=https://example.com\n",
    );
    world.write(&root, "broken.desktop", "this is not a desktop file\n");

    let snapshot = world.scan(&root);
    assert_eq!(snapshot.len(), 2);
    assert_eq!(
        snapshot.find_id("files.desktop").expect("files").name,
        "文件"
    );
    assert_eq!(
        snapshot.find_id("sub-tool.desktop").expect("tool").name,
        "Tool"
    );
    assert_eq!(snapshot.issues.len(), 1, "the broken file is reported");
    assert_eq!(snapshot.total_excluded(), 2, "hidden + link");

    // First launch: the layout is empty, everything gets appended.
    let mut layout = Layout::default();
    let report = reconcile(&mut layout, &snapshot);
    assert_eq!(report.added.len(), 2);
    assert_eq!(layout.app_count(), 2);

    // Persist and reload.
    let layout_file = world.dir.path().join("config/podium/layout.json");
    save(&layout_file, &layout).expect("save");
    let loaded = load(&layout_file).expect("load").expect("some layout");
    assert_eq!(loaded, layout);

    // The user drags one app into a folder; the folder survives a round trip.
    let mut edited = loaded.clone();
    let removed = edited.remove_app(&podium_core::DesktopId::new("sub-tool.desktop"));
    assert!(removed);
    let folder_id = podium_core::new_folder_id();
    let mut folder = podium_core::FolderSlot::new(folder_id.clone(), "Tools");
    folder
        .items
        .push(podium_core::AppSlot::new(podium_core::DesktopId::new(
            "sub-tool.desktop",
        )));
    edited.items.push(Slot::Folder(folder));
    save(&layout_file, &edited).expect("save folder");
    let reloaded = load(&layout_file).expect("load").expect("some layout");
    assert_eq!(reloaded.folders().count(), 1);

    // Uninstall the tool, rescan, reconcile: the slot is kept as missing.
    fs::remove_file(root.join("sub/tool.desktop")).expect("uninstall");
    let after = world.scan(&root);
    let mut layout_after = reloaded;
    let report = reconcile(&mut layout_after, &after);
    assert_eq!(report.folder_missing.len(), 1);

    let resolved = resolve(&layout_after, &after, GridSpec::LAUNCHPAD);
    let missing = resolved.missing().count();
    assert_eq!(
        missing, 0,
        "missing apps inside folders are not top level items"
    );
    let folder = resolved
        .items
        .iter()
        .find_map(|item| match item {
            ResolvedItem::Folder(folder) => Some(folder),
            _ => None,
        })
        .expect("folder survives");
    assert!(matches!(folder.items[0], ResolvedItem::Missing(_)));
    // The layout only stores ids, so a missing entry falls back to a name
    // derived from its id (`sub-tool.desktop` -> `sub tool`).
    assert_eq!(folder.items[0].display_name(), "sub tool");
}

#[test]
fn empty_scan_and_empty_layout_are_valid() {
    let world = World::new();
    let root = world.apps();
    let snapshot = world.scan(&root);
    assert!(snapshot.is_empty());

    let mut layout = Layout::default();
    let report = reconcile(&mut layout, &snapshot);
    assert!(report.is_empty());

    let resolved = resolve(&layout, &snapshot, GridSpec::LAUNCHPAD);
    assert_eq!(resolved.page_count, 1);
    assert!(resolved.is_empty());
}

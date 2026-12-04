//! A small, dependency-free parser for the freedesktop desktop entry format.
//!
//! The format is line oriented INI with two wrinkles that matter to us:
//! localized keys (`Name[zh_CN]`) and backslash escapes (`\s`, `\n`, `\t`,
//! `\r`, `\\`, `\;`). Values are unescaped lazily so callers that only need
//! the raw string (for example to hand an `Exec` line to GIO) can get it.

use crate::locale::LocaleChain;

/// A parsed desktop file, i.e. a list of groups.
#[derive(Debug, Clone, Default)]
pub struct DesktopFile {
    groups: Vec<Group>,
}

/// One `[Group]` of a desktop file.
#[derive(Debug, Clone, Default)]
pub struct Group {
    name: String,
    entries: Vec<(String, String)>,
}

impl DesktopFile {
    /// Parse a desktop file.
    ///
    /// Parsing is lenient: malformed lines are skipped instead of failing the
    /// whole file, because one bad entry in `/usr/share/applications` must not
    /// break the launcher.
    pub fn parse(input: &str) -> Self {
        let input = input.strip_prefix('\u{feff}').unwrap_or(input);
        let mut groups: Vec<Group> = Vec::new();
        let mut current: Option<usize> = None;

        for line in input.lines() {
            let line = line.trim_end();
            let trimmed = line.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }

            if let Some(name) = trimmed
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
            {
                let name = name.trim().to_owned();
                if name.is_empty() {
                    continue;
                }
                groups.push(Group {
                    name,
                    entries: Vec::new(),
                });
                current = Some(groups.len() - 1);
                continue;
            }

            let Some(index) = current else {
                // Keys before the first group header are not part of the spec.
                continue;
            };
            let Some((key, value)) = trimmed.split_once('=') else {
                continue;
            };
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            let group = &mut groups[index];
            // First definition wins; duplicate keys are common in the wild and
            // the spec leaves the behaviour undefined.
            if group.entries.iter().any(|(existing, _)| existing == key) {
                continue;
            }
            group
                .entries
                .push((key.to_owned(), value.trim().to_owned()));
        }

        Self { groups }
    }

    /// Look up a group by its exact (case sensitive) name.
    pub fn group(&self, name: &str) -> Option<&Group> {
        self.groups.iter().find(|group| group.name == name)
    }

    pub fn has_group(&self, name: &str) -> bool {
        self.group(name).is_some()
    }

    pub fn groups(&self) -> impl Iterator<Item = &Group> {
        self.groups.iter()
    }
}

impl Group {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Raw value for an exact key such as `Name` or `Name[zh_CN]`.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|(existing, _)| existing == key)
            .map(|(_, value)| value.as_str())
    }

    /// Resolve a localized value, falling back to the unlocalized key.
    pub fn localized(&self, key: &str, locales: &LocaleChain) -> Option<&str> {
        for candidate in locales.candidates() {
            let localized = format!("{key}[{candidate}]");
            if let Some(value) = self.get(&localized) {
                return Some(value);
            }
        }
        self.get(key)
    }

    /// True when the key exists and is `true` (also accepts `1`, which some
    /// third-party generators emit).
    pub fn boolean(&self, key: &str) -> bool {
        self.get(key)
            .is_some_and(|value| value.eq_ignore_ascii_case("true") || value == "1")
    }

    /// A `;` separated list value with escapes handled.
    pub fn strings(&self, key: &str) -> Vec<String> {
        self.get(key).map(split_list).unwrap_or_default()
    }
}

/// Split a desktop entry list value on unescaped `;`.
pub fn split_list(value: &str) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut chars = value.chars();

    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next() {
                // Keep the escape sequence intact for `unescape` to handle, but
                // do not let `\;` terminate the item.
                Some(next) => {
                    current.push('\\');
                    current.push(next);
                }
                None => current.push('\\'),
            },
            ';' => {
                let item = unescape(&current);
                if !item.is_empty() {
                    items.push(item);
                }
                current.clear();
            }
            other => current.push(other),
        }
    }

    let item = unescape(&current);
    if !item.is_empty() {
        items.push(item);
    }
    items
}

/// Unescape a desktop entry string value.
pub fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();

    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(';') => out.push(';'),
            // Unknown escape: keep it verbatim rather than silently losing data.
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
# a comment
[Desktop Entry]
Type=Application
Name=Files
Name[zh_CN]=文件
Name[zh_TW]=檔案
Name[zh]=文件
Comment=Access and organize files
Exec=nautilus --new-window %U
Icon=org.gnome.Nautilus
Keywords=folder;manager;explore;disk;filesystem;
Categories=GNOME;GTK;Utility;Core;
Terminal=false

[Desktop Action new-window]
Name=New Window
Exec=nautilus --new-window
"#;

    #[test]
    fn parses_groups_and_keys() {
        let file = DesktopFile::parse(SAMPLE);
        let entry = file.group("Desktop Entry").expect("main group");
        assert_eq!(entry.get("Type"), Some("Application"));
        assert_eq!(entry.get("Terminal"), Some("false"));
        assert!(file.has_group("Desktop Action new-window"));
        assert_eq!(file.groups().count(), 2);
    }

    #[test]
    fn resolves_localized_names() {
        let file = DesktopFile::parse(SAMPLE);
        let entry = file.group("Desktop Entry").unwrap();

        let zh_cn = LocaleChain::from_locale("zh_CN.UTF-8");
        assert_eq!(entry.localized("Name", &zh_cn), Some("文件"));

        let zh_tw = LocaleChain::from_locale("zh_TW.UTF-8");
        assert_eq!(entry.localized("Name", &zh_tw), Some("檔案"));

        let de = LocaleChain::from_locale("de_DE.UTF-8");
        assert_eq!(entry.localized("Name", &de), Some("Files"));

        let c = LocaleChain::from_locale("C");
        assert_eq!(entry.localized("Name", &c), Some("Files"));
    }

    #[test]
    fn splits_lists_and_keeps_escaped_semicolons() {
        let file = DesktopFile::parse(SAMPLE);
        let entry = file.group("Desktop Entry").unwrap();
        assert_eq!(
            entry.strings("Keywords"),
            ["folder", "manager", "explore", "disk", "filesystem"]
        );

        assert_eq!(split_list(r"a\;b;c;"), ["a;b", "c"]);
        assert_eq!(split_list(""), Vec::<String>::new());
    }

    #[test]
    fn unescapes_string_values() {
        assert_eq!(
            unescape(r"line\nbreak\ttab\\slash\sspace"),
            "line\nbreak\ttab\\slash space"
        );
        assert_eq!(unescape(r"\;"), ";");
        assert_eq!(unescape(r"\q"), r"\q");
        assert_eq!(unescape("plain"), "plain");
    }

    #[test]
    fn first_duplicate_key_wins() {
        let file = DesktopFile::parse("[Desktop Entry]\nName=First\nName=Second\n");
        assert_eq!(
            file.group("Desktop Entry").unwrap().get("Name"),
            Some("First")
        );
    }

    #[test]
    fn tolerates_crlf_and_keys_before_groups() {
        let file = DesktopFile::parse("Name=bogus\r\n[Desktop Entry]\r\nName=Ok\r\n");
        assert_eq!(file.group("Desktop Entry").unwrap().get("Name"), Some("Ok"));
    }

    #[test]
    fn treats_one_as_true() {
        let file = DesktopFile::parse("[Desktop Entry]\nHidden=1\nNoDisplay=false\n");
        let entry = file.group("Desktop Entry").unwrap();
        assert!(entry.boolean("Hidden"));
        assert!(!entry.boolean("NoDisplay"));
        assert!(!entry.boolean("Missing"));
    }
}

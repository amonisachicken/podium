//! Minimal UI translation layer (English + Simplified Chinese).
//!
//! The language follows `LANGUAGE`/`LC_ALL`/`LC_MESSAGES`/`LANG` via the same
//! [`LocaleChain`](podium_core::LocaleChain) as desktop-entry localization, and
//! can be forced with `PODIUM_LANG=en` or `PODIUM_LANG=zh`.

use podium_core::LocaleChain;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    English,
    Chinese,
}

impl Language {
    /// Parse an explicit `PODIUM_LANG` value (`en`, `en_US`, `zh`, `zh_CN`…).
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim().to_ascii_lowercase();
        if value.starts_with("zh") {
            Some(Self::Chinese)
        } else if value.starts_with("en") {
            Some(Self::English)
        } else {
            None
        }
    }

    /// Pick a language from a locale candidate chain; defaults to English.
    pub fn from_locales(candidates: &[String]) -> Self {
        if candidates.iter().any(|candidate| {
            candidate.to_ascii_lowercase().split(['.', '@', '_']).next() == Some("zh")
        }) {
            Self::Chinese
        } else {
            Self::English
        }
    }

    pub fn from_env() -> Self {
        if let Some(language) = std::env::var("PODIUM_LANG")
            .ok()
            .and_then(|value| Self::parse(&value))
        {
            return language;
        }
        Self::from_locales(LocaleChain::from_env().candidates())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Messages {
    language: Language,
}

impl Messages {
    pub fn from_env() -> Self {
        Self {
            language: Language::from_env(),
        }
    }

    pub fn for_language(language: Language) -> Self {
        Self { language }
    }

    pub fn language(self) -> Language {
        self.language
    }

    pub fn search_placeholder(self) -> &'static str {
        match self.language {
            Language::English => "Search applications",
            Language::Chinese => "搜索应用",
        }
    }

    pub fn open(self) -> &'static str {
        match self.language {
            Language::English => "Open",
            Language::Chinese => "打开",
        }
    }

    pub fn rename(self) -> &'static str {
        match self.language {
            Language::English => "Rename…",
            Language::Chinese => "重命名…",
        }
    }

    pub fn dissolve_folder(self) -> &'static str {
        match self.language {
            Language::English => "Dissolve Folder",
            Language::Chinese => "解散文件夹",
        }
    }

    pub fn keep_in_dock(self) -> &'static str {
        match self.language {
            Language::English => "Keep in Dock",
            Language::Chinese => "固定在 Dock",
        }
    }

    pub fn already_in_dock(self) -> &'static str {
        match self.language {
            Language::English => "Already in Dock",
            Language::Chinese => "已在 Dock 中",
        }
    }

    pub fn show_in_files(self) -> &'static str {
        match self.language {
            Language::English => "Show in Files",
            Language::Chinese => "在文件管理器中显示",
        }
    }

    pub fn copy_command(self) -> &'static str {
        match self.language {
            Language::English => "Copy Launch Command",
            Language::Chinese => "复制启动命令",
        }
    }

    pub fn new_folder(self) -> &'static str {
        match self.language {
            Language::English => "New Folder",
            Language::Chinese => "新建文件夹",
        }
    }

    pub fn rename_folder_title(self) -> &'static str {
        match self.language {
            Language::English => "Rename Folder",
            Language::Chinese => "重命名文件夹",
        }
    }

    pub fn cancel(self) -> &'static str {
        match self.language {
            Language::English => "Cancel",
            Language::Chinese => "取消",
        }
    }

    pub fn save(self) -> &'static str {
        match self.language {
            Language::English => "Save",
            Language::Chinese => "保存",
        }
    }
}

impl Default for Messages {
    fn default() -> Self {
        Self::for_language(Language::English)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_chinese_locales() {
        assert_eq!(
            Language::from_locales(&["zh_CN.UTF-8".to_owned(), "zh".to_owned()]),
            Language::Chinese
        );
        assert_eq!(
            Language::from_locales(&["en_US.UTF-8".to_owned()]),
            Language::English
        );
        assert_eq!(Language::from_locales(&[]), Language::English);
    }

    #[test]
    fn parses_explicit_overrides() {
        assert_eq!(Language::parse("zh_CN"), Some(Language::Chinese));
        assert_eq!(Language::parse("EN"), Some(Language::English));
        assert_eq!(Language::parse("fr"), None);
    }

    #[test]
    fn translated_strings_differ() {
        let en = Messages::for_language(Language::English);
        let zh = Messages::for_language(Language::Chinese);
        assert_eq!(en.open(), "Open");
        assert_eq!(zh.open(), "打开");
        assert_eq!(zh.new_folder(), "新建文件夹");
        assert_ne!(en.search_placeholder(), zh.search_placeholder());
    }
}

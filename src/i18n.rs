// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Localization loader supporting Haiku `.catkeys` catalogs across 5 locales
//! (`en`, `fr`, `de`, `es`, `ja`).

#![forbid(unsafe_code)]

use renku_kit::{read_bounded_file_nofollow, safe_locale_code, user_home_dir};
use std::collections::HashMap;
use std::path::PathBuf;

const MAX_CATKEYS_BYTES: usize = 64 * 1024;
const EN_CATKEYS: &str = include_str!("../data/locale/catalogs/en.catkeys");
const FR_CATKEYS: &str = include_str!("../data/locale/catalogs/fr.catkeys");
const DE_CATKEYS: &str = include_str!("../data/locale/catalogs/de.catkeys");
const ES_CATKEYS: &str = include_str!("../data/locale/catalogs/es.catkeys");
const JA_CATKEYS: &str = include_str!("../data/locale/catalogs/ja.catkeys");

#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub locale: String,
    entries: HashMap<String, String>,
}

fn resolve_posix_locale(
    lc_all: Option<&str>,
    lc_messages: Option<&str>,
    lang: Option<&str>,
) -> String {
    lc_all
        .filter(|s| !s.is_empty())
        .or_else(|| lc_messages.filter(|s| !s.is_empty()))
        .or_else(|| lang.filter(|s| !s.is_empty()))
        .unwrap_or("en_US.UTF-8")
        .to_string()
}

impl Catalog {
    pub fn from_system_locale() -> Self {
        let lc_all = std::env::var("LC_ALL").ok();
        let lc_messages = std::env::var("LC_MESSAGES").ok();
        let lang = std::env::var("LANG").ok();
        let locale = resolve_posix_locale(
            lc_all.as_deref(),
            lc_messages.as_deref(),
            lang.as_deref(),
        );
        Self::for_locale(&locale)
    }

    pub fn for_locale(locale: &str) -> Self {
        let lang = safe_locale_code(locale);
        let builtin = match lang.as_str() {
            "fr" => FR_CATKEYS,
            "de" => DE_CATKEYS,
            "es" => ES_CATKEYS,
            "ja" => JA_CATKEYS,
            _ => EN_CATKEYS,
        };
        let mut cat = Self::parse_catkeys(builtin);
        cat.locale = lang.clone();

        let home = user_home_dir("/boot/home");
        for disk_path in [
            PathBuf::from(format!(
                "/boot/system/data/locale/catalogs/application/x-vnd.RenkuOS-MissionControl/{lang}.catkeys"
            )),
            home.join(format!(
                "config/data/locale/catalogs/application/x-vnd.RenkuOS-MissionControl/{lang}.catkeys"
            )),
        ] {
            match read_bounded_file_nofollow(&disk_path, MAX_CATKEYS_BYTES) {
                Ok(text) => cat.entries.extend(Self::parse_catkeys(&text).entries),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    eprintln!(
                        "[RenkuMissionControl] warning: skipping unreadable catalog {}: {err}",
                        disk_path.display()
                    );
                }
            }
        }
        cat
    }

    pub fn parse_catkeys(raw: &str) -> Self {
        let mut entries = HashMap::new();
        for (idx, line) in raw.lines().enumerate() {
            if idx == 0 || line.trim().is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 4 {
                entries.insert(parts[0].to_string(), parts[3].to_string());
            }
        }
        Self {
            locale: "en".to_string(),
            entries,
        }
    }

    pub fn tr<'a>(&'a self, key: &'a str) -> &'a str {
        self.entries.get(key).map(String::as_str).unwrap_or(key)
    }

    pub fn workspace_label(&self, index_1_based: usize) -> String {
        format!("{} {}", self.tr("Workspace"), index_1_based)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_all_five_locales_with_localized_workspace_labels() {
        for (loc, expected) in [
            ("en", "Workspace 1"),
            ("fr", "Espace 1"),
            ("de", "Arbeitsfläche 1"),
            ("es", "Espacio 1"),
            ("ja", "ワークスペース 1"),
        ] {
            let cat = Catalog::for_locale(loc);
            assert_eq!(cat.workspace_label(1), expected, "locale={loc}");
            assert!(!cat.tr("No open windows").is_empty());
        }
    }

    #[test]
    fn all_five_locales_cover_every_english_catalog_key() {
        let en = Catalog::parse_catkeys(EN_CATKEYS);
        assert!(en.entries.len() >= 10);
        for (lang, raw) in [
            ("fr", FR_CATKEYS),
            ("de", DE_CATKEYS),
            ("es", ES_CATKEYS),
            ("ja", JA_CATKEYS),
        ] {
            let cat = Catalog::parse_catkeys(raw);
            for key in en.entries.keys() {
                assert!(
                    cat.entries.contains_key(key),
                    "{lang}.catkeys missing key: {key}"
                );
            }
        }
    }

    #[test]
    fn for_locale_rejects_path_traversal_and_sanitizes_locale() {
        let cat = Catalog::for_locale("../../etc/passwd");
        assert_eq!(cat.locale, "en");
        let cat2 = Catalog::for_locale("fr_FR.UTF-8");
        assert_eq!(cat2.locale, "fr");
        // Regression for MC-M6: POSIX LC_ALL > LC_MESSAGES > LANG, skipping empty vars
        assert_eq!(
            resolve_posix_locale(Some("de_DE.UTF-8"), Some("fr_FR.UTF-8"), Some("es_ES.UTF-8")),
            "de_DE.UTF-8"
        );
        assert_eq!(
            resolve_posix_locale(Some(""), Some("fr_FR.UTF-8"), Some("es_ES.UTF-8")),
            "fr_FR.UTF-8"
        );
        assert_eq!(
            resolve_posix_locale(Some(""), Some(""), Some("ja_JP.UTF-8")),
            "ja_JP.UTF-8"
        );
        assert_eq!(resolve_posix_locale(Some(""), None, Some("")), "en_US.UTF-8");
    }
}

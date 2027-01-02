// Copyright 2026, RenkuOS Contributors.
// SPDX-License-Identifier: MIT

//! Localization loader supporting Haiku `.catkeys` catalogs across 5 locales
//! (`en`, `fr`, `de`, `es`, `ja`).

#![forbid(unsafe_code)]

use renku_kit::{detect_system_locale, read_bounded_file_nofollow, safe_locale_code, user_home_dir};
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

impl Catalog {
    /// Detects the active UI locale using `renku_kit::detect_system_locale`
    /// (`LC_ALL` -> `LC_MESSAGES` -> `LANG` -> Haiku `HMF1` `Locale settings` -> `"en"`).
    pub fn from_system_locale() -> Self {
        Self::from_system_locale_with_override(None)
    }

    /// Loads the catalog for `override_code` when non-empty, otherwise detects
    /// the system locale via `renku_kit::detect_system_locale` (including
    /// Haiku's `HMF1` `Locale settings` when POSIX `LC_*`/`LANG` are unset).
    pub fn from_system_locale_with_override(override_code: Option<&str>) -> Self {
        let locale = detect_system_locale(override_code);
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
    }

    #[test]
    fn system_locale_detection_honors_overrides_and_haiku_hmf1_locale_settings() {
        // Override resolution through renku_kit::detect_system_locale (BCP-47, POSIX, traversal).
        assert_eq!(
            Catalog::from_system_locale_with_override(Some("fr-FR")).workspace_label(1),
            "Espace 1"
        );
        assert_eq!(
            Catalog::from_system_locale_with_override(Some("de_DE.UTF-8")).workspace_label(1),
            "Arbeitsfläche 1"
        );
        assert_eq!(
            Catalog::from_system_locale_with_override(Some("ja_JP.UTF-8")).workspace_label(1),
            "ワークスペース 1"
        );
        assert_eq!(
            Catalog::from_system_locale_with_override(Some("../../etc/passwd")).locale,
            "en"
        );

        // System locale detection always yields a safe 2-3 lowercase ASCII locale code.
        let sys = Catalog::from_system_locale();
        assert!((2..=3).contains(&sys.locale.len()));
        assert!(sys.locale.bytes().all(|b| b.is_ascii_lowercase()));

        // Haiku flattened BMessage (HMF1) Locale settings parsing feeds directly into Catalog.
        for (tag, expected_ws, expected_add, expected_rm) in [
            ("fr_FR", "Espace 1", "Ajouter un espace", "Supprimer l'espace"),
            (
                "de_DE",
                "Arbeitsfläche 1",
                "Arbeitsfläche hinzufügen",
                "Arbeitsfläche entfernen",
            ),
            ("es_ES", "Espacio 1", "Añadir espacio", "Eliminar espacio"),
            (
                "ja_JP",
                "ワークスペース 1",
                "ワークスペースを追加",
                "ワークスペースを削除",
            ),
        ] {
            let mut hmf1 = b"HMF1\x00\x00\x00\x00\x00\x00\x00\x00language\0\x00\x00".to_vec();
            hmf1.extend_from_slice(tag.as_bytes());
            hmf1.push(0);
            let detected = renku_kit::parse_haiku_locale_settings(&hmf1)
                .expect("valid HMF1 Locale settings must parse");
            let cat = Catalog::for_locale(&detected);
            assert_eq!(cat.workspace_label(1), expected_ws);
            assert_eq!(cat.tr("Add Workspace"), expected_add);
            assert_eq!(cat.tr("Remove Workspace"), expected_rm);
        }
    }
}

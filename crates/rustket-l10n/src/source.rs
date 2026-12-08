//! Reading the locale files: rust-i18n's `_version: 2` YAML layout, a key
//! with one text per language, parsed as rust-i18n parses it (serde-saphyr
//! into a JSON value).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::Value;

use crate::{Error, LANGS, MOBILE_PREFIX};

/// One key's texts and where it was defined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texts {
    /// The file name (or test origin) the key comes from.
    pub origin: String,
    /// Language code → text.
    pub by_lang: BTreeMap<String, String>,
}

/// Every key of the files read so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Locales {
    pub keys: BTreeMap<String, Texts>,
    /// Languages of the desktop's files that are not generated (a language
    /// the desktop bundles only in part), left out of [`Texts::by_lang`].
    pub ignored_languages: BTreeSet<String>,
}

/// Letters, digits, `_`, `.` and `-`: what the files use, and what the
/// generated Kotlin and resource names can carry without quoting.
pub fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

impl Locales {
    /// Reads every `*.yml` of `dir` in file-name order. `mobile`: the
    /// mobile-only directory, whose keys must start with `mobile.` (and only
    /// theirs may). A subdirectory or a file of another format rust-i18n
    /// reads (`.yaml`, `.json`, `.toml`) fails: its keys would silently be
    /// missing here.
    pub fn read_dir(&mut self, dir: &Path, mobile: bool) -> Result<(), Error> {
        let io = |source| Error::Io {
            path: dir.to_owned(),
            source,
        };
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(dir).map_err(io)? {
            let entry = entry.map_err(io)?;
            let path = entry.path();
            if entry.file_type().map_err(io)?.is_dir() {
                return Err(Error::Unread {
                    path,
                    reason: "a subdirectory",
                });
            }
            match path.extension().and_then(|e| e.to_str()) {
                Some("yml") => paths.push(path),
                Some("yaml" | "json" | "toml") => {
                    return Err(Error::Unread {
                        path,
                        reason: "only *.yml files are read",
                    });
                }
                _ => {}
            }
        }
        paths.sort();
        for path in paths {
            let content = std::fs::read_to_string(&path).map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })?;
            let origin = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let origin = if mobile {
                format!("mobile/locales/{origin}")
            } else {
                origin
            };
            self.add_file(&origin, &content, mobile)?;
        }
        Ok(())
    }

    /// Adds the keys of one file's content.
    pub fn add_file(&mut self, origin: &str, content: &str, mobile: bool) -> Result<(), Error> {
        let format = |reason: String| Error::Format {
            origin: origin.to_owned(),
            reason,
        };
        let value: Value =
            serde_saphyr::from_str(content).map_err(|e| format(first_line(&e.to_string())))?;
        let Value::Object(map) = value else {
            return Err(format("the top level is not a mapping".into()));
        };
        for (key, texts) in map {
            if key == "_version" {
                if texts != 2 {
                    return Err(format("`_version` is not 2".into()));
                }
                continue;
            }
            if !valid_key(&key) {
                return Err(Error::InvalidKey {
                    key,
                    origin: origin.to_owned(),
                });
            }
            if key.starts_with(MOBILE_PREFIX) != mobile {
                return Err(Error::MobilePrefix {
                    key,
                    origin: origin.to_owned(),
                });
            }
            let Value::Object(texts) = texts else {
                return Err(format(format!("{key}: not a mapping of languages")));
            };
            let mut by_lang = BTreeMap::new();
            for (lang, text) in texts {
                if !LANGS.iter().any(|l| l.code == lang) {
                    if !mobile {
                        self.ignored_languages.insert(lang);
                        continue;
                    }
                    return Err(Error::UnknownLanguage {
                        key,
                        origin: origin.to_owned(),
                        lang,
                    });
                }
                let Value::String(text) = text else {
                    return Err(format(format!("{key}.{lang}: not a string")));
                };
                by_lang.insert(lang, text);
            }
            if let Some(first) = self.keys.get(&key) {
                return Err(Error::Duplicate {
                    first: first.origin.clone(),
                    second: origin.to_owned(),
                    key,
                });
            }
            self.keys.insert(
                key,
                Texts {
                    origin: origin.to_owned(),
                    by_lang,
                },
            );
        }
        Ok(())
    }
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or_default().to_owned()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn read(content: &str) -> Result<Locales, Error> {
        let mut l = Locales::default();
        l.add_file("t.yml", content, false)?;
        Ok(l)
    }

    #[test]
    fn reads_the_desktop_layout() {
        let l = read(
            "_version: 2\na.b:\n  en: \"It's \\\"x\\\" \\\\ y\"\n  ru: \"й\"\nc.d-e:\r\n  en: \" \"\r\n",
        )
        .unwrap();
        assert_eq!(l.keys["a.b"].by_lang["en"], "It's \"x\" \\ y");
        assert_eq!(l.keys["a.b"].by_lang["ru"], "й");
        assert_eq!(l.keys["c.d-e"].by_lang["en"], " ");
        assert_eq!(l.keys["a.b"].origin, "t.yml");
    }

    #[test]
    fn rejects_what_the_format_does_not_allow() {
        // A language the generator does not write: left out of the desktop's
        // files (the desktop may bundle one in part), refused in the mobile ones.
        let l = read("a.b:\n  en: \"x\"\n  de: \"y\"\n").unwrap();
        assert_eq!(l.keys["a.b"].by_lang.keys().collect::<Vec<_>>(), ["en"]);
        assert_eq!(l.ignored_languages.iter().collect::<Vec<_>>(), ["de"]);
        assert!(matches!(
            Locales::default().add_file("m.yml", "mobile.b:\n  de: \"x\"\n", true),
            Err(Error::UnknownLanguage { key, lang, .. }) if key == "mobile.b" && lang == "de"
        ));
        assert!(matches!(
            read("a.b:\n  en: \"x\"\na.b:\n  en: \"y\"\n"),
            Err(Error::Format { .. })
        ));
        assert!(matches!(
            read("\"a b\":\n  en: \"x\"\n"),
            Err(Error::InvalidKey { key, .. }) if key == "a b"
        ));
        assert!(matches!(
            read("mobile.x:\n  en: \"x\"\n"),
            Err(Error::MobilePrefix { key, .. }) if key == "mobile.x"
        ));
        assert!(matches!(read("_version: 1\n"), Err(Error::Format { .. })));
        assert!(matches!(
            read("a.b:\n  en: [1]\n"),
            Err(Error::Format { .. })
        ));
        let mut l = Locales::default();
        assert!(matches!(
            l.add_file("m.yml", "a.b:\n  en: \"x\"\n", true),
            Err(Error::MobilePrefix { .. })
        ));
        l.add_file("m.yml", "mobile.a:\n  en: \"x\"\n", true)
            .unwrap();
        assert!(matches!(
            l.add_file("n.yml", "mobile.a:\n  en: \"y\"\n", true),
            Err(Error::Duplicate { key, first, second }) if key == "mobile.a" && first == "m.yml" && second == "n.yml"
        ));
    }

    /// Keys in a subdirectory or in another format rust-i18n reads would be
    /// missing here without a word: they fail instead.
    #[test]
    fn a_directory_holds_only_what_is_read() {
        let dir = std::env::temp_dir().join(format!("rustket-l10n-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.yml"), "a.b:\n  en: \"x\"\n").unwrap();
        std::fs::write(dir.join("notes.txt"), "not a locale file").unwrap();
        Locales::default().read_dir(&dir, false).unwrap();
        for (name, sub) in [
            ("b.yaml", false),
            ("b.json", false),
            ("b.toml", false),
            ("sub", true),
        ] {
            let path = dir.join(name);
            if sub {
                std::fs::create_dir(&path).unwrap();
            } else {
                std::fs::write(&path, "").unwrap();
            }
            let err = Locales::default().read_dir(&dir, false).unwrap_err();
            assert!(
                matches!(&err, Error::Unread { path: p, .. } if *p == path),
                "{name}: {err}"
            );
            if sub {
                std::fs::remove_dir(&path).unwrap();
            } else {
                std::fs::remove_file(&path).unwrap();
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The real files parse, and agree with the desktop's own line reader
    /// (`crates/rustket/src/i18n.rs`, `locale_entries`): a key line, then
    /// `  <lang>: "<JSON string>"`.
    #[test]
    fn desktop_files_parse_as_the_desktop_reads_them() {
        let dir = crate::repo_root().join(crate::DESKTOP_DIR);
        let mut l = Locales::default();
        l.read_dir(&dir, false).unwrap();
        assert!(l.keys.len() > 1000, "{}", l.keys.len());
        let mut lines = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("yml") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let mut key = String::new();
            for line in text.lines() {
                let line = line.trim_end_matches('\r');
                if line.trim().is_empty() || line.starts_with("_version") {
                    continue;
                }
                if !line.starts_with(' ') {
                    key = line.trim_end_matches(':').to_owned();
                    continue;
                }
                let (lang, value) = line.trim().split_once(": ").unwrap();
                let value: String = serde_json::from_str(value).unwrap();
                assert_eq!(l.keys[&key].by_lang[lang], value, "{key} {lang}");
                lines += 1;
            }
        }
        assert_eq!(
            lines,
            l.keys.values().map(|t| t.by_lang.len()).sum::<usize>()
        );
    }
}

//! The mobile apps' strings, generated from the desktop's locale files.
//!
//! Inputs: the desktop's `crates/rustket/locales/*.yml`, the mobile-only
//! `mobile/locales/*.yml` (same format, every key prefixed `mobile.`) and the
//! allowlist `mobile/locales/allowlist.txt`, which names what is exported.
//! Outputs: one Android resource file per language and the Kotlin table the
//! app's resolver looks keys up in ([`android`]); one JSON file per language,
//! the Swift table, the plural rules' cases and the texts that iOS itself looks
//! up for iOS ([`apple`]). The binary writes them; a test checks that the checked-in files equal [`generate`]'s
//! output.

pub mod allowlist;
pub mod android;
pub mod apple;
pub mod catalog;
pub mod source;
pub mod text;

use std::path::{Path, PathBuf};

pub use allowlist::Allowlist;
pub use catalog::{Catalog, Entry, Forms};
pub use source::Locales;

/// The desktop's locale files, relative to the repository root.
pub const DESKTOP_DIR: &str = "crates/rustket/locales";
/// The mobile-only locale files and the allowlist.
pub const MOBILE_DIR: &str = "mobile/locales";
/// What is exported.
pub const ALLOWLIST: &str = "mobile/locales/allowlist.txt";
/// The command that rewrites the generated files, run from the repository root.
pub const REGENERATE: &str = "cargo run -p rustket-l10n";
/// Keys of the mobile-only files start with this.
pub const MOBILE_PREFIX: &str = "mobile.";
/// `mobile.ios.X` is the iPhone's wording of `mobile.X`: written under
/// `mobile.X` for iOS, left out for Android ([`Catalog::twins`]).
pub const IOS_PREFIX: &str = "mobile.ios.";

/// How a language picks the `_one`/`_few`/`_many` variant of a plural group:
/// the desktop's rule (`crates/rustket/src/i18n.rs`, `PluralRule`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluralRule {
    /// `one` for 1, else `many` (English, Spanish).
    OneOther,
    /// `one` (1, 21, …, not 11), `few` (2–4, 22–24, …, not 12–14), else
    /// `many` (Russian).
    EastSlavic,
    /// Always `many` (Thai, Chinese).
    None,
}

/// A variant of a desktop plural group: the key's suffix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Variant {
    One,
    Few,
    Many,
}

impl Variant {
    pub const ALL: [Self; 3] = [Self::One, Self::Few, Self::Many];

    /// `one`, `few` or `many`, as in `<base>_<suffix>`.
    pub fn suffix(self) -> &'static str {
        match self {
            Self::One => "one",
            Self::Few => "few",
            Self::Many => "many",
        }
    }
}

impl PluralRule {
    /// The variant the desktop shows for `n`.
    pub fn variant(self, n: u64) -> Variant {
        match self {
            Self::OneOther => {
                if n == 1 {
                    Variant::One
                } else {
                    Variant::Many
                }
            }
            Self::EastSlavic => {
                let (m10, m100) = (n % 10, n % 100);
                if m10 == 1 && m100 != 11 {
                    Variant::One
                } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
                    Variant::Few
                } else {
                    Variant::Many
                }
            }
            Self::None => Variant::Many,
        }
    }
}

/// A language the desktop bundles completely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lang {
    pub code: &'static str,
    /// The Android resource directory.
    pub android_values: &'static str,
    /// The desktop's rule.
    pub plural: PluralRule,
    /// The CLDR categories Android selects for integers in this language,
    /// each with the desktop variant it shows (see [`Lang::variants`]).
    /// `other` is always there, as Android and lint require.
    pub quantities: &'static [(&'static str, Variant)],
}

impl Lang {
    /// The variants of a plural group this language needs.
    pub fn variants(&self) -> Vec<Variant> {
        let mut v: Vec<Variant> = self.quantities.iter().map(|(_, v)| *v).collect();
        v.sort();
        v.dedup();
        v
    }
}

/// The languages of the locale files, English (the default) first. The
/// desktop's `BUNDLED_COMPLETE` (`crates/rustket/src/i18n.rs`).
pub const LANGS: [Lang; 5] = [
    Lang {
        code: "en",
        android_values: "values",
        plural: PluralRule::OneOther,
        // CLDR: one is the integer 1.
        quantities: &[("one", Variant::One), ("other", Variant::Many)],
    },
    Lang {
        code: "ru",
        android_values: "values-ru",
        plural: PluralRule::EastSlavic,
        // CLDR's integer rules are the desktop's; `other` is only reached by
        // fractions, which a count never is.
        quantities: &[
            ("one", Variant::One),
            ("few", Variant::Few),
            ("many", Variant::Many),
            ("other", Variant::Many),
        ],
    },
    Lang {
        code: "es",
        android_values: "values-es",
        plural: PluralRule::OneOther,
        // CLDR (since v38) has `many` for whole millions; the desktop says
        // `_many` for them as for every count but 1.
        quantities: &[
            ("one", Variant::One),
            ("many", Variant::Many),
            ("other", Variant::Many),
        ],
    },
    Lang {
        code: "th",
        android_values: "values-th",
        plural: PluralRule::None,
        quantities: &[("other", Variant::Many)],
    },
    Lang {
        code: "zh",
        android_values: "values-zh",
        plural: PluralRule::None,
        quantities: &[("other", Variant::Many)],
    },
];

/// Why the strings could not be generated. Each names the key, file or
/// allowlist line at fault.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{origin}: not a locale file of the desktop's format: {reason}")]
    Format { origin: String, reason: String },
    #[error("{key}: defined in {first} and in {second}")]
    Duplicate {
        key: String,
        first: String,
        second: String,
    },
    #[error("{key} ({origin}): unknown language {lang} (expected en, ru, es, th, zh)")]
    UnknownLanguage {
        key: String,
        origin: String,
        lang: String,
    },
    #[error("{key:?} ({origin}): a key holds only ASCII letters, digits, '_', '.' and '-'")]
    InvalidKey { key: String, origin: String },
    #[error("{key} ({origin}): keys of mobile/locales start with `mobile.`, and only they do")]
    MobilePrefix { key: String, origin: String },
    #[error("{ALLOWLIST}:{line}: {reason}")]
    Allowlist { line: usize, reason: String },
    #[error("{ALLOWLIST}:{line}: {entry} matches no key or plural group")]
    NotFound { line: usize, entry: String },
    #[error("{key}: both a key and a plural group ({key}_one, …)")]
    Ambiguous { key: String },
    #[error("{key}: no {lang} text")]
    MissingLanguage { key: String, lang: &'static str },
    #[error("{key}: plural group without {key}_{variant}, which {lang} needs")]
    MissingVariant {
        key: String,
        variant: &'static str,
        lang: &'static str,
    },
    #[error("{key}: the {lang} placeholders {found:?} differ from {expected:?}")]
    Placeholders {
        key: String,
        lang: &'static str,
        expected: Vec<String>,
        found: Vec<String>,
    },
    #[error("{key}: {lang} has a `%{{` that is not a placeholder `%{{name}}`")]
    BadPlaceholder { key: String, lang: &'static str },
    #[error(
        "{key}: plural group without %{{count}} (the apps select the form by the argument count)"
    )]
    PluralWithoutCount { key: String },
    #[error("{key}: the {lang} text holds U+0000, which Android cannot store")]
    Nul { key: String, lang: &'static str },
    #[error("{path}: not read by this generator ({reason}); put the keys into a *.yml file")]
    Unread { path: PathBuf, reason: &'static str },
    #[error("{key} becomes the resource name {name}, which {origin} defines")]
    Reserved {
        key: String,
        name: String,
        origin: String,
    },
    #[error("{key}: the resource name {name} does not start with a letter")]
    ResourceName { key: String, name: String },
    #[error("{key} and {other} both become the resource name {name}")]
    Collision {
        key: String,
        other: String,
        name: String,
    },
    #[error("{key}: the iPhone's wording of {of}, which is not exported")]
    TwinWithoutKey { key: String, of: String },
    #[error("{key} and {of}: one is a plural group, the other is not")]
    TwinKind { key: String, of: String },
    #[error("{key}: the placeholders {found:?} differ from {expected:?} of {of}")]
    TwinPlaceholders {
        key: String,
        of: String,
        expected: Vec<String>,
        found: Vec<String>,
    },
    #[error("{key}: the placeholder {name} cannot name a Swift argument")]
    ArgumentName { key: String, name: String },
}

/// The generated files: `(path relative to the repository root, content)`,
/// in a fixed order, with `\n` line ends.
pub fn generate(root: &Path) -> Result<Vec<(String, String)>, Error> {
    files(&load(root)?, root)
}

/// The generated files of `catalog`, its names checked against what the apps
/// under `root` define by hand and what their languages allow.
pub fn files(catalog: &Catalog, root: &Path) -> Result<Vec<(String, String)>, Error> {
    android::check_names(catalog, root)?;
    apple::check_names(catalog)?;
    let mut files = android::files(catalog);
    files.extend(apple::files(catalog));
    Ok(files)
}

/// The note every generated file carries.
fn origin() -> String {
    format!(
        "Generated by crates/rustket-l10n from {DESKTOP_DIR}, {MOBILE_DIR} and {ALLOWLIST}; \
         do not edit. Regenerate from the repository root: {REGENERATE}"
    )
}

/// Reads the inputs under `root` and resolves the allowlist. Languages of
/// the desktop's files other than [`LANGS`] are left out
/// ([`Catalog::ignored_languages`]).
pub fn load(root: &Path) -> Result<Catalog, Error> {
    let mut locales = Locales::default();
    locales.read_dir(&root.join(DESKTOP_DIR), false)?;
    locales.read_dir(&root.join(MOBILE_DIR), true)?;
    let path = root.join(ALLOWLIST);
    let list = std::fs::read_to_string(&path).map_err(|source| Error::Io { path, source })?;
    Catalog::new(&locales, &Allowlist::parse(&list)?)
}

/// The repository this crate was built in.
pub fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn plural_rule_matches_the_desktop() {
        let ru: Vec<_> = [0, 1, 2, 5, 11, 12, 21, 22, 25, 101, 111, 112, 1000]
            .iter()
            .map(|n| PluralRule::EastSlavic.variant(*n).suffix())
            .collect();
        assert_eq!(
            ru,
            [
                "many", "one", "few", "many", "many", "many", "one", "few", "many", "one", "many",
                "many", "many"
            ]
        );
        assert_eq!(PluralRule::OneOther.variant(1), Variant::One);
        assert_eq!(PluralRule::OneOther.variant(0), Variant::Many);
        assert_eq!(PluralRule::OneOther.variant(21), Variant::Many);
        assert_eq!(PluralRule::None.variant(1), Variant::Many);
        let variants: Vec<Vec<&str>> = LANGS
            .iter()
            .map(|l| l.variants().iter().map(|v| v.suffix()).collect())
            .collect();
        assert_eq!(
            variants,
            [
                vec!["one", "many"],
                vec!["one", "few", "many"],
                vec!["one", "many"],
                vec!["many"],
                vec!["many"],
            ]
        );
        for lang in LANGS {
            assert_eq!(lang.quantities.last().map(|q| q.0), Some("other"));
        }
    }
}

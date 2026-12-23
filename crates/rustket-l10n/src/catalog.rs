//! The exported strings: the allowlist resolved against the locale files and
//! checked (every language present, the same placeholders in each, the
//! variants each language's plural rule needs, distinct resource names).

use std::collections::{BTreeMap, BTreeSet};

use crate::allowlist::{Allowlist, Pattern};
use crate::source::Locales;
use crate::text::{Token, placeholders, tokens};
use crate::{Error, IOS_PREFIX, LANGS, MOBILE_PREFIX, Variant};

/// The argument that selects a plural form and prints as a number, as the
/// desktop passes it (`t!(…, count = n)`) and the facade names it.
pub const COUNT: &str = "count";

/// One exported string or plural group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The key, or the base of a plural group.
    pub key: String,
    /// The Android resource name.
    pub resource: String,
    /// The placeholder names in argument order (sorted), the same in every
    /// language: `%{name}` becomes argument `index + 1`.
    pub args: Vec<String>,
    pub forms: Forms,
}

/// The texts of an [`Entry`], per language in [`LANGS`] order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Forms {
    Single(Vec<Vec<Token>>),
    /// Per language: each Android quantity with its text.
    Plural(Vec<Vec<(&'static str, Vec<Token>)>>),
}

impl Entry {
    pub fn is_plural(&self) -> bool {
        matches!(self.forms, Forms::Plural(_))
    }

    /// The argument printed as a number: [`COUNT`] in a plural group.
    pub fn numeric(&self) -> Option<&str> {
        (self.is_plural() && self.args.iter().any(|a| a == COUNT)).then_some(COUNT)
    }
}

/// Everything exported, by key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    pub entries: BTreeMap<String, Entry>,
    /// The iPhone's wordings (`mobile.ios.X`), by the key they replace
    /// (`mobile.X`), whose `key` and `resource` they carry. Not in `entries`.
    pub twins: BTreeMap<String, Entry>,
    /// Languages of the desktop's files that are not generated.
    pub ignored_languages: BTreeSet<String>,
}

/// The resource name of `key`: every character other than an ASCII letter,
/// digit or `_` becomes `_`.
pub fn resource_name(key: &str) -> String {
    key.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `key` split into a plural base and its variant, when it ends in one.
fn split_variant(key: &str) -> Option<(&str, Variant)> {
    Variant::ALL.into_iter().find_map(|v| {
        key.strip_suffix(v.suffix())
            .and_then(|b| b.strip_suffix('_'))
            .map(|b| (b, v))
    })
}

fn variant_key(base: &str, v: Variant) -> String {
    format!("{base}_{}", v.suffix())
}

/// Whether `base` is a plural group: `base_one` or `base_few` exists (a
/// lone `_many` key is an ordinary key, as `typing.typing_many`).
fn is_group(locales: &Locales, base: &str) -> bool {
    [Variant::One, Variant::Few]
        .iter()
        .any(|v| locales.keys.contains_key(&variant_key(base, *v)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Single,
    Plural,
}

/// Adds `key` as `kind`; a key that is also a plural base is ambiguous.
fn want(wanted: &mut BTreeMap<String, Kind>, key: &str, kind: Kind) -> Result<(), Error> {
    match wanted.insert(key.to_owned(), kind) {
        Some(before) if before != kind => Err(Error::Ambiguous {
            key: key.to_owned(),
        }),
        _ => Ok(()),
    }
}

impl Catalog {
    pub fn new(locales: &Locales, allowlist: &Allowlist) -> Result<Self, Error> {
        let mut wanted: BTreeMap<String, Kind> = BTreeMap::new();
        for (line, pattern) in &allowlist.patterns {
            let mut matched = false;
            match pattern {
                Pattern::Exact(name) => {
                    if let Some((base, _)) =
                        split_variant(name).filter(|(b, _)| is_group(locales, b))
                    {
                        return Err(Error::Allowlist {
                            line: *line,
                            reason: format!(
                                "{name} is a form of the plural group {base}: list {base}"
                            ),
                        });
                    }
                    if locales.keys.contains_key(name) {
                        want(&mut wanted, name, Kind::Single)?;
                        matched = true;
                    } else if Variant::ALL
                        .iter()
                        .any(|v| locales.keys.contains_key(&variant_key(name, *v)))
                    {
                        want(&mut wanted, name, Kind::Plural)?;
                        matched = true;
                    }
                }
                Pattern::Prefix(prefix) => {
                    for key in locales
                        .keys
                        .keys()
                        .filter(|k| k.starts_with(prefix.as_str()))
                    {
                        if key.ends_with("_fmt") {
                            continue;
                        }
                        matched = true;
                        match split_variant(key) {
                            Some((base, _)) if is_group(locales, base) => {
                                want(&mut wanted, base, Kind::Plural)?;
                            }
                            _ => want(&mut wanted, key, Kind::Single)?,
                        }
                    }
                }
            }
            if !matched {
                let entry = match pattern {
                    Pattern::Exact(n) => n.clone(),
                    Pattern::Prefix(p) => format!("{p}*"),
                };
                return Err(Error::NotFound { line: *line, entry });
            }
        }
        let mut entries = BTreeMap::new();
        let mut names: BTreeMap<String, String> = BTreeMap::new();
        for (key, kind) in wanted {
            // The iPhone's wordings follow the keys they replace, below.
            if key.starts_with(IOS_PREFIX) {
                continue;
            }
            if kind == Kind::Single && is_group(locales, &key) {
                return Err(Error::Ambiguous { key });
            }
            let resource = resource_name(&key);
            if !resource.starts_with(|c: char| c.is_ascii_alphabetic()) {
                return Err(Error::ResourceName {
                    key,
                    name: resource,
                });
            }
            if let Some(other) = names.insert(resource.clone(), key.clone()) {
                return Err(Error::Collision {
                    key,
                    other,
                    name: resource,
                });
            }
            let entry = match kind {
                Kind::Single => single(locales, &key, resource)?,
                Kind::Plural => plural(locales, &key, resource)?,
            };
            entries.insert(key, entry);
        }
        // Every twin of the files, whether the allowlist names it or not (a
        // `component.*` skips the `_fmt` keys): one of nothing exported would
        // be dropped without a word.
        for key in locales.keys.keys().filter(|k| k.starts_with(IOS_PREFIX)) {
            let key = match split_variant(key) {
                Some((base, _)) if is_group(locales, base) => base,
                _ => key,
            };
            let of = key.replacen(IOS_PREFIX, MOBILE_PREFIX, 1);
            if !entries.contains_key(&of) {
                return Err(Error::TwinWithoutKey {
                    key: key.to_owned(),
                    of,
                });
            }
        }
        let mut twins = BTreeMap::new();
        for entry in entries.values() {
            if let Some(twin) = twin(locales, entry)? {
                twins.insert(entry.key.clone(), twin);
            }
        }
        Ok(Self {
            entries,
            twins,
            ignored_languages: locales.ignored_languages.clone(),
        })
    }

    pub fn get(&self, key: &str) -> Option<&Entry> {
        self.entries.get(key)
    }
}

/// The iPhone's wording of `entry`, if there is one: the same kind and the
/// same placeholders, so that one call fits both.
fn twin(locales: &Locales, entry: &Entry) -> Result<Option<Entry>, Error> {
    let Some(rest) = entry.key.strip_prefix(MOBILE_PREFIX) else {
        return Ok(None);
    };
    let key = format!("{IOS_PREFIX}{rest}");
    let twin = match (locales.keys.contains_key(&key), is_group(locales, &key)) {
        (false, false) => return Ok(None),
        (true, true) => return Err(Error::Ambiguous { key }),
        (true, false) => single(locales, &key, entry.resource.clone())?,
        (false, true) => plural(locales, &key, entry.resource.clone())?,
    };
    let of = entry.key.clone();
    if twin.is_plural() != entry.is_plural() {
        return Err(Error::TwinKind { key, of });
    }
    if twin.args != entry.args {
        return Err(Error::TwinPlaceholders {
            key,
            of,
            expected: entry.args.clone(),
            found: twin.args,
        });
    }
    Ok(Some(Entry { key: of, ..twin }))
}

/// Tokens per language code.
type ByLang = BTreeMap<&'static str, Vec<Token>>;

/// The tokens of `key` in every language that has a text, each checked
/// against the placeholders of the first (English when present).
fn checked(locales: &Locales, key: &str) -> Result<(BTreeSet<String>, ByLang), Error> {
    let mut out = BTreeMap::new();
    let mut expected: Option<BTreeSet<String>> = None;
    let texts = &locales.keys[key].by_lang;
    for lang in LANGS {
        let Some(text) = texts.get(lang.code).filter(|t| !t.is_empty()) else {
            continue;
        };
        if text.contains('\0') {
            return Err(Error::Nul {
                key: key.to_owned(),
                lang: lang.code,
            });
        }
        let t = tokens(text).ok_or_else(|| Error::BadPlaceholder {
            key: key.to_owned(),
            lang: lang.code,
        })?;
        let found = placeholders(&t);
        match &expected {
            None => expected = Some(found),
            Some(e) if *e != found => {
                return Err(Error::Placeholders {
                    key: key.to_owned(),
                    lang: lang.code,
                    expected: e.iter().cloned().collect(),
                    found: found.into_iter().collect(),
                });
            }
            Some(_) => {}
        }
        out.insert(lang.code, t);
    }
    Ok((expected.unwrap_or_default(), out))
}

fn single(locales: &Locales, key: &str, resource: String) -> Result<Entry, Error> {
    let (args, mut by_lang) = checked(locales, key)?;
    let mut texts = Vec::new();
    for lang in LANGS {
        texts.push(
            by_lang
                .remove(lang.code)
                .ok_or_else(|| Error::MissingLanguage {
                    key: key.to_owned(),
                    lang: lang.code,
                })?,
        );
    }
    Ok(Entry {
        key: key.to_owned(),
        resource,
        args: args.into_iter().collect(),
        forms: Forms::Single(texts),
    })
}

fn plural(locales: &Locales, base: &str, resource: String) -> Result<Entry, Error> {
    let mut args = BTreeSet::new();
    let mut variants = BTreeMap::new();
    for v in Variant::ALL {
        let key = variant_key(base, v);
        if locales.keys.contains_key(&key) {
            let (names, by_lang) = checked(locales, &key)?;
            args.extend(names);
            variants.insert(v, (key, by_lang));
        }
    }
    let mut forms = Vec::new();
    for lang in LANGS {
        let mut items = Vec::new();
        for (quantity, v) in lang.quantities {
            let Some((key, by_lang)) = variants.get(v) else {
                return Err(Error::MissingVariant {
                    key: base.to_owned(),
                    variant: v.suffix(),
                    lang: lang.code,
                });
            };
            let text = by_lang
                .get(lang.code)
                .ok_or_else(|| Error::MissingLanguage {
                    key: key.clone(),
                    lang: lang.code,
                })?;
            items.push((*quantity, text.clone()));
        }
        forms.push(items);
    }
    if !args.contains(COUNT) {
        return Err(Error::PluralWithoutCount {
            key: base.to_owned(),
        });
    }
    Ok(Entry {
        key: base.to_owned(),
        resource,
        args: args.into_iter().collect(),
        forms: Forms::Plural(forms),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const ALL: &str = "en: \"x\"\n  ru: \"x\"\n  es: \"x\"\n  th: \"x\"\n  zh: \"x\"";

    fn locales(yaml: &str) -> Locales {
        let mut l = Locales::default();
        l.add_file("t.yml", yaml, yaml.starts_with(MOBILE_PREFIX))
            .unwrap();
        l
    }

    fn catalog(yaml: &str, allow: &str) -> Result<Catalog, Error> {
        Catalog::new(&locales(yaml), &Allowlist::parse(allow).unwrap())
    }

    /// Five languages of `text` under `key`.
    fn key(key: &str, text: &str) -> String {
        format!(
            "{key}:\n{}\n",
            ALL.replace("\"x\"", &serde_json::to_string(text).unwrap())
                .lines()
                .map(|l| format!("  {}", l.trim()))
                .collect::<Vec<_>>()
                .join("\n")
        )
    }

    #[test]
    fn resolves_keys_prefixes_and_plural_groups() {
        let yaml = [
            key("a.x", "X"),
            key("a.date_fmt", "%Y"),
            key("a.n_one", "%{count} file"),
            key("a.n_few", "%{count} files"),
            key("a.n_many", "%{count} files"),
            key("a.typing_many", "many"),
            key("a.err_too_many", "too many"),
            key("b.y", "Y"),
            key("b.z", "Z"),
            key("b.date_fmt", "%Y"),
            key("c.m_one", "%{count} m"),
            key("c.m_few", "%{count} m"),
            key("c.m_many", "%{count} m"),
        ]
        .concat();
        let c = catalog(&yaml, "a.*\nb.y\nb.date_fmt\nc.m\n").unwrap();
        let keys: Vec<&str> = c.entries.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "a.err_too_many",
                "a.n",
                "a.typing_many",
                "a.x",
                "b.date_fmt",
                "b.y",
                "c.m"
            ]
        );
        assert!(c.entries["a.n"].is_plural());
        assert_eq!(c.entries["a.n"].numeric(), Some(COUNT));
        assert_eq!(c.entries["a.n"].resource, "a_n");
        assert!(!c.entries["a.x"].is_plural());
        assert_eq!(c.entries["a.x"].numeric(), None);
        let Forms::Plural(forms) = &c.entries["c.m"].forms else {
            panic!()
        };
        let quantities: Vec<Vec<&str>> = forms
            .iter()
            .map(|f| f.iter().map(|(q, _)| *q).collect())
            .collect();
        assert_eq!(
            quantities,
            [
                vec!["one", "other"],
                vec!["one", "few", "many", "other"],
                vec!["one", "many", "other"],
                vec!["other"],
                vec!["other"],
            ]
        );
    }

    #[test]
    fn argument_order_is_sorted_and_the_same_for_every_language() {
        let yaml = "k.a:\n  en: \"%{b} %{a} %{c}\"\n  ru: \"%{c} %{a} %{b}\"\n  es: \"%{a}%{b}%{c}\"\n  th: \"%{b}%{c}%{a}\"\n  zh: \"%{c}%{b}%{a}\"\n";
        let c = catalog(yaml, "k.a").unwrap();
        assert_eq!(c.entries["k.a"].args, ["a", "b", "c"]);
        // A plural group: the union of its variants' placeholders.
        let yaml = [
            key("p.n_one", "one %{first}"),
            key("p.n_few", "%{count} %{first}"),
            key("p.n_many", "%{count} %{first}"),
        ]
        .concat();
        let c = catalog(&yaml, "p.n").unwrap();
        assert_eq!(c.entries["p.n"].args, ["count", "first"]);
    }

    #[test]
    fn a_twin_is_kept_apart_under_its_key() {
        let yaml = [
            key("mobile.a.x", "X %{n}"),
            key("mobile.ios.a.x", "%{n} Y"),
            key("mobile.a.n_one", "%{count} file"),
            key("mobile.a.n_few", "%{count} files"),
            key("mobile.a.n_many", "%{count} files"),
            key("mobile.ios.a.n_one", "%{count} thing"),
            key("mobile.ios.a.n_few", "%{count} things"),
            key("mobile.ios.a.n_many", "%{count} things"),
            key("mobile.a.d_fmt", "%Y"),
            key("mobile.ios.a.d_fmt", "%y"),
            key("mobile.a.plain", "p"),
        ]
        .concat();
        let c = catalog(&yaml, "mobile.*\nmobile.a.d_fmt").unwrap();
        let keys: Vec<&str> = c.entries.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "mobile.a.d_fmt",
                "mobile.a.n",
                "mobile.a.plain",
                "mobile.a.x"
            ]
        );
        let twins: Vec<&str> = c.twins.keys().map(String::as_str).collect();
        // The date format's twin follows, though `mobile.*` does not list it.
        assert_eq!(twins, ["mobile.a.d_fmt", "mobile.a.n", "mobile.a.x"]);
        let x = &c.twins["mobile.a.x"];
        assert_eq!(
            (x.key.as_str(), x.resource.as_str()),
            ("mobile.a.x", "mobile_a_x")
        );
        assert_eq!(x.forms, Forms::Single(vec![tokens("%{n} Y").unwrap(); 5]));
        assert_eq!(
            c.entries["mobile.a.x"].forms,
            Forms::Single(vec![tokens("X %{n}").unwrap(); 5])
        );
    }

    #[test]
    fn failures_name_the_key() {
        let cases: Vec<(String, &str, &str)> = vec![
            // A missing language.
            (
                "k.a:\n  en: \"x\"\n  ru: \"x\"\n  es: \"x\"\n  th: \"x\"\n".into(),
                "k.a",
                "k.a: no zh text",
            ),
            // An empty text counts as missing.
            (
                "k.a:\n  en: \"x\"\n  ru: \"\"\n  es: \"x\"\n  th: \"x\"\n  zh: \"x\"\n".into(),
                "k.a",
                "k.a: no ru text",
            ),
            // Placeholders that differ.
            (
                "k.a:\n  en: \"%{n}\"\n  ru: \"%{m}\"\n  es: \"x\"\n  th: \"x\"\n  zh: \"x\"\n"
                    .into(),
                "k.a",
                "k.a: the ru placeholders [\"m\"] differ from [\"n\"]",
            ),
            (key("k.a", "%{n"), "k.a", "k.a: en has a `%{`"),
            // Plural groups without what a language needs.
            (
                [key("k.n_one", "1"), key("k.n_many", "n")].concat(),
                "k.n",
                "k.n: plural group without k.n_few, which ru needs",
            ),
            (
                key("k.n_few", "few"),
                "k.n",
                "k.n: plural group without k.n_one, which en needs",
            ),
            (
                [
                    key("k.n_one", "1"),
                    key("k.n_many", "n"),
                    "k.n_few:\n  en: \"n\"\n  es: \"n\"\n".into(),
                ]
                .concat(),
                "k.n",
                "k.n_few: no ru text",
            ),
            // The allowlist names nothing.
            (
                key("k.a", "x"),
                "k.b",
                "allowlist.txt:1: k.b matches no key",
            ),
            (
                key("k.a", "x"),
                "k.a\nq.*",
                "allowlist.txt:2: q.* matches no key",
            ),
            // A key that is also a plural base.
            (
                [key("k.n", "x"), key("k.n_one", "1")].concat(),
                "k.*",
                "k.n: both a key and a plural group",
            ),
            // Two keys, one resource name.
            (
                [key("k.a-b", "x"), key("k.a_b", "y")].concat(),
                "k.*",
                "k.a_b and k.a-b both become the resource name k_a_b",
            ),
            (key("1.a", "x"), "1.a", "1.a: the resource name 1_a"),
            // A plural group whose form no argument `count` selects.
            (
                [
                    key("k.n_one", "%{n} day"),
                    key("k.n_few", "%{n} days"),
                    key("k.n_many", "%{n} days"),
                ]
                .concat(),
                "k.n",
                "k.n: plural group without %{count}",
            ),
            // A form of a plural group listed instead of its base.
            (
                [
                    key("k.n_one", "%{count} x"),
                    key("k.n_few", "%{count} x"),
                    key("k.n_many", "%{count} x"),
                ]
                .concat(),
                "k.*\nk.n_one",
                "allowlist.txt:2: k.n_one is a form of the plural group k.n: list k.n",
            ),
            // The iPhone's wording of nothing, of another kind, or with other
            // placeholders.
            (
                key("mobile.ios.a.x", "x"),
                "mobile.*",
                "mobile.ios.a.x: the iPhone's wording of mobile.a.x, which is not exported",
            ),
            // Also a date format's, which `mobile.*` does not list.
            (
                [
                    key("mobile.a.x", "x"),
                    key("mobile.a.d_fmt", "%I"),
                    key("mobile.ios.a.e_fmt", "%H"),
                ]
                .concat(),
                "mobile.*\nmobile.a.d_fmt",
                "mobile.ios.a.e_fmt: the iPhone's wording of mobile.a.e_fmt, which is not exported",
            ),
            (
                [
                    key("mobile.a.n", "x"),
                    key("mobile.ios.a.n_one", "%{count} x"),
                    key("mobile.ios.a.n_few", "%{count} x"),
                    key("mobile.ios.a.n_many", "%{count} x"),
                ]
                .concat(),
                "mobile.*",
                "mobile.ios.a.n and mobile.a.n: one is a plural group",
            ),
            (
                [
                    key("mobile.ios.a.n", "x"),
                    key("mobile.a.n_one", "%{count} x"),
                    key("mobile.a.n_few", "%{count} x"),
                    key("mobile.a.n_many", "%{count} x"),
                ]
                .concat(),
                "mobile.*",
                "mobile.ios.a.n and mobile.a.n: one is a plural group",
            ),
            (
                [key("mobile.a.x", "%{n}"), key("mobile.ios.a.x", "%{m}")].concat(),
                "mobile.*",
                "mobile.ios.a.x: the placeholders [\"m\"] differ from [\"n\"] of mobile.a.x",
            ),
            (
                [
                    key("mobile.a.x", "x"),
                    "mobile.ios.a.x:\n  en: \"x\"\n".into(),
                ]
                .concat(),
                "mobile.*",
                "mobile.ios.a.x: no ru text",
            ),
            // A character Android's resources cannot hold.
            (
                key("k.a", "a\u{0}b"),
                "k.a",
                "k.a: the en text holds U+0000",
            ),
        ];
        for (yaml, allow, expected) in cases {
            let err = catalog(&yaml, allow).unwrap_err().to_string();
            assert!(err.contains(expected), "{err:?} lacks {expected:?}");
        }
    }
}

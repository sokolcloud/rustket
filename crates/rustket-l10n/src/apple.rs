//! The iOS output: the texts as JSON, one file per language, and the Swift
//! table `L10n`.
//!
//! A text is the desktop's as it stands: placeholders stay `%{name}`, a `%`
//! is a `%`, and the app's resolver puts the arguments in. A plural group has
//! the desktop's variants the language uses; the resolver picks one with the
//! language's rule, which `plural-cases.json` checks against
//! [`PluralRule::variant`]. A key with a wording of the iPhone's own
//! ([`Catalog::twins`]) is written with that.
//!
//! Besides them the few texts that iOS itself looks up, for a notification
//! that names one instead of carrying it ([`LOOKED_UP`]): in the app's own
//! bundle, where the JSON files are not.

use std::fmt::Write as _;

use crate::catalog::{COUNT, Catalog, Entry, Forms};
use crate::text::Token;
use crate::{Error, LANGS, Lang, PluralRule, Variant, origin};

/// The directory of the texts, relative to the repository root.
pub const STRINGS_DIR: &str = "mobile/ios/Strings";
/// The generated Swift table.
pub const TABLE: &str = "mobile/ios/RustketKit/Strings/L10n.swift";
/// What the desktop's plural rules give, for the test of the Swift rule.
pub const PLURAL_CASES: &str = "mobile/ios/RustketKitTests/Generated/plural-cases.json";
/// The directory of the texts that iOS looks up, one `.lproj` a language.
pub const LOCALIZABLE_DIR: &str = "mobile/ios/Rustket/Localizable";
/// What iOS looks up and the key of its text: every `loc-key` of the push
/// gateway's notifications
/// (`crates/rustket-push-gateway/tests/fixtures/apns.json`).
pub const LOOKED_UP: [(&str, &str); 2] = [
    ("New message", "mobile.push.new_message"),
    ("Encrypted message", "mobile.push.encrypted_message"),
];

/// The files, `(path relative to the repository root, content)`.
pub fn files(catalog: &Catalog) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = LANGS
        .iter()
        .enumerate()
        .map(|(i, lang)| {
            (
                format!("{STRINGS_DIR}/{}.json", lang.code),
                strings(catalog, i, lang),
            )
        })
        .collect();
    out.push((TABLE.to_owned(), table(catalog)));
    out.push((PLURAL_CASES.to_owned(), plural_cases()));
    for (i, lang) in LANGS.iter().enumerate() {
        let path = format!(
            "{LOCALIZABLE_DIR}/{}.lproj/Localizable.strings",
            lproj(lang)
        );
        out.push((path, localizable(catalog, i)));
    }
    out
}

/// The name iOS has for `lang` (`CFBundleLocalizations`): Chinese by its
/// script.
fn lproj(lang: &Lang) -> &'static str {
    match lang.code {
        "zh" => "zh-Hans",
        code => code,
    }
}

/// The [`LOOKED_UP`] texts of language `index` of [`LANGS`] in the format of
/// a `.strings` file. A key that is not exported has no line.
fn localizable(catalog: &Catalog, index: usize) -> String {
    let mut s = format!("/* {} */\n", origin());
    for (name, key) in LOOKED_UP {
        if let Some(Forms::Single(by_lang)) = catalog.entries.get(key).map(|e| &e.forms) {
            let text = source(&by_lang[index])
                .replace('\\', "\\\\")
                .replace('"', "\\\"");
            let _ = writeln!(s, "\"{name}\" = \"{text}\";");
        }
    }
    s
}

/// Fails when a placeholder's name cannot be a Swift argument's: one that
/// starts with a digit, or `_` alone.
pub fn check_names(catalog: &Catalog) -> Result<(), Error> {
    for entry in catalog.entries.values() {
        for name in &entry.args {
            if name == "_" || name.starts_with(|c: char| c.is_ascii_digit()) {
                return Err(Error::ArgumentName {
                    key: entry.key.clone(),
                    name: name.clone(),
                });
            }
        }
    }
    Ok(())
}

/// The exported entries as iOS shows them.
fn entries(catalog: &Catalog) -> impl Iterator<Item = &Entry> {
    catalog
        .entries
        .iter()
        .map(|(key, entry)| catalog.twins.get(key).unwrap_or(entry))
}

/// The locale file's text again.
fn source(text: &[Token]) -> String {
    let mut s = String::new();
    for token in text {
        match token {
            Token::Char(c) => s.push(*c),
            Token::Placeholder(name) => {
                let _ = write!(s, "%{{{name}}}");
            }
        }
    }
    s
}

/// The variants of a plural group that `lang` uses, in [`Variant`]'s order,
/// from its Android items.
fn variants(lang: &Lang, items: &[(&'static str, Vec<Token>)]) -> Vec<(Variant, String)> {
    lang.variants()
        .into_iter()
        .filter_map(|variant| {
            items
                .iter()
                .find(|(q, _)| lang.quantities.contains(&(*q, variant)))
                .map(|(_, text)| (variant, source(text)))
        })
        .collect()
}

fn rule_name(rule: PluralRule) -> &'static str {
    match rule {
        PluralRule::OneOther => "one_other",
        PluralRule::EastSlavic => "east_slavic",
        PluralRule::None => "none",
    }
}

fn quoted(s: &str) -> String {
    serde_json::Value::from(s).to_string()
}

/// `"key": value` pairs on one line.
fn inline(pairs: impl Iterator<Item = (String, String)>) -> String {
    let pairs: Vec<String> = pairs
        .map(|(k, v)| format!("{}: {}", quoted(&k), quoted(&v)))
        .collect();
    format!("{{ {} }}", pairs.join(", "))
}

/// An object of the second level, a member per line.
fn members(lines: &[String]) -> String {
    if lines.is_empty() {
        return "{}".to_owned();
    }
    format!("{{\n    {}\n  }}", lines.join(",\n    "))
}

/// The JSON file of language `index` of [`LANGS`].
fn strings(catalog: &Catalog, index: usize, lang: &Lang) -> String {
    let mut texts = Vec::new();
    let mut plurals = Vec::new();
    for entry in entries(catalog) {
        let key = quoted(&entry.key);
        match &entry.forms {
            Forms::Single(by_lang) => {
                texts.push(format!("{key}: {}", quoted(&source(&by_lang[index]))));
            }
            Forms::Plural(by_lang) => {
                let forms = variants(lang, &by_lang[index])
                    .into_iter()
                    .map(|(v, text)| (v.suffix().to_owned(), text));
                plurals.push(format!("{key}: {}", inline(forms)));
            }
        }
    }
    format!(
        "{{\n  \"generated\": {},\n  \"language\": {},\n  \"plural\": {},\n  \"texts\": {},\n  \"plurals\": {}\n}}\n",
        quoted(&origin()),
        quoted(lang.code),
        quoted(rule_name(lang.plural)),
        members(&texts),
        members(&plurals),
    )
}

/// The counts of [`PLURAL_CASES`], rising.
fn counts() -> impl Iterator<Item = u64> {
    (0..=130).chain([1_000_000, 1_000_001, 5_000_000_021, i64::MAX as u64])
}

fn plural_cases() -> String {
    let cases: Vec<String> = LANGS
        .iter()
        .map(|lang| {
            let forms = counts().map(|n| {
                let form = lang.plural.variant(n).suffix();
                (n.to_string(), form.to_owned())
            });
            format!("{}: {}", quoted(lang.code), inline(forms))
        })
        .collect();
    format!(
        "{{\n  \"generated\": {},\n  \"cases\": {}\n}}\n",
        quoted(&origin()),
        members(&cases),
    )
}

/// The words Swift does not take as a name without backticks.
const KEYWORDS: [&str; 55] = [
    "Any",
    "Protocol",
    "Self",
    "Type",
    "as",
    "associatedtype",
    "break",
    "case",
    "catch",
    "class",
    "continue",
    "default",
    "defer",
    "deinit",
    "do",
    "else",
    "enum",
    "extension",
    "fallthrough",
    "false",
    "fileprivate",
    "for",
    "func",
    "guard",
    "if",
    "import",
    "in",
    "init",
    "inout",
    "internal",
    "is",
    "let",
    "nil",
    "operator",
    "precedencegroup",
    "private",
    "protocol",
    "public",
    "repeat",
    "rethrows",
    "return",
    "self",
    "static",
    "struct",
    "subscript",
    "super",
    "switch",
    "throw",
    "throws",
    "true",
    "try",
    "typealias",
    "var",
    "where",
    "while",
];

fn ident(name: &str) -> String {
    if KEYWORDS.contains(&name) {
        format!("`{name}`")
    } else {
        name.to_owned()
    }
}

/// `text` as one comment line: line breaks and other control characters
/// escaped, no space at the end.
fn comment(text: &str) -> String {
    let mut s = String::new();
    for c in text.chars() {
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            s.extend(c.escape_default());
        } else {
            s.push(c);
        }
    }
    format!("    /// {}", s.trim_end())
}

/// The Swift table: a member per exported key, named as the Android resource.
fn table(catalog: &Catalog) -> String {
    let mut s = format!("// {}\n// swift-format-ignore-file\n\n", origin());
    s.push_str("import RustketCore\n\n");
    s.push_str(
        "/// Every exported key with its arguments, under the name of Android's resource.\n",
    );
    s.push_str("public enum L10n {\n");
    for (i, entry) in entries(catalog).enumerate() {
        if i > 0 {
            s.push('\n');
        }
        s.push_str(&member(entry));
    }
    s.push_str("}\n");
    s
}

fn member(entry: &Entry) -> String {
    let mut s = String::new();
    // English is the first language.
    match &entry.forms {
        Forms::Single(texts) => {
            s.push_str(&comment(&source(&texts[0])));
            s.push('\n');
        }
        Forms::Plural(forms) => {
            for (variant, text) in variants(&LANGS[0], &forms[0]) {
                s.push_str(&comment(&format!("{}: {text}", variant.suffix())));
                s.push('\n');
            }
        }
    }
    let name = ident(&entry.resource);
    let key = quoted(&entry.key);
    if entry.args.is_empty() {
        let _ = writeln!(
            s,
            "    public static let {name} = LocalizedText(key: {key}, args: [])"
        );
        return s;
    }
    // The count of a plural group first, then the others by name.
    let numeric = entry.numeric();
    let mut names: Vec<&str> = entry.args.iter().map(String::as_str).collect();
    names.sort_by_key(|n| Some(*n) != numeric);
    let mut params = Vec::new();
    let mut args = Vec::new();
    for arg in names {
        let param = ident(arg);
        let (kind, value) = if Some(arg) == numeric {
            ("Int64", format!(".{COUNT}(value: {param})"))
        } else {
            ("some TextArgument", format!("{param}.textValue"))
        };
        params.push(format!("{param}: {kind}"));
        args.push(format!("TextArg(name: {}, value: {value})", quoted(arg)));
    }
    let _ = writeln!(
        s,
        "    public static func {name}({}) -> LocalizedText {{\n        LocalizedText(key: {key}, args: [{}])\n    }}",
        params.join(", "),
        args.join(", "),
    );
    s
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::Value;

    use super::*;
    use crate::{Allowlist, IOS_PREFIX, Locales, MOBILE_PREFIX};

    /// One text for all five languages under each key.
    fn catalog(keys: &[(&str, &str)]) -> Catalog {
        let mut yaml = String::new();
        for (key, text) in keys {
            let _ = writeln!(yaml, "{key}:");
            for lang in LANGS {
                let _ = writeln!(yaml, "  {}: {}", lang.code, quoted(text));
            }
        }
        let mut locales = Locales::default();
        locales.add_file("t.yml", &yaml, true).unwrap();
        Catalog::new(&locales, &Allowlist::parse("mobile.*").unwrap()).unwrap()
    }

    /// The repository's locale files and what is exported of them.
    fn real() -> (Catalog, Locales) {
        let root = crate::repo_root();
        let mut locales = Locales::default();
        locales
            .read_dir(&root.join(crate::DESKTOP_DIR), false)
            .unwrap();
        locales
            .read_dir(&root.join(crate::MOBILE_DIR), true)
            .unwrap();
        (crate::load(&root).unwrap(), locales)
    }

    fn parsed(catalog: &Catalog) -> Vec<Value> {
        LANGS
            .iter()
            .enumerate()
            .map(|(i, lang)| serde_json::from_str(&strings(catalog, i, lang)).unwrap())
            .collect()
    }

    #[test]
    fn the_json_file_has_the_agreed_shape() {
        let c = catalog(&[
            ("mobile.b", "100% \"%{n}\" \\ %d\nx"),
            ("mobile.a", "It's"),
            ("mobile.n_one", "%{count} file"),
            ("mobile.n_few", "%{count} files (few)"),
            ("mobile.n_many", "%{count} files"),
        ]);
        let head = format!("{{\n  \"generated\": \"{}\",\n", origin());
        let texts = r#"  "texts": {
    "mobile.a": "It's",
    "mobile.b": "100% \"%{n}\" \\ %d\nx"
  },
  "plurals": {
"#;
        for (i, plural, forms) in [
            (
                0,
                "one_other",
                r#"{ "one": "%{count} file", "many": "%{count} files" }"#,
            ),
            (
                1,
                "east_slavic",
                r#"{ "one": "%{count} file", "few": "%{count} files (few)", "many": "%{count} files" }"#,
            ),
            (
                2,
                "one_other",
                r#"{ "one": "%{count} file", "many": "%{count} files" }"#,
            ),
            (3, "none", r#"{ "many": "%{count} files" }"#),
            (4, "none", r#"{ "many": "%{count} files" }"#),
        ] {
            let lang = LANGS[i];
            assert_eq!(
                strings(&c, i, &lang),
                format!(
                    "{head}  \"language\": \"{}\",\n  \"plural\": \"{plural}\",\n{texts}    \"mobile.n\": {forms}\n  }}\n}}\n",
                    lang.code
                )
            );
        }
    }

    /// Every exported text, in every language, is the locale file's: that of
    /// `mobile.ios.X` where there is one, else the key's own.
    #[test]
    fn every_text_is_the_locale_files() {
        let (catalog, locales) = real();
        assert!(catalog.entries.len() > 100, "{}", catalog.entries.len());
        let original = |key: &str, suffix: &str, lang: &Lang| {
            let twin = key
                .strip_prefix(MOBILE_PREFIX)
                .and_then(|rest| locales.keys.get(&format!("{IOS_PREFIX}{rest}{suffix}")));
            let texts = twin.unwrap_or_else(|| &locales.keys[&format!("{key}{suffix}")]);
            texts.by_lang[lang.code].clone()
        };
        for (lang, file) in LANGS.iter().zip(parsed(&catalog)) {
            assert_eq!(file["language"], lang.code);
            let texts = file["texts"].as_object().unwrap();
            let plurals = file["plurals"].as_object().unwrap();
            for (key, entry) in &catalog.entries {
                if !entry.is_plural() {
                    assert_eq!(texts[key], original(key, "", lang), "{key} {}", lang.code);
                    continue;
                }
                let forms = plurals[key].as_object().unwrap();
                // Each count finds its form, and it is the desktop's.
                let mut used = BTreeSet::new();
                for n in counts() {
                    let form = lang.plural.variant(n).suffix();
                    used.insert(form);
                    assert_eq!(
                        forms[form],
                        original(key, &format!("_{form}"), lang),
                        "{key} {} {n}",
                        lang.code
                    );
                }
                assert_eq!(forms.len(), used.len(), "{key} {}", lang.code);
            }
            assert_eq!(texts.len() + plurals.len(), catalog.entries.len());
        }
    }

    /// The iPhone's wordings reach the iOS files only, under the plain key.
    #[test]
    fn a_twin_replaces_its_key_on_ios_only() {
        let c = catalog(&[
            ("mobile.a", "for %{x} on the one"),
            ("mobile.ios.a", "on the other for %{x}"),
            ("mobile.n_one", "%{count} a"),
            ("mobile.n_few", "%{count} b"),
            ("mobile.n_many", "%{count} c"),
            ("mobile.ios.n_one", "%{count} d"),
            ("mobile.ios.n_few", "%{count} e"),
            ("mobile.ios.n_many", "%{count} f"),
        ]);
        for file in parsed(&c) {
            assert_eq!(
                file["texts"],
                serde_json::json!({ "mobile.a": "on the other for %{x}" })
            );
            assert_eq!(file["plurals"]["mobile.n"]["many"], "%{count} f");
        }
        let swift = table(&c);
        assert!(
            swift.contains("    /// on the other for %{x}\n    public static func mobile_a(x: "),
            "{swift}"
        );
        for (rel, content) in crate::android::files(&c) {
            assert!(!content.contains("mobile.ios"), "{rel}");
            assert!(!content.contains("mobile_ios"), "{rel}");
            assert!(!content.contains("on the other"), "{rel}");
        }
        let (catalog, _) = real();
        assert!(catalog.twins.contains_key("mobile.terms.point_privacy"));
        for (rel, content) in files(&catalog) {
            assert!(!content.contains("mobile.ios."), "{rel}");
            assert!(!content.contains("mobile_ios_"), "{rel}");
        }
    }

    /// No iOS text names the other platform or its services.
    #[test]
    fn no_ios_text_names_android_or_google() {
        let (catalog, _) = real();
        let mut found = Vec::new();
        for (lang, file) in LANGS.iter().zip(parsed(&catalog)) {
            for part in ["texts", "plurals"] {
                for (key, text) in file[part].as_object().unwrap() {
                    let text = text.to_string().to_lowercase();
                    for word in [
                        "google",
                        "firebase",
                        "android",
                        "андроид",
                        "แอนดรอยด์",
                        "安卓",
                        "谷歌",
                        "play store",
                    ] {
                        if text.contains(word) {
                            found.push(format!("{key} ({}): {word}", lang.code));
                        }
                    }
                }
            }
        }
        assert!(
            found.is_empty(),
            "give each a mobile.ios.* wording in mobile/locales/ios.yml: {found:#?}"
        );
    }

    #[test]
    fn the_swift_table_has_the_agreed_members() {
        let c = catalog(&[
            ("mobile.a-b.title", "Two\nlines, "),
            ("mobile.b", "%{where} %{reason}"),
            ("mobile.n_one", "%{count} by %{author}"),
            ("mobile.n_few", "%{count}"),
            ("mobile.n_many", "%{count} by %{author}!"),
            ("mobile.s", "%{count}"),
        ]);
        let expected = r#"// swift-format-ignore-file

import RustketCore

/// Every exported key with its arguments, under the name of Android's resource.
public enum L10n {
    /// Two\nlines,
    public static let mobile_a_b_title = LocalizedText(key: "mobile.a-b.title", args: [])

    /// %{where} %{reason}
    public static func mobile_b(reason: some TextArgument, `where`: some TextArgument) -> LocalizedText {
        LocalizedText(key: "mobile.b", args: [TextArg(name: "reason", value: reason.textValue), TextArg(name: "where", value: `where`.textValue)])
    }

    /// one: %{count} by %{author}
    /// many: %{count} by %{author}!
    public static func mobile_n(count: Int64, author: some TextArgument) -> LocalizedText {
        LocalizedText(key: "mobile.n", args: [TextArg(name: "count", value: .count(value: count)), TextArg(name: "author", value: author.textValue)])
    }

    /// %{count}
    public static func mobile_s(count: some TextArgument) -> LocalizedText {
        LocalizedText(key: "mobile.s", args: [TextArg(name: "count", value: count.textValue)])
    }
}
"#;
        assert_eq!(table(&c), format!("// {}\n{expected}", origin()));
    }

    /// Each exported key has one member, named as Android's resource.
    #[test]
    fn every_key_has_its_member() {
        let (catalog, _) = real();
        let swift = table(&catalog);
        let members: Vec<&str> = swift
            .lines()
            .filter_map(|l| {
                l.strip_prefix("    public static let ")
                    .or_else(|| l.strip_prefix("    public static func "))
            })
            .map(|l| l.split([' ', '(']).next().unwrap().trim_matches('`'))
            .collect();
        let expected: Vec<&str> = catalog
            .entries
            .values()
            .map(|e| e.resource.as_str())
            .collect();
        assert_eq!(members, expected);
    }

    #[test]
    fn a_placeholder_swift_cannot_name_fails() {
        for name in ["1st", "_"] {
            let c = catalog(&[("mobile.a", &format!("%{{{name}}}"))]);
            assert_eq!(
                check_names(&c).unwrap_err().to_string(),
                format!("mobile.a: the placeholder {name} cannot name a Swift argument")
            );
        }
        check_names(&catalog(&[("mobile.a", "%{a_1} %{_b} %{in}")])).unwrap();
    }

    #[test]
    fn plural_cases_hold_the_desktops_rule() {
        let json = plural_cases();
        assert!(json.contains("    \"en\": { \"0\": \"many\", \"1\": \"one\", \"2\": \"many\","));
        let file: Value = serde_json::from_str(&json).unwrap();
        let cases = file["cases"].as_object().unwrap();
        assert_eq!(cases.len(), LANGS.len());
        for lang in LANGS {
            assert_eq!(cases[lang.code].as_object().unwrap().len(), 135);
        }
        for (n, ru, en) in [
            ("0", "many", "many"),
            ("1", "one", "one"),
            ("3", "few", "many"),
            ("11", "many", "many"),
            ("22", "few", "many"),
            ("111", "many", "many"),
            ("121", "one", "many"),
            ("1000000", "many", "many"),
            ("1000001", "one", "many"),
            ("5000000021", "one", "many"),
            ("9223372036854775807", "many", "many"),
        ] {
            assert_eq!(cases["ru"][n], ru, "{n}");
            assert_eq!(cases["en"][n], en, "{n}");
            assert_eq!(cases["es"][n], en, "{n}");
            assert_eq!(cases["th"][n], "many", "{n}");
            assert_eq!(cases["zh"][n], "many", "{n}");
        }
        let line = json.lines().find(|l| l.contains("\"ru\"")).unwrap();
        let written: Vec<u64> = line
            .split('"')
            .filter_map(|part| part.parse().ok())
            .collect();
        assert_eq!(written, counts().collect::<Vec<_>>());
    }
}

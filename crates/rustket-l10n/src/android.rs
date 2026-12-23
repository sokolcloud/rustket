//! The Android output: `res/values*/l10n.xml` and the Kotlin table.
//!
//! A text is written so that `Resources.getString(id, *args)` (or
//! `getQuantityString`) returns exactly the desktop's text: aapt2 escapes
//! for `\`, `'`, `"`, a leading `@` or `?`, line breaks, tabs and other
//! control or white-space characters, spaces that aapt2 would trim or
//! collapse; XML escapes for `&`, `<` and `>`; and `%%` for a literal `%`,
//! since the app always formats (also a text without arguments).
//! Placeholders become `%N$s`, the count of a plural group `%N$d`.
//!
//! Each file also names its language ([`LANGUAGE`]): the app formats and
//! selects plural forms with that language's rules, not the device's, which
//! differ when the device's language is not generated and the English
//! default is shown.

use std::collections::BTreeMap;
use std::path::Path;

use crate::catalog::{Catalog, Entry, Forms};
use crate::text::Token;
use crate::{Error, LANGS, origin};

/// The resource directory, relative to the repository root.
pub const RES_DIR: &str = "mobile/android/app/src/main/res";
/// The generated file's name in each `values*` directory.
pub const FILE_NAME: &str = "l10n.xml";
/// The generated Kotlin table.
pub const TABLE: &str =
    "mobile/android/app/src/main/kotlin/io/github/sokolcloud/rustket/l10n/L10nTable.kt";
/// The Kotlin package of the table and the resolver.
pub const PACKAGE: &str = "io.github.sokolcloud.rustket.l10n";
/// The string resource that holds each file's language code.
pub const LANGUAGE: &str = "l10n_language";

/// The string and plurals names the app defines by hand (`res/values*/*.xml`
/// other than the generated files) and [`LANGUAGE`], each with where it is
/// defined. A directory without them (a test root) defines none.
pub fn hand_written_names(root: &Path) -> Result<BTreeMap<String, String>, Error> {
    let mut names = BTreeMap::from([(LANGUAGE.to_owned(), "the generator".to_owned())]);
    let res = root.join(RES_DIR);
    let Ok(dirs) = std::fs::read_dir(&res) else {
        return Ok(names);
    };
    let io = |path: &Path| {
        let path = path.to_owned();
        move |source| Error::Io { path, source }
    };
    let mut files = Vec::new();
    for dir in dirs {
        let dir = dir.map_err(io(&res))?.path();
        let is_values = dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == "values" || n.starts_with("values-"));
        if !is_values || !dir.is_dir() {
            continue;
        }
        for file in std::fs::read_dir(&dir).map_err(io(&dir))? {
            let path = file.map_err(io(&dir))?.path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if name.ends_with(".xml") && name != FILE_NAME {
                files.push(path);
            }
        }
    }
    files.sort();
    for path in files {
        let xml = std::fs::read_to_string(&path).map_err(io(&path))?;
        let origin = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        for tag in ["<string ", "<plurals "] {
            for rest in xml.split(tag).skip(1) {
                let name = rest
                    .split_once("name=\"")
                    .and_then(|(_, r)| r.split_once('"'))
                    .map(|(n, _)| n);
                if let Some(name) = name {
                    names
                        .entry(name.to_owned())
                        .or_insert_with(|| origin.clone());
                }
            }
        }
    }
    Ok(names)
}

/// Fails when an exported key's resource name is one the app defines by hand
/// ([`hand_written_names`]): aapt2 would refuse the duplicate only in the
/// Android build.
pub fn check_names(catalog: &Catalog, root: &Path) -> Result<(), Error> {
    let names = hand_written_names(root)?;
    for entry in catalog.entries.values() {
        if let Some(origin) = names.get(&entry.resource) {
            return Err(Error::Reserved {
                key: entry.key.clone(),
                name: entry.resource.clone(),
                origin: origin.clone(),
            });
        }
    }
    Ok(())
}

/// The files, `(path relative to the repository root, content)`.
pub fn files(catalog: &Catalog) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = LANGS
        .iter()
        .enumerate()
        .map(|(i, lang)| {
            (
                format!("{RES_DIR}/{}/{FILE_NAME}", lang.android_values),
                resources(catalog, i, lang.code),
            )
        })
        .collect();
    out.push((TABLE.to_owned(), table(catalog)));
    out
}

/// The resource file of language `index` of [`LANGS`].
pub fn resources(catalog: &Catalog, index: usize, code: &str) -> String {
    let mut s = String::new();
    s.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
    s.push_str(&format!("<!-- {} -->\n", origin()));
    s.push_str(&format!("<!-- Language: {code}. -->\n"));
    s.push_str("<resources>\n");
    s.push_str(&format!(
        "    <string name=\"{LANGUAGE}\">{code}</string>\n"
    ));
    for entry in catalog.entries.values() {
        match &entry.forms {
            Forms::Single(texts) => {
                s.push_str(&format!(
                    "    <string name=\"{}\">{}</string>\n",
                    entry.resource,
                    escape(&texts[index], entry)
                ));
            }
            Forms::Plural(forms) => {
                s.push_str(&format!("    <plurals name=\"{}\">\n", entry.resource));
                for (quantity, text) in &forms[index] {
                    s.push_str(&format!(
                        "        <item quantity=\"{quantity}\">{}</item>\n",
                        escape(text, entry)
                    ));
                }
                s.push_str("    </plurals>\n");
            }
        }
    }
    s.push_str("</resources>\n");
    s
}

/// The text of a resource: what aapt2 turns back into `text`, with each
/// placeholder as its positional argument.
pub fn escape(text: &[Token], entry: &Entry) -> String {
    let mut s = String::new();
    // Whether the last character written is white space: aapt2 collapses a
    // run of raw white space into one space, so a space after one is escaped.
    let mut after_space = false;
    for (i, token) in text.iter().enumerate() {
        let c = match token {
            Token::Placeholder(name) => {
                // Every placeholder is in `args` (they are its names).
                let n = entry.args.iter().position(|a| a == name).unwrap_or(0) + 1;
                let conv = if entry.numeric() == Some(name.as_str()) {
                    'd'
                } else {
                    's'
                };
                s.push_str(&format!("%{n}${conv}"));
                after_space = false;
                continue;
            }
            Token::Char(c) => *c,
        };
        let first = i == 0;
        let last = i + 1 == text.len();
        match c {
            ' ' if first || last || after_space => s.push_str("\\u0020"),
            ' ' => s.push(' '),
            '\\' => s.push_str("\\\\"),
            '\'' => s.push_str("\\'"),
            '"' => s.push_str("\\\""),
            '@' | '?' if first => {
                s.push('\\');
                s.push(c);
            }
            '\n' => s.push_str("\\n"),
            '\t' => s.push_str("\\t"),
            '&' => s.push_str("&amp;"),
            '<' => s.push_str("&lt;"),
            '>' => s.push_str("&gt;"),
            '%' => s.push_str("%%"),
            c if c.is_control() || c.is_whitespace() => {
                // White space other than a space would be collapsed; control
                // characters are not allowed raw in XML. All are in the BMP.
                s.push_str(&format!("\\u{:04x}", u32::from(c)));
            }
            c => s.push(c),
        }
        // Escaped white space counts too: whether aapt2 collapses a raw space
        // after an escaped one is not something to rely on.
        after_space = c.is_whitespace();
    }
    s
}

/// The Kotlin table: key → resource, plural flag, argument names in order.
pub fn table(catalog: &Catalog) -> String {
    let mut s = String::new();
    s.push_str(&format!("// {}\n", origin()));
    s.push_str(&format!("package {PACKAGE}\n\n"));
    s.push_str("import io.github.sokolcloud.rustket.R\n\n");
    s.push_str(
        "/** Every exported key: its resource, whether it is a plural group and its argument names in format order. */\n",
    );
    s.push_str("object L10nTable {\n");
    s.push_str("    fun entry(key: String): L10nEntry? = entries[key]\n\n");
    s.push_str("    val keys: Set<String> get() = entries.keys\n\n");
    s.push_str("    private val entries: Map<String, L10nEntry> = hashMapOf(\n");
    for entry in catalog.entries.values() {
        let (kind, plural) = if entry.is_plural() {
            ("plurals", "true")
        } else {
            ("string", "false")
        };
        let args = entry
            .args
            .iter()
            .map(|a| format!("\"{a}\""))
            .collect::<Vec<_>>()
            .join(", ");
        s.push_str(&format!(
            "        \"{}\" to L10nEntry(R.{kind}.{}, {plural}, listOf({args})),\n",
            entry.key, entry.resource
        ));
    }
    s.push_str("    )\n}\n");
    s
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::text::tokens;

    fn entry(args: &[&str], plural: bool) -> Entry {
        Entry {
            key: "k.a".into(),
            resource: "k_a".into(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            forms: if plural {
                Forms::Plural(Vec::new())
            } else {
                Forms::Single(Vec::new())
            },
        }
    }

    fn esc(text: &str, args: &[&str], plural: bool) -> String {
        escape(&tokens(text).unwrap(), &entry(args, plural))
    }

    /// What aapt2 and `String.format` make of an escaped text: the reverse of
    /// [`escape`], written from their rules (escapes after XML entities,
    /// white-space collapsing and trimming of raw spaces, `%%`, positional
    /// arguments), to check that a user sees the desktop's text.
    fn android_shows(escaped: &str, args: &[&str]) -> String {
        let xml = escaped
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&amp;", "&");
        // aapt2: escapes, then trimming and collapsing of raw white space.
        let mut chars: Vec<(char, bool)> = Vec::new(); // (char, escaped)
        let mut it = xml.chars().peekable();
        while let Some(c) = it.next() {
            if c == '\\' {
                let e = it.next().unwrap();
                let c = match e {
                    'n' => '\n',
                    't' => '\t',
                    'u' => {
                        let hex: String = (0..4).map(|_| it.next().unwrap()).collect();
                        char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap()
                    }
                    other => other,
                };
                chars.push((c, true));
            } else {
                assert!(!matches!(c, '\'' | '"'), "unescaped {c} in {escaped:?}");
                chars.push((c, false));
            }
        }
        let raw_ws = |(c, e): &(char, bool)| !*e && c.is_whitespace();
        while chars.first().is_some_and(raw_ws) {
            chars.remove(0);
        }
        while chars.last().is_some_and(raw_ws) {
            chars.pop();
        }
        let mut collapsed: Vec<(char, bool)> = Vec::new();
        for ch in chars {
            if raw_ws(&ch) && collapsed.last().is_some_and(raw_ws) {
                continue;
            }
            collapsed.push(if raw_ws(&ch) { (' ', false) } else { ch });
        }
        let raw: String = collapsed.into_iter().map(|(c, _)| c).collect();
        assert!(!raw.starts_with('@') && !raw.starts_with('?') || escaped.starts_with('\\'));
        // String.format.
        let mut out = String::new();
        let mut it = raw.chars().peekable();
        while let Some(c) = it.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            if it.peek() == Some(&'%') {
                it.next();
                out.push('%');
                continue;
            }
            let n: String = std::iter::from_fn(|| it.next_if(char::is_ascii_digit)).collect();
            assert_eq!(it.next(), Some('$'), "{raw:?}");
            let conv = it.next().unwrap();
            assert!(matches!(conv, 's' | 'd'), "{raw:?}");
            out.push_str(args[n.parse::<usize>().unwrap() - 1]);
        }
        out
    }

    #[test]
    fn special_characters_come_out_as_the_desktop_text() {
        for (text, escaped) in [
            ("It's", "It\\'s"),
            ("Say \"hi\"", "Say \\\"hi\\\""),
            ("¯\\_(ツ)_/¯", "¯\\\\_(ツ)_/¯"),
            ("100%", "100%%"),
            ("%d %s %1$s %n", "%%d %%s %%1$s %%n"),
            ("a & b <i>x</i>", "a &amp; b &lt;i&gt;x&lt;/i&gt;"),
            ("@here", "\\@here"),
            ("?", "\\?"),
            ("a@b?", "a@b?"),
            ("two\nlines", "two\\nlines"),
            ("tab\there", "tab\\there"),
            (" lead", "\\u0020lead"),
            ("trail ", "trail\\u0020"),
            (", ", ",\\u0020"),
            (" ", "\\u0020"),
            ("a  b   c", "a \\u0020b \\u0020\\u0020c"),
            ("a \n b", "a \\n\\u0020b"),
            ("\n x", "\\n\\u0020x"),
            ("nb\u{a0}sp\u{3000}x", "nb\\u00a0sp\\u3000x"),
            ("bell\u{7}", "bell\\u0007"),
            ("", ""),
        ] {
            assert_eq!(esc(text, &[], false), escaped, "{text:?}");
            assert_eq!(android_shows(escaped, &[]), text, "{text:?}");
        }
    }

    #[test]
    fn placeholders_become_positional_arguments() {
        let args = ["author", "text"];
        assert_eq!(esc("%{author}: %{text}", &args, false), "%1$s: %2$s");
        assert_eq!(esc("%{text} — %{author}", &args, false), "%2$s — %1$s");
        assert_eq!(
            android_shows(&esc("%{text} — %{author}", &args, false), &["bob", "hi"]),
            "hi — bob"
        );
        // Next to escapes and spaces.
        let e = esc(" %{author}'s 50% ", &args, false);
        assert_eq!(e, "\\u0020%1$s\\'s 50%%\\u0020");
        assert_eq!(android_shows(&e, &["bob", ""]), " bob's 50% ");
        // The count of a plural group is numeric; elsewhere `count` is text.
        let args = ["count", "first"];
        assert_eq!(
            esc("%{first} and %{count} others", &args, true),
            "%2$s and %1$d others"
        );
        assert_eq!(esc("%{count} items", &args, false), "%1$s items");
        // A placeholder at the start is not a leading `@`/`?`.
        assert_eq!(esc("%{first}?", &args, false), "%2$s?");
    }

    /// The CLDR integer rules Android's ICU selects a quantity by
    /// (`plurals.xml`). A category without an item falls back to `other`.
    fn cldr(code: &str, n: u64) -> &'static str {
        match code {
            "en" => {
                if n == 1 {
                    "one"
                } else {
                    "other"
                }
            }
            "es" => {
                if n == 1 {
                    "one"
                } else if n != 0 && n.is_multiple_of(1_000_000) {
                    "many"
                } else {
                    "other"
                }
            }
            "ru" => {
                let (m10, m100) = (n % 10, n % 100);
                if m10 == 1 && m100 != 11 {
                    "one"
                } else if (2..=4).contains(&m10) && !(12..=14).contains(&m100) {
                    "few"
                } else {
                    "many"
                }
            }
            _ => "other",
        }
    }

    /// The export, and every key of the locale files except the plural
    /// groups without `%{count}`, which the generator refuses (checked here).
    fn real() -> (crate::Catalog, crate::Locales) {
        let root = crate::repo_root();
        let mut locales = crate::Locales::default();
        locales
            .read_dir(&root.join(crate::DESKTOP_DIR), false)
            .unwrap();
        locales
            .read_dir(&root.join(crate::MOBILE_DIR), true)
            .unwrap();
        let bases: std::collections::BTreeSet<String> = locales
            .keys
            .keys()
            .filter_map(|k| k.strip_suffix("_one").or_else(|| k.strip_suffix("_few")))
            .map(str::to_owned)
            .collect();
        let mut countless = 0;
        for base in bases {
            let variants: Vec<String> = ["one", "few", "many"]
                .iter()
                .map(|v| format!("{base}_{v}"))
                .filter(|k| locales.keys.contains_key(k))
                .collect();
            let counted = variants.iter().any(|k| {
                locales.keys[k]
                    .by_lang
                    .values()
                    .any(|t| t.contains("%{count}"))
            });
            if counted {
                continue;
            }
            let err = crate::Catalog::new(&locales, &crate::Allowlist::parse(&base).unwrap())
                .unwrap_err();
            assert!(
                matches!(&err, Error::PluralWithoutCount { key } if *key == base),
                "{err}"
            );
            for k in variants {
                locales.keys.remove(&k);
            }
            countless += 1;
        }
        // `room_render.rel_ago_*`, `room_render.rel_in_*`, `help.usage`, and
        // whatever the desktop adds later.
        assert!(countless >= 7, "{countless} groups without %{{count}}");
        (crate::load(&root).unwrap(), locales)
    }

    /// The desktop's text with `args` substituted as rust-i18n does.
    fn desktop(text: &str, args: &[(&str, String)]) -> String {
        let mut out = text.to_owned();
        for (name, value) in args {
            out = out.replace(&format!("%{{{name}}}"), value);
        }
        out
    }

    /// Every text of the locale files (exported or not, so that the desktop's
    /// apostrophes, quotes, backslashes, percent signs and separators with
    /// spaces are among them), in every language, comes out of Android as the
    /// desktop shows it, arguments in place.
    #[test]
    fn every_text_reads_as_on_the_desktop() {
        let (exported, locales) = real();
        assert!(exported.entries.len() > 100, "{}", exported.entries.len());
        // Every key: each component as a prefix, the `_fmt` keys exactly.
        let mut list: std::collections::BTreeSet<String> = locales
            .keys
            .keys()
            .filter_map(|k| k.rsplit_once('.').map(|(c, _)| format!("{c}.*")))
            .collect();
        list.extend(locales.keys.keys().filter(|k| k.ends_with("_fmt")).cloned());
        let all = list.into_iter().collect::<Vec<_>>().join("\n");
        let catalog =
            crate::Catalog::new(&locales, &crate::Allowlist::parse(&all).unwrap()).unwrap();
        for (key, entry) in &exported.entries {
            assert_eq!(catalog.entries.get(key), Some(entry));
        }
        let mut special = std::collections::BTreeSet::new();
        for entry in catalog.entries.values() {
            let values: Vec<(&str, String)> = entry
                .args
                .iter()
                .map(|a| {
                    let v = if entry.numeric() == Some(a.as_str()) {
                        "7".to_owned()
                    } else {
                        format!("⟨{a} 100%s⟩")
                    };
                    (a.as_str(), v)
                })
                .collect();
            let shown_args: Vec<&str> = values.iter().map(|(_, v)| v.as_str()).collect();
            for (i, lang) in LANGS.iter().enumerate() {
                let texts: Vec<(String, &Vec<Token>)> = match &entry.forms {
                    Forms::Single(t) => vec![(entry.key.clone(), &t[i])],
                    Forms::Plural(f) => f[i]
                        .iter()
                        .map(|(q, t)| {
                            let v = lang.quantities.iter().find(|(qq, _)| qq == q).unwrap().1;
                            (format!("{}_{}", entry.key, v.suffix()), t)
                        })
                        .collect(),
                };
                for (key, tokens) in texts {
                    let original = &locales.keys[&key].by_lang[lang.code];
                    for t in tokens {
                        if let Token::Char(c @ ('\'' | '"' | '%' | '&' | '<' | '\\')) = t {
                            special.insert(*c);
                        }
                    }
                    if original.starts_with(' ') || original.ends_with(' ') {
                        special.insert(' ');
                    }
                    if let Some(c @ ('@' | '?')) = original.chars().next() {
                        special.insert(c);
                    }
                    let escaped = escape(tokens, entry);
                    assert_eq!(
                        android_shows(&escaped, &shown_args),
                        desktop(original, &values),
                        "{key} {}",
                        lang.code
                    );
                }
            }
        }
        // The locale files have these characters to escape, a leading `@`
        // among them (no line break and no leading `?` so far: the synthetic
        // cases above cover those).
        let special: String = special.into_iter().collect();
        for c in " \"%&'<@\\".chars() {
            assert!(special.contains(c), "{c:?} is not in {special:?}");
        }
    }

    /// For every plural group of the locale files (exported or not) and every
    /// count, Android's CLDR category picks an item whose text is the variant
    /// the desktop's rule picks.
    #[test]
    fn plural_items_match_the_desktop_rule_for_every_count() {
        let (exported, locales) = real();
        let bases: std::collections::BTreeSet<&str> = locales
            .keys
            .keys()
            .filter_map(|k| k.strip_suffix("_one"))
            .collect();
        // `mobile.*`, since the iPhone's wordings want the keys they replace.
        let list = bases
            .iter()
            .copied()
            .chain(["mobile.*"])
            .collect::<Vec<_>>()
            .join("\n");
        let catalog =
            crate::Catalog::new(&locales, &crate::Allowlist::parse(&list).unwrap()).unwrap();
        for (key, entry) in &exported.entries {
            if entry.is_plural() {
                assert_eq!(catalog.entries.get(key), Some(entry));
            }
        }
        let counts: Vec<u64> = (0..=1_200)
            .chain([
                100_000,
                1_000_000,
                2_000_000,
                1_000_001,
                21_000_000,
                u64::from(u32::MAX),
                u64::MAX,
            ])
            .collect();
        let mut groups = 0;
        for entry in catalog.entries.values() {
            let Forms::Plural(forms) = &entry.forms else {
                continue;
            };
            groups += 1;
            for (i, lang) in LANGS.iter().enumerate() {
                for n in &counts {
                    let q = cldr(lang.code, *n);
                    let item = forms[i]
                        .iter()
                        .find(|(qq, _)| *qq == q)
                        .or_else(|| forms[i].iter().find(|(qq, _)| *qq == "other"))
                        .unwrap();
                    let variant = lang.plural.variant(*n);
                    let key = format!("{}_{}", entry.key, variant.suffix());
                    let expected = &locales.keys[&key].by_lang[lang.code];
                    assert_eq!(
                        android_shows(&escape(&item.1, entry), &vec!["7"; entry.args.len()]),
                        desktop(
                            expected,
                            &entry
                                .args
                                .iter()
                                .map(|a| (a.as_str(), "7".to_owned()))
                                .collect::<Vec<_>>()
                        ),
                        "{} {} {n}",
                        entry.key,
                        lang.code
                    );
                }
            }
        }
        assert!(groups > 30, "{groups}");
    }

    /// Each file names its language, first, for the app's resolver.
    #[test]
    fn each_file_names_its_language() {
        let catalog = crate::Catalog::default();
        for (i, lang) in LANGS.iter().enumerate() {
            let xml = resources(&catalog, i, lang.code);
            assert!(
                xml.contains(&format!(
                    "<resources>\n    <string name=\"l10n_language\">{}</string>\n",
                    lang.code
                )),
                "{xml}"
            );
        }
    }

    /// An exported name the app defines by hand, or the language's name,
    /// fails the generator instead of the Android build.
    #[test]
    fn hand_written_names_are_reserved() {
        let root = std::env::temp_dir().join(format!("rustket-l10n-res-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let values = root.join(RES_DIR).join("values");
        std::fs::create_dir_all(&values).unwrap();
        std::fs::write(
            values.join("strings.xml"),
            "<resources>\n    <string name=\"diag_version\" translatable=\"false\">V</string>\n    <plurals name=\"diag_n\"><item quantity=\"other\">n</item></plurals>\n</resources>\n",
        )
        .unwrap();
        std::fs::write(
            values.join(FILE_NAME),
            "<resources><string name=\"k_a\">x</string></resources>",
        )
        .unwrap();
        let names = hand_written_names(&root).unwrap();
        assert_eq!(
            names.keys().collect::<Vec<_>>(),
            ["diag_n", "diag_version", "l10n_language"]
        );
        let all = "en: \"x\"\n  ru: \"x\"\n  es: \"x\"\n  th: \"x\"\n  zh: \"x\"";
        for (key, expected) in [
            (
                "diag.version",
                "diag.version becomes the resource name diag_version, which mobile/android/app/src/main/res/values/strings.xml defines",
            ),
            ("diag.n", "diag.n becomes the resource name diag_n"),
            ("l10n.language", "which the generator defines"),
        ] {
            let mut locales = crate::Locales::default();
            locales
                .add_file("t.yml", &format!("{key}:\n  {all}\n"), false)
                .unwrap();
            let catalog =
                crate::Catalog::new(&locales, &crate::Allowlist::parse(key).unwrap()).unwrap();
            let err = check_names(&catalog, &root).unwrap_err().to_string();
            assert!(err.contains(expected), "{err:?} lacks {expected:?}");
        }
        // The generated file's own names are not reserved.
        let mut locales = crate::Locales::default();
        locales
            .add_file("t.yml", &format!("k.a:\n  {all}\n"), false)
            .unwrap();
        let catalog =
            crate::Catalog::new(&locales, &crate::Allowlist::parse("k.a").unwrap()).unwrap();
        check_names(&catalog, &root).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }
}

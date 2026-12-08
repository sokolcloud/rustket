//! `mobile/locales/allowlist.txt`: one entry per line, `#` starts a comment.
//!
//! - `component.key`: that key, or the plural group with that base
//!   (`component.key_one`, `_few`, `_many`).
//! - `component.*`: every key that starts with `component.` (plural groups as
//!   groups), except the date formats (keys ending in `_fmt`), which are
//!   exported only when listed exactly.

use crate::Error;
use crate::source::valid_key;

/// One line of the allowlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pattern {
    /// A key or a plural base.
    Exact(String),
    /// A prefix that ends in `.`.
    Prefix(String),
}

/// The parsed allowlist, in file order, with the line of each pattern.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Allowlist {
    pub patterns: Vec<(usize, Pattern)>,
}

impl Allowlist {
    pub fn parse(content: &str) -> Result<Self, Error> {
        let mut patterns: Vec<(usize, Pattern)> = Vec::new();
        for (i, raw) in content.lines().enumerate() {
            let line = i + 1;
            let entry = raw.split('#').next().unwrap_or_default().trim();
            if entry.is_empty() {
                continue;
            }
            let pattern = match entry.strip_suffix('*') {
                Some(prefix) => {
                    if !prefix.ends_with('.') || !valid_key(prefix) {
                        return Err(Error::Allowlist {
                            line,
                            reason: format!("{entry}: a prefix is written `component.*`"),
                        });
                    }
                    Pattern::Prefix(prefix.to_owned())
                }
                None => {
                    if !valid_key(entry) || entry.ends_with('.') {
                        return Err(Error::Allowlist {
                            line,
                            reason: format!("{entry}: not a key"),
                        });
                    }
                    Pattern::Exact(entry.to_owned())
                }
            };
            if let Some((first, _)) = patterns.iter().find(|(_, p)| *p == pattern) {
                return Err(Error::Allowlist {
                    line,
                    reason: format!("{entry} is already listed on line {first}"),
                });
            }
            patterns.push((line, pattern));
        }
        Ok(Self { patterns })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn parses_entries_and_comments() {
        let a = Allowlist::parse("# c\n\n preview.* # all\ntyping.and_others\r\n").unwrap();
        assert_eq!(
            a.patterns,
            [
                (3, Pattern::Prefix("preview.".into())),
                (4, Pattern::Exact("typing.and_others".into())),
            ]
        );
    }

    #[test]
    fn rejects_bad_lines() {
        for (text, line) in [
            ("a.b\npreview*\n", 2),
            ("a.*.b\n", 1),
            ("a b\n", 1),
            ("a.\n", 1),
            ("*\n", 1),
            ("a.b\na.b\n", 2),
        ] {
            match Allowlist::parse(text) {
                Err(Error::Allowlist { line: l, .. }) => assert_eq!(l, line, "{text:?}"),
                other => panic!("{text:?}: {other:?}"),
            }
        }
    }
}

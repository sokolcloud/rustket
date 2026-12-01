//! A locale text split into literal characters and `%{name}` placeholders,
//! as rust-i18n substitutes them.

use std::collections::BTreeSet;

/// A piece of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    Char(char),
    Placeholder(String),
}

/// Splits `text`. `None` when a `%{` does not open a placeholder
/// (`%{name}`, the name of ASCII letters, digits and `_`). A `%` not followed
/// by `{` is a literal percent sign.
pub fn tokens(text: &str) -> Option<Vec<Token>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("%{") {
            let end = after.find('}')?;
            let name = &after[..end];
            if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return None;
            }
            out.push(Token::Placeholder(name.to_owned()));
            rest = &after[end + 1..];
        } else {
            out.push(Token::Char(c));
            rest = &rest[c.len_utf8()..];
        }
    }
    Some(out)
}

/// The placeholder names of `tokens`, without repeats.
pub fn placeholders(tokens: &[Token]) -> BTreeSet<String> {
    tokens
        .iter()
        .filter_map(|t| match t {
            Token::Placeholder(n) => Some(n.clone()),
            Token::Char(_) => None,
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn splits_placeholders_and_literals() {
        let t = tokens("%{a}: 100% %{b_2}%").unwrap();
        assert_eq!(t[0], Token::Placeholder("a".into()));
        assert_eq!(t[t.len() - 2], Token::Placeholder("b_2".into()));
        assert_eq!(t[t.len() - 1], Token::Char('%'));
        assert_eq!(
            placeholders(&t).into_iter().collect::<Vec<_>>(),
            ["a", "b_2"]
        );
        assert_eq!(tokens("").unwrap(), []);
        assert_eq!(tokens("% {x}").unwrap().len(), 5);
        assert!(tokens("%{x").is_none());
        assert!(tokens("%{}").is_none());
        assert!(tokens("%{a b}").is_none());
    }
}

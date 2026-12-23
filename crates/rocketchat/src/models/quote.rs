//! The link a quote reply carries. Rocket.Chat writes a reply that quotes a
//! message as `[ ](https://server/channel/x?msg=<id>) the text`: a link with
//! a blank label, whose quote stands in the attachments. One-line texts
//! (previews, titles, notifications) leave it out, as Rocket.Chat's
//! `filterMarkdown` does by turning a link into its label. They decide by the
//! link alone: a last message is cut to plain text on arrival, and its
//! attachments keep no address.

use std::borrow::Cow;
use std::ops::Range;

use super::md::MAX_MD_SRC;

/// Whether `src` is the address of a message: `http` or `https`, with a
/// `msg` parameter that has a value in its query. A blank link to any other
/// address is no quote's and stays visible. An address longer than
/// [`MAX_MD_SRC`] (a tree has none) is not read.
pub(super) fn names_a_message(src: &str) -> bool {
    if src.len() > MAX_MD_SRC {
        return false;
    }
    let scheme = |s: &str| {
        src.get(..s.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(s))
    };
    if !scheme("https://") && !scheme("http://") {
        return false;
    }
    let page = src.split_once('#').map_or(src, |(page, _)| page);
    page.split_once('?').is_some_and(|(_, query)| {
        query
            .split('&')
            .any(|p| p.strip_prefix("msg=").is_some_and(|id| !id.is_empty()))
    })
}

/// `text`, the source of a message or a notification's line, without its
/// quote links `[ ](address of a message)` and without the white space
/// character after each (kept where it is all that parts two words or two
/// lines). A link right after a backtick is code and stays; other code is
/// not told from text here. Linear in `text`.
pub fn without_quote_links(text: &str) -> Cow<'_, str> {
    let mut out = String::new();
    let mut copied = 0;
    while let Some(link) = next_quote_link(text, copied) {
        out.push_str(&text[copied..link.start]);
        copied = link.end + space_to_drop(&out, &text[link.end..]);
    }
    if copied == 0 {
        return Cow::Borrowed(text);
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

/// The address in the first quote link of `text`: what is shown of a message
/// that is nothing else and came without its quote.
pub fn quote_link_address(text: &str) -> Option<&str> {
    let link = &text[next_quote_link(text, 0)?];
    link.split_once("](")?.1.strip_suffix(')')
}

/// The address in the first quote link of a `text` that is nothing but quote
/// links (a message forwarded without a comment), which
/// [`without_quote_links`] leaves blank.
pub fn lone_quote_address(text: &str) -> Option<&str> {
    let address = quote_link_address(text)?;
    without_quote_links(text)
        .trim()
        .is_empty()
        .then_some(address)
}

/// Where the first quote link of `text` from byte `at` on stands.
fn next_quote_link(text: &str, mut at: usize) -> Option<Range<usize>> {
    loop {
        let open = at + text[at..].find('[')?;
        // An image, or code.
        let other = text[..open].ends_with(['!', '`']);
        if let Some(len) = quote_link_len(&text[open..]).filter(|_| !other) {
            return Some(open..open + len);
        }
        at = open + 1;
    }
}

/// Bytes of the white space character at the start of `rest` that go with
/// the quote link left out between `out` and `rest` (0: none): a line break
/// only when the link began its line, another one only when `out` does not
/// end in a word.
pub(super) fn space_to_drop(out: &str, rest: &str) -> usize {
    let before = out.chars().next_back();
    match rest.chars().next() {
        Some('\n' | '\r') if before.is_none_or(|c| c == '\n') => {
            1 + usize::from(rest.starts_with("\r\n"))
        }
        Some('\n' | '\r') => 0,
        Some(c) if c.is_whitespace() && before.is_none_or(char::is_whitespace) => c.len_utf8(),
        _ => 0,
    }
}

/// Bytes of the quote link `s` starts with (at its `[`). The address is read
/// to the first white space or parenthesis, so no text is read twice for two
/// links.
fn quote_link_len(s: &str) -> Option<usize> {
    let src = s.strip_prefix('[')?.trim_start().strip_prefix("](")?;
    let end = src.find(|c: char| c.is_whitespace() || matches!(c, '(' | ')'))?;
    (src[end..].starts_with(')') && names_a_message(&src[..end]))
        .then(|| s.len() - src.len() + end + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const Q: &str = "https://chat.example.com/channel/x?msg=abc";

    #[test]
    fn the_address_of_a_message() {
        for src in [
            Q,
            "http://localhost:3000/group/x?msg=q1",
            "HTTPS://chat.example.com/direct/r?layout=embedded&msg=q#top",
        ] {
            assert!(names_a_message(src), "{src}");
        }
        for src in [
            "",
            "https://example.com/x",
            "https://example.com/msg=abc",
            "https://example.com/?a=b/msg=abc",
            "https://example.com/x?msg=",
            "https://example.com/x?xmsg=abc",
            "https://example.com/x#?msg=abc",
            "javascript:alert(1)?msg=abc",
            "é?msg=abc",
        ] {
            assert!(!names_a_message(src), "{src}");
        }
        let long = |n: usize| format!("{Q}{}", "a".repeat(n - Q.len()));
        assert!(names_a_message(&long(MAX_MD_SRC)));
        assert!(!names_a_message(&long(MAX_MD_SRC + 1)));
    }

    #[test]
    fn the_address_in_a_quote_link() {
        let text = format!("![ ]({Q}) [ ](https://example.com/x) [ ]({Q}&a=1) [ ]({Q})");
        assert_eq!(quote_link_address(&text), Some(&*format!("{Q}&a=1")));
        for text in ["", "plain", "[ ](https://example.com/x)"] {
            assert_eq!(quote_link_address(text), None, "{text}");
        }
    }

    #[test]
    fn the_address_of_a_text_of_quote_links_alone() {
        for text in [
            format!("[ ]({Q})"),
            format!(" [ ]({Q})\n[ ]({Q}&a=1)\n"),
            format!("[ ]({Q}) "),
        ] {
            assert_eq!(lone_quote_address(&text), Some(Q), "{text}");
        }
        for text in [
            String::new(),
            " ".to_owned(),
            "plain".to_owned(),
            format!("[ ]({Q}) agreed"),
            format!("`[ ]({Q})`"),
            "[ ](https://example.com/x)".to_owned(),
            format!("[ ]({Q}) [ ](https://example.com/x)"),
        ] {
            assert_eq!(lone_quote_address(&text), None, "{text}");
        }
    }

    #[test]
    fn quote_links_leave_the_source() {
        for (text, want) in [
            (format!("[ ]({Q}) the text"), "the text"),
            (format!("[ ]({Q})\nthe text"), "the text"),
            (format!("[ ]({Q})\r\nthe text"), "the text"),
            (format!("[]({Q}) [ ]({Q})\n[  ]({Q}) both"), "both"),
            (format!("bob: [ ]({Q}) the text"), "bob: the text"),
            (format!("one [ ]({Q}) two"), "one two"),
            (format!("one[ ]({Q}) two"), "one two"),
            (format!("[x [ ]({Q}) two"), "[x two"),
            (format!("[ ]({Q})"), ""),
            // A line that ends with the link stays a line.
            (format!("first [ ]({Q})\nsecond"), "first \nsecond"),
            (format!("first\n[ ]({Q})\nsecond"), "first\nsecond"),
        ] {
            assert_eq!(without_quote_links(&text), want, "{text}");
        }
        for text in [
            "plain".to_owned(),
            format!("[see]({Q}) it"),
            format!("![ ]({Q}) it"),
            format!("write `[ ]({Q})` to quote"),
            format!("[ ] ({Q}) it"),
            format!("[ ]({Q}"),
            "[ ](https://example.com/x) it".to_owned(),
            "[ ](https://example.com/msg=abc) it".to_owned(),
        ] {
            assert!(
                matches!(without_quote_links(&text), Cow::Borrowed(t) if t == text),
                "{text}"
            );
        }
    }
}

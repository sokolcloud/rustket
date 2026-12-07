//! Cuts of strings at their bounds. Each reads at most the bound plus one
//! character (a grapheme boundary is looked for backwards from there), so a
//! megabyte is never scanned to cut it to a few hundred characters. Every cut
//! result is within its bound, so cutting again changes nothing.

use unicode_segmentation::GraphemeCursor;

/// Appended to LABEL and PROSE cuts.
pub const ELLIPSIS: char = '…';

/// The largest char boundary of `s` at or below `at`.
pub fn floor_char_boundary(s: &str, at: usize) -> usize {
    if at >= s.len() {
        return s.len();
    }
    let mut i = at;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Byte index of the `n`th character of `s`, or `None` when `s` has at most
/// `n` characters. Reads at most `n + 1` characters.
pub fn char_index(s: &str, n: usize) -> Option<usize> {
    if s.len() <= n {
        return None;
    }
    s.char_indices().nth(n).map(|(i, _)| i)
}

/// The largest grapheme boundary of `s` at or below the char boundary `at`;
/// `at` itself when the cluster around it starts at 0 (one cluster longer
/// than the bound is cut inside, at a char boundary).
fn grapheme_floor(s: &str, at: usize) -> usize {
    if at == 0 || at >= s.len() {
        return at;
    }
    let mut c = GraphemeCursor::new(at, s.len(), true);
    match c.is_boundary(s, 0) {
        Ok(true) => at,
        Ok(false) => match c.prev_boundary(s, 0) {
            Ok(Some(b)) if b > 0 => b,
            _ => at,
        },
        Err(_) => at,
    }
}

/// Where a LABEL of at most `max_chars` characters is cut, `None` when it
/// fits: at a grapheme boundary, leaving room for [`ELLIPSIS`].
pub fn label_cut_chars(s: &str, max_chars: usize) -> Option<usize> {
    char_index(s, max_chars)?;
    let at = char_index(s, max_chars.saturating_sub(1)).unwrap_or(s.len());
    Some(grapheme_floor(s, at))
}

/// Where a LABEL of at most `max_bytes` bytes is cut, `None` when it fits:
/// at a grapheme boundary, leaving room for [`ELLIPSIS`].
pub fn label_cut_bytes(s: &str, max_bytes: usize) -> Option<usize> {
    if s.len() <= max_bytes {
        return None;
    }
    let at = floor_char_boundary(s, max_bytes.saturating_sub(ELLIPSIS.len_utf8()));
    Some(grapheme_floor(s, at))
}

/// Where a PROSE of at most `max_bytes` bytes is cut, `None` when it fits: at
/// a char boundary, leaving room for [`ELLIPSIS`].
pub fn prose_cut(s: &str, max_bytes: usize) -> Option<usize> {
    if s.len() <= max_bytes {
        return None;
    }
    Some(floor_char_boundary(
        s,
        max_bytes.saturating_sub(ELLIPSIS.len_utf8()),
    ))
}

/// Where a TEXT of at most `max_bytes` bytes is cut, `None` when it fits: at
/// a char boundary, nothing appended.
pub fn text_cut(s: &str, max_bytes: usize) -> Option<usize> {
    (s.len() > max_bytes).then(|| floor_char_boundary(s, max_bytes))
}

/// Where a string over `max_bytes` is shortened to its first `chars`
/// characters (message `t`), `None` when it fits.
pub fn chars_cut(s: &str, max_bytes: usize, chars: usize) -> Option<usize> {
    (s.len() > max_bytes).then(|| char_index(s, chars).unwrap_or(s.len()))
}

/// `s` cut at `at` (a char boundary), with `tail` appended, in place. The
/// buffer is shrunk: a megabyte cut to a few hundred bytes does not keep its
/// allocation.
pub fn cut_owned(s: &mut String, at: usize, tail: Option<char>) {
    s.truncate(at);
    if let Some(t) = tail {
        s.push(t);
    }
    s.shrink_to_fit();
}

/// A copy of `s` cut at `at` (a char boundary), with `tail` appended.
pub fn cut_copy(s: &str, at: usize, tail: Option<char>) -> String {
    let mut out = String::with_capacity(at + 4);
    out.push_str(&s[..at]);
    if let Some(t) = tail {
        out.push(t);
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn label(s: &str, max: usize) -> String {
        match label_cut_chars(s, max) {
            Some(at) => cut_copy(s, at, Some(ELLIPSIS)),
            None => s.to_owned(),
        }
    }

    #[test]
    fn label_cuts_at_a_grapheme_boundary() {
        assert_eq!(label("abc", 3), "abc");
        assert_eq!(label("abcd", 3), "ab…");
        // A family emoji (7 chars) is not split: the cut goes before it.
        let fam = "👨‍👩‍👧‍👦";
        assert_eq!(fam.chars().count(), 7);
        let s = format!("ab{fam}cd");
        assert_eq!(label(&s, 6), "ab…");
        assert_eq!(label(&s, 11), s);
        assert_eq!(label(&s, 10), format!("ab{fam}…"));
        // One base with 10,000 combining marks is cut inside the cluster.
        let heavy = format!("e{}", "\u{301}".repeat(10_000));
        let cut = label(&heavy, 300);
        assert_eq!(cut.chars().count(), 300);
        assert!(cut.ends_with(ELLIPSIS));
        // Within the bound after the cut: cutting again changes nothing.
        assert_eq!(label(&cut, 300), cut);
        let mixed = format!("x{heavy}");
        let cut = label(&mixed, 300);
        assert_eq!(cut, "x…");
        assert_eq!(label(&cut, 300), cut);
    }

    #[test]
    fn byte_cuts_stay_within_their_bound() {
        let s = "é".repeat(100); // 200 bytes
        assert_eq!(prose_cut(&s, 200), None);
        let at = prose_cut(&s, 199).unwrap();
        let c = cut_copy(&s, at, Some(ELLIPSIS));
        assert!(c.len() <= 199, "{}", c.len());
        assert_eq!(prose_cut(&c, 199), None);
        let at = text_cut(&s, 199).unwrap();
        assert_eq!(at, 198);
        let at = label_cut_bytes(&s, 101).unwrap();
        let c = cut_copy(&s, at, Some(ELLIPSIS));
        assert!(c.len() <= 101);
        assert_eq!(label_cut_bytes(&c, 101), None);
        assert_eq!(chars_cut("abcdef", 6, 2), None);
        assert_eq!(chars_cut("abcdefg", 6, 2), Some(2));
        let mut o = "x".repeat(1 << 20);
        cut_owned(&mut o, 3, Some(ELLIPSIS));
        assert_eq!(o, "xxx…");
        assert!(o.capacity() < 64);
    }
}

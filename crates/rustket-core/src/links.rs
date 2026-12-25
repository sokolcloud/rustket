//! What a link says and where it leads. The words of a link are the sender's;
//! when they read as another place than the one it opens, the host it opens is
//! named beside them. The desktop and the mobile facade decide it here.
//!
//! - [`hosts_to_name`]: the links of one paragraph, by its pieces.
//! - [`Link::shown_as`], [`named_host`]: a link with a label of its own (a
//!   card's title, a button).
//! - [`host_of`]: a link beside which the host always stands.
//!
//! A name with dots that stands alone (no scheme, `www.`, port or path) is
//! read as a host only when it ends in a top-level domain: one of the list in
//! `data/tlds.txt`, one that is used inside companies ([`INNER_DOMAINS`]), or
//! that of the account's own server ([`Home`]). A domain made after the list is
//! not known to this version. To renew the file take
//! `https://data.iana.org/TLD/tlds-alpha-by-domain.txt`, keep its first line
//! and write the names in lower case.

use std::cell::OnceCell;
use std::fmt;
use std::ops::Range;
use std::sync::{Arc, LazyLock};

use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};
use url::Url;

use crate::shown_text::{is_unseen, shown_label};
use rocketchat::ServerUrl;

/// The longest path that is compared for a link that only holds a part of it.
const MAX_PART: usize = 256;
/// The longest path that is compared at all: an address is never longer.
const MAX_PATH: usize = 8 * 1024;
/// The longest host that is compared; a real one has at most 253 letters.
const MAX_HOST: usize = 512;
/// A label longer than this many characters (about a line's worth, a line
/// break counts as half of it) has its host before it.
const LABEL_CHARS: usize = 120;
/// Most characters of a named host. Its end stays: that is the part that says
/// whose host it is.
const HOST_CHARS: usize = 100;
/// Most characters of a named address (host and path); the host stays whole.
const ADDRESS_CHARS: usize = 80;
/// The most parts of a word under spoilers that are read in every state
/// ([`Line::states`]).
const MAX_COVERED: usize = 4;

/// An address to open and what has to stand beside the words that open it.
/// It is written ([`fmt::Display`]) as its address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    address: Arc<str>,
    host: Option<Arc<str>>,
}

impl Link {
    /// The link to `address` shown as `label`. Whoever draws it draws
    /// [`Link::host`] too.
    pub fn shown_as(label: &str, address: impl Into<Arc<str>>, home: &Home) -> Self {
        let address = address.into();
        let host = named_host(label, &address, home).map(Arc::from);
        Self { address, host }
    }

    /// The link of a piece of text whose paragraph names the hosts of its
    /// links ([`hosts_to_name`]), or of a place that always shows the host
    /// ([`host_of`]).
    pub fn beside_its_host(address: impl Into<Arc<str>>) -> Self {
        Self {
            address: address.into(),
            host: None,
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    /// The host to name beside the label.
    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }
}

impl fmt::Display for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.address)
    }
}

/// The host `address` opens, to stand beside words that are not to be
/// trusted: in its ASCII form, in lower case, without `www.`, with a port
/// that is not the scheme's own; for `mailto:` the domain of a recipient, or
/// `mailto` when that is no host. `None` when nothing opens it.
pub fn host_of(address: &str) -> Option<String> {
    Some(Target::parse(address)?.name())
}

/// The host to name beside the link `address` shown as `label`: `None` when
/// the label reads as no place, or as the one the link opens.
pub fn named_host(label: &str, address: &str, home: &Home) -> Option<String> {
    let label = Piece {
        text: label,
        address: Some(address),
        spoiler: 0,
    };
    Some(hosts_to_name(&[label], home).pop()?.host)
}

/// The hosts of the account's own server: people write names below them that no
/// list of domains knows.
#[derive(Debug, Clone, Default)]
pub struct Home(Vec<String>);

impl Home {
    /// `site`: the server's `Site_Url`.
    pub fn new(server: &ServerUrl, site: Option<&str>) -> Self {
        let addresses = [Some(server.as_str()), site];
        let hosts = addresses.into_iter().flatten().filter_map(|a| {
            let url = Url::parse(a.trim()).ok()?;
            url.domain().map(|d| bare(d).to_owned())
        });
        Self(hosts.collect())
    }

    /// Whether the host `name` ends in the last `parts` names of one of them.
    fn ends(&self, name: &str, parts: usize) -> bool {
        let tail = |host: &str| -> Option<Vec<String>> {
            let names = host.trim_end_matches('.').rsplit('.').take(parts);
            let names: Vec<String> = names.map(str::to_ascii_lowercase).collect();
            (names.len() == parts).then_some(names)
        };
        let wanted = tail(name);
        wanted.is_some() && self.0.iter().any(|h| tail(h) == wanted)
    }
}

/// A part of a paragraph as it is drawn: its text and the address it opens.
#[derive(Debug, Clone, Copy)]
pub struct Piece<'a> {
    pub text: &'a str,
    pub address: Option<&'a str>,
    /// The innermost spoiler it lies under ([`Covers`]); 0: none.
    pub spoiler: usize,
}

/// Which spoiler each piece of a paragraph lies under, noted while the pieces
/// are made.
#[derive(Debug, Default)]
pub struct Covers {
    /// From which piece on, and the spoiler.
    from: Vec<(usize, usize)>,
}

impl Covers {
    /// The pieces from `piece` on lie under `spoiler` (0: none). Returns the
    /// one before, to go back to where this one ends.
    pub fn set(&mut self, piece: usize, spoiler: usize) -> usize {
        let before = self.from.last().map_or(0, |f| f.1);
        let kept = self.from.partition_point(|f| f.0 < piece);
        self.from.truncate(kept);
        self.from.push((piece, spoiler));
        before
    }

    /// The pieces from `piece` on were taken back.
    pub fn cut(&mut self, piece: usize) {
        let now = self.from.last().map_or(0, |f| f.1);
        self.set(piece, now);
    }

    /// The spoiler `piece` lies under.
    pub fn at(&self, piece: usize) -> usize {
        let next = self.from.partition_point(|f| f.0 <= piece);
        next.checked_sub(1).map_or(0, |i| self.from[i].1)
    }
}

/// The host to name beside one link of a paragraph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    /// The first and the last piece of the link's label.
    pub first: usize,
    pub last: usize,
    pub host: String,
    /// Whether it stands before the label: a long one would push it out of
    /// what is seen of the text.
    pub leads: bool,
}

impl Hint {
    /// Before which piece it stands.
    pub fn at(&self) -> usize {
        if self.leads {
            self.first
        } else {
            self.last + 1
        }
    }

    /// How it is written.
    pub fn text(&self) -> String {
        if self.leads {
            format!("({}) ", self.host)
        } else {
            format!(" ({})", self.host)
        }
    }
}

/// `label` with `host` beside it, in one text.
pub fn with_host(label: &str, host: &str) -> String {
    if leads(label) {
        format!("({host}) {label}")
    } else {
        format!("{label} ({host})")
    }
}

/// Whether the host of a link shown as `label` stands before it
/// ([`LABEL_CHARS`]).
pub fn leads(label: &str) -> bool {
    is_long([label])
}

fn is_long<'a>(label: impl IntoIterator<Item = &'a str>) -> bool {
    let chars = label.into_iter().flat_map(str::chars);
    let cost = chars.map(|c| if c == '\n' { LABEL_CHARS / 2 } else { 1 });
    let mut sum = 0;
    cost.into_iter().any(|c| {
        sum += c;
        sum > LABEL_CHARS
    })
}

/// The hosts to name in a paragraph. Pieces of one address next to each other
/// are one label. What stands together without a space is one word to the
/// reader, whatever it is made of: each link in it is held against what the
/// whole word says.
///
/// A spoiler nobody opened is a gap in its word. A link is held against its
/// word with the spoilers in every state, open or not, and what reads most
/// unlike its address counts. No label reaches into a spoiler or out of it, so
/// a host stands on the side of its link.
///
/// A host in brackets that people write themselves (`[docs](…) (a.example)`)
/// is text like any other and is not held against the link.
pub fn hosts_to_name(pieces: &[Piece<'_>], home: &Home) -> Vec<Hint> {
    let links = Label::all(pieces);
    if links.is_empty() {
        return Vec::new();
    }
    let (text, starts) = readable_pieces(pieces.iter().map(|p| p.text));
    let turned = text.chars().any(is_right_to_left);
    let line = Line::new(&text, pieces, &links, &starts, home);
    // Each target, and whether its label is the address itself.
    let targets = line.links.iter().map(|l| {
        let exact = is_repeated(&text[l.range.clone()], &readable(l.address));
        Some((Target::parse(l.address)?, exact))
    });
    let targets: Vec<Option<(Target, bool)>> = targets.collect();
    let mut reads = vec![Reads::Nothing; links.len()];
    let mut from = 0;
    let mut end = 0;
    for word in text.split_inclusive(char::is_whitespace) {
        let start = end;
        end += word.len();
        let word = start..start + word.trim_end().len();
        while line
            .links
            .get(from)
            .is_some_and(|l| l.range.end <= word.start)
        {
            from += 1;
        }
        let in_word = line.links[from..]
            .iter()
            .take_while(|l| l.range.start < word.end)
            .count();
        if in_word == 0 {
            continue;
        }
        let Some(states) = line.states(&word) else {
            // More states than are read: named wherever one could read as an
            // address.
            if text[word].contains(['.', ':', '@']) {
                reads[from..from + in_word].fill(Reads::Other);
            }
            continue;
        };
        for state in states {
            line.judge(state, from..from + in_word, &targets, turned, &mut reads);
        }
    }
    let named = line.links.iter().zip(&targets).zip(reads);
    named
        .zip(&links)
        .filter_map(|(((_, target), read), link)| {
            let (target, _) = target.as_ref()?;
            let host = match read {
                Reads::Nothing | Reads::Own => return None,
                Reads::OtherPath => target.with_path(),
                Reads::Turned | Reads::Other => target.name(),
            };
            Some(Hint {
                first: link.first,
                last: link.last,
                host,
                leads: is_long(pieces[link.first..=link.last].iter().map(|p| p.text)),
            })
        })
        .collect()
}

/// Whether `text` is `address`, once or several times side by side.
fn is_repeated(text: &str, address: &str) -> bool {
    let (len, one) = (text.len(), address.len());
    one > 0
        && len > 0
        && len % one == 0
        && text.as_bytes().chunks(one).all(|c| c == address.as_bytes())
}

/// Puts each of `hints` before the span it is given with (or at the end);
/// `hints` go from the last to the first.
pub fn stand_beside<T>(spans: &mut Vec<T>, mut hints: Vec<(usize, T)>) {
    if hints.is_empty() {
        return;
    }
    let mut out = Vec::with_capacity(spans.len() + hints.len());
    for (i, span) in spans.drain(..).enumerate() {
        while let Some((_, hint)) = hints.pop_if(|(at, _)| *at <= i) {
            out.push(hint);
        }
        out.push(span);
    }
    out.extend(hints.into_iter().rev().map(|(_, hint)| hint));
    *spans = out;
}

/// Whether `c` leaves something on the line: also a format character (`Cf`)
/// that is not `Default_Ignorable_Code_Point`, which [`is_unseen`] counts
/// among the unseen. Those are the `Prepended_Concatenation_Mark` ones, the
/// interlinear annotation signs and the Egyptian format controls.
fn is_drawn_sign(c: char) -> bool {
    !is_unseen(c)
        || matches!(c,
            '\u{0600}'..='\u{0605}' | '\u{06DD}' | '\u{070F}' | '\u{0890}' | '\u{0891}'
            | '\u{08E2}' | '\u{FFF9}'..='\u{FFFB}' | '\u{110BD}' | '\u{110CD}'
            | '\u{13430}'..='\u{1343F}')
}

fn has_scheme(text: &str) -> bool {
    ["http://", "https://"].iter().any(|s| {
        let start = text.as_bytes().get(..s.len());
        start.is_some_and(|t| t.eq_ignore_ascii_case(s.as_bytes()))
    })
}

/// The pieces of one link.
struct Label<'a> {
    address: &'a str,
    first: usize,
    last: usize,
}

impl<'a> Label<'a> {
    fn all(pieces: &[Piece<'a>]) -> Vec<Self> {
        let mut out: Vec<Self> = Vec::new();
        for (i, p) in pieces.iter().enumerate() {
            let Some(address) = p.address else {
                continue;
            };
            match out.last_mut() {
                Some(l)
                    if l.last + 1 == i
                        && pieces[l.last].spoiler == p.spoiler
                        && (std::ptr::eq(l.address, address) || l.address == address) =>
                {
                    l.last = i;
                }
                _ => out.push(Self {
                    address,
                    first: i,
                    last: i,
                }),
            }
        }
        out
    }
}

/// A link in the text of a [`Line`].
struct Linked<'a> {
    address: &'a str,
    range: Range<usize>,
    /// Whether the label before goes on in it: they part at a spoiler's edge.
    goes_on: bool,
}

/// A paragraph as it is read.
struct Line<'a> {
    text: &'a str,
    links: Vec<Linked<'a>>,
    /// Where a piece of a link begins with a scheme: an address starts anew.
    anew: Vec<usize>,
    /// Where each piece starts.
    starts: &'a [usize],
    /// Where a spoiler starts or ends, and which one (0: none) lies on what
    /// follows.
    covers: Vec<(usize, usize)>,
    home: &'a Home,
}

/// What reads as an address in a line.
struct Address<'a> {
    start: usize,
    end: usize,
    host: Range<usize>,
    port: Option<&'a str>,
    /// Text before an `@`: user info after a scheme, else a mail address.
    user: Option<Range<usize>>,
    scheme: bool,
    path: Range<usize>,
    /// Whether it says more than the host: a path of letters, a port.
    more: bool,
    /// The host as the browser reads it, and whether it is drawn so that it
    /// cannot be taken for another.
    ascii: Option<String>,
    plain: bool,
}

impl<'a> Line<'a> {
    fn new(
        text: &'a str,
        pieces: &[Piece<'a>],
        labels: &[Label<'a>],
        starts: &'a [usize],
        home: &'a Home,
    ) -> Self {
        let at = |piece: usize| starts.get(piece).copied().unwrap_or(text.len());
        let links = labels.iter().enumerate().map(|(i, l)| Linked {
            address: l.address,
            range: at(l.first)..at(l.last + 1),
            goes_on: i.checked_sub(1).is_some_and(|before| {
                let before = &labels[before];
                before.last + 1 == l.first && before.address == l.address
            }),
        });
        let mut anew = Vec::new();
        for (i, p) in pieces.iter().enumerate() {
            if p.address.is_some() && has_scheme(&text[at(i)..]) {
                anew.push(at(i));
            }
        }
        let mut covers: Vec<(usize, usize)> = Vec::new();
        for (i, p) in pieces.iter().enumerate() {
            // A piece with nothing to draw is no gap; one of narrow spaces is,
            // though it is read as nothing.
            let is_drawn = || at(i) < at(i + 1) || p.text.chars().any(is_drawn_sign);
            if covers.last().map_or(0, |c| c.1) != p.spoiler && is_drawn() {
                covers.push((at(i), p.spoiler));
            }
        }
        Self {
            text,
            links: links.collect(),
            anew,
            starts,
            covers,
            home,
        }
    }

    /// What `word` is to the reader with its spoilers in every state: the
    /// word, and each part of it between two that are covered. `None` when
    /// more than [`MAX_COVERED`] parts lie under spoilers.
    fn states(&self, word: &Range<usize>) -> Option<Vec<Range<usize>>> {
        let mut out = vec![word.clone()];
        let next = self.covers.partition_point(|c| c.0 <= word.start);
        let inside = self.covers[next..].iter().take_while(|c| c.0 < word.end);
        // Where each part starts, and its spoiler.
        let first = next.checked_sub(1).map_or(0, |i| self.covers[i].1);
        let mut parts = vec![(word.start, first)];
        let mut covered = usize::from(first != 0);
        for c in inside {
            covered += usize::from(c.1 != 0);
            if covered > MAX_COVERED {
                return None;
            }
            parts.push(*c);
        }
        let n = parts.len();
        let spoiler = |i: Option<usize>| i.and_then(|i| parts.get(i)).map(|p| p.1);
        for first in 0..n {
            let before = spoiler(first.checked_sub(1));
            for last in first..n {
                let after = spoiler(Some(last + 1));
                // The parts of one spoiler open together.
                let open = |s: usize| parts[first..=last].iter().any(|p| p.1 == s);
                let shut = |s: Option<usize>| s.is_none_or(|s| s != 0 && !open(s));
                if (first, last) == (0, n - 1) || !shut(before) || !shut(after) {
                    continue;
                }
                let start = parts[first].0;
                let end = parts.get(last + 1).map_or(word.end, |p| p.0);
                // A mark belongs to the letter before it, which is covered.
                let part = self.text[start..end].trim_start_matches(is_mark);
                out.push(end - part.len()..end);
            }
        }
        Some(out)
    }

    /// How each of `links` (all that `word` may hold a part of) reads in
    /// `word`; the strongest stays in `reads`.
    fn judge(
        &self,
        word: Range<usize>,
        links: Range<usize>,
        targets: &[Option<(Target, bool)>],
        turned: bool,
        reads: &mut [Reads],
    ) {
        let held = &self.links[links.clone()];
        let from = links.start + held.partition_point(|l| l.range.end <= word.start);
        let to = links.start + held.partition_point(|l| l.range.start < word.end);
        if from >= to {
            return;
        }
        let addresses = self.addresses(word);
        let mut first = 0;
        for i in from..to {
            let link = &self.links[i];
            let Some((target, exact)) = &targets[i] else {
                continue;
            };
            // One that ends where the link starts is a part of what the link
            // reads as, unless another starts there.
            while addresses.get(first).is_some_and(|a| {
                let next = addresses.get(first + 1);
                a.end < link.range.start
                    || (a.end == link.range.start && next.is_some_and(|n| n.start < link.range.end))
            }) {
                first += 1;
            }
            for a in &addresses[first..] {
                if a.start >= link.range.end {
                    break;
                }
                let r = self.reads(a, link, target, *exact, turned);
                reads[i] = reads[i].max(r);
            }
        }
    }

    /// The link the character at `at` belongs to.
    fn link_at(&self, at: usize) -> Option<&Linked<'a>> {
        let next = self.links.partition_point(|l| l.range.end <= at);
        self.links.get(next).filter(|l| l.range.start <= at)
    }

    /// Everything in `word` that reads as an address, in its order.
    fn addresses(&self, word: Range<usize>) -> Vec<Address<'a>> {
        let mut out = Vec::new();
        let find = |from: usize| {
            let found = self.text[from..word.end].find("://");
            found.map_or(word.end, |i| from + i)
        };
        let mut at = word.start;
        let mut sign = find(at);
        while at < word.end {
            if sign < at {
                sign = find(at);
            }
            let scheme = match sign == word.end {
                true => sign,
                false => self.scheme_start(at, sign),
            };
            let next = match self.bare(at..scheme, word.end, &mut out) {
                Some(next) => Some(next),
                None if sign == word.end => return out,
                None => self.full(scheme, sign + 3, word.end).map(|a| {
                    let next = a.end;
                    out.push(a);
                    next
                }),
            };
            at = next.unwrap_or(sign + 3);
        }
        out
    }

    /// Where the scheme before the `://` at `sign` begins.
    fn scheme_start(&self, from: usize, sign: usize) -> usize {
        let before = &self.text[from..sign];
        for s in ["https", "http"] {
            if let Some(start) = before.len().checked_sub(s.len())
                && before
                    .get(start..)
                    .is_some_and(|b| b.eq_ignore_ascii_case(s))
            {
                return from + start;
            }
        }
        let word = before.trim_end_matches(|c: char| c.is_ascii_alphanumeric());
        from + word.len()
    }

    /// How far an address goes on from `from`, which is in its path or right
    /// after its host: to the end of the word, or to where another address
    /// starts, or plain text in a script without spaces. `word`: the word's end.
    fn reach(&self, from: usize, end: usize, word: usize) -> usize {
        let anew = self.anew.partition_point(|a| *a <= from);
        // Its `://` may lie under a spoiler.
        let anew = self.anew.get(anew);
        let anew = anew.filter(|a| has_scheme(&self.text[**a..word.max(**a)]));
        let end = anew.map_or(end, |a| end.min(*a));
        let mut last = ' ';
        for (i, c) in self.text[from..end].char_indices() {
            let at = from + i;
            let parts = !is_letter(last)
                && "\",;|)<>«»“”„".contains(last)
                && !matches!(c, ',' | ';' | '|' | ')')
                && self.starts_address(at, end, word);
            let foreign = is_unspaced(c) && last.is_ascii_alphanumeric();
            if parts || (foreign && self.link_at(at).is_none()) {
                return at;
            }
            last = c;
        }
        end
    }

    /// Whether a host, a mail address or a scheme stands at `at`, before `end`
    /// in a word up to `word`.
    fn starts_address(&self, at: usize, end: usize, word: usize) -> bool {
        let rest = &self.text[at..end];
        if has_scheme(rest) {
            return true;
        }
        let token = token(rest);
        let start = token.rfind('@').map_or(0, |i| i + 1);
        let host = token[start..].split(':').next().unwrap_or_default();
        let host = host.trim_end_matches(|c: char| !is_letter(c));
        self.is_host(&(at + start..at + start + host.len()), word)
    }

    /// Whether the name at `r`, in a word up to `end`, reads as a host without
    /// a scheme.
    fn is_host(&self, r: &Range<usize>, end: usize) -> bool {
        let name = &self.text[r.clone()];
        if self.is_known(name) {
            return true;
        }
        let after = &self.text[r.end..end];
        is_host(name)
            && (after.starts_with('/')
                || port_after(after).is_some()
                || name
                    .get(..4)
                    .is_some_and(|w| w.eq_ignore_ascii_case("www.")))
    }

    /// Whether `name` alone reads as a host: by its last part.
    fn is_known(&self, name: &str) -> bool {
        (is_host(name) && (is_domain(name) || self.home.ends(name, 1))) || self.home.ends(name, 2)
    }

    /// The address whose `://` ends at `from`.
    fn full(&self, start: usize, from: usize, end: usize) -> Option<Address<'a>> {
        let slashes =
            self.text[from..end].len() - self.text[from..end].trim_start_matches('/').len();
        let from = from + slashes;
        let path = self.text[from..end].find(['/', '?', '#']);
        let before = path.map_or(end, |i| from + i);
        let path = self.reach(from, before, end);
        let has_path = path == before && path < end;
        let authority = &self.text[from..path];
        let (user, host) = match authority.rfind('@') {
            Some(i) => (Some(from..from + i), from + i + 1),
            None => (None, from),
        };
        let text = &self.text[host..path];
        let len = match text.strip_prefix('[').and_then(|t| t.find(']')) {
            Some(i) => i + 2,
            None => {
                let odd = |c: char| !is_letter(c) && !"-_.%".contains(c);
                text.find(odd).unwrap_or(text.len())
            }
        };
        let name = text[..len].trim_end_matches(['.', '-', '_', '%']);
        if user.is_none() && !name.contains(is_letter) {
            return None;
        }
        let mut host = host..host + name.len();
        let end = match has_path {
            true => self.reach(path, end, end),
            false => path,
        };
        if !has_path && let Some(link) = self.link_at(host.start) {
            // A sentence that goes on right after the link.
            let ends = link.range.end;
            if ends < host.end
                && self.link_at(ends).is_none()
                && !is_likely(&self.text[host.clone()])
            {
                host.end = ends;
            }
        }
        let port = port_after(&self.text[host.end..end]);
        Some(self.address(start, host, port, user, true, path..end))
    }

    /// Adds the addresses without a scheme in the first word of `range` that
    /// holds one: a host with or without a path, a mail address. Where to go
    /// on behind it. Only what ends as a host does is one, so that numbers,
    /// versions, abbreviations and most file names are none ([`is_host`]).
    fn bare(&self, range: Range<usize>, end: usize, out: &mut Vec<Address<'a>>) -> Option<usize> {
        let mut at = range.start;
        while at < range.end {
            let rest = &self.text[at..range.end];
            at += rest.find(is_letter)?;
            let token = token(&self.text[at..range.end]);
            let start = at;
            at += token.len();
            let name = token.trim_end_matches(|c: char| !is_letter(c));
            if let Some((user, domain)) = name.rsplit_once('@') {
                let domain = domain.split(':').next().unwrap_or(domain);
                let host = start + user.len() + 1;
                let host = host..host + domain.len();
                if self.is_host(&host, end) && self.counts(&host, end) {
                    let user = match user.rfind(':') {
                        Some(i) => start + i + 1,
                        None => {
                            // `o'brien@…`
                            let part = |c: char| is_letter(c) || "'-_.+".contains(c);
                            let before = &self.text[range.start..start];
                            range.start + before.trim_end_matches(part).len()
                        }
                    }..host.start - 1;
                    let port = port_after(&self.text[host.end..range.end]);
                    let path = self.path_after(host.end, end);
                    let a = self.address(user.start, host, port, Some(user), false, path);
                    let next = a.end;
                    out.push(a);
                    return Some(next);
                }
                continue;
            }
            let mut last = None;
            for run in runs(name) {
                let run = start + run.start..start + run.end;
                for host in self.hosts_in(run, end) {
                    if last.is_some_and(|last| host.start < last) {
                        // In the path of the one before.
                        continue;
                    }
                    let port = port_after(&self.text[host.end..range.end]);
                    let after = host.end + port.map_or(0, |p| p.len() + 1);
                    let path = self.path_after(after, end);
                    let a = self.address(host.start, host, port, None, false, path);
                    last = Some(a.end);
                    out.push(a);
                }
            }
            if let Some(last) = last {
                return Some(at.max(last));
            }
        }
        None
    }

    /// The hosts in the name `run`: all of it, or the parts that are one
    /// themselves: what a link holds, what is plain between two, and in these
    /// what is drawn in a style of its own.
    fn hosts_in(&self, run: Range<usize>, end: usize) -> Vec<Range<usize>> {
        let trim = |r: Range<usize>| {
            let text = &self.text[r.clone()];
            let from = text.len() - text.trim_start_matches(|c: char| !is_letter(c)).len();
            let to = text.trim_end_matches(|c: char| !is_letter(c)).len();
            r.start + from.min(to)..r.start + to
        };
        if self.is_host(&run, end) && self.counts(&run, end) {
            return vec![run];
        }
        let mut out = Vec::new();
        let mut at = run.start;
        let mut link = self.links.partition_point(|l| l.range.end <= run.start);
        let mut piece = self.starts.partition_point(|s| *s <= run.start);
        while at < run.end {
            let part = match self.links.get(link) {
                Some(l) if l.range.start <= at => {
                    link += 1;
                    let mut to = l.range.end;
                    while let Some(l) = self.links.get(link)
                        && l.goes_on
                        && l.range.start < run.end
                    {
                        to = l.range.end;
                        link += 1;
                    }
                    at..to.min(run.end).max(at)
                }
                Some(l) if l.range.start < run.end => at..l.range.start,
                _ => at..run.end,
            };
            let whole = trim(part.clone());
            let is_host = whole != run && self.is_host(&whole, end);
            if is_host {
                out.push(whole);
            }
            while at < part.end {
                let next = self
                    .starts
                    .get(piece)
                    .map_or(part.end, |s| part.end.min(*s));
                piece += usize::from(next < part.end);
                let styled = trim(at..next);
                at = next;
                if !is_host && styled != run && self.is_host(&styled, end) {
                    out.push(styled);
                }
            }
            piece += self.starts[piece..]
                .iter()
                .take_while(|s| **s <= at)
                .count();
        }
        out
    }

    /// Whether the host at `host` is read as one although plain text is a
    /// part of it: `Done.[here](…)` is not.
    fn counts(&self, host: &Range<usize>, end: usize) -> bool {
        let text = &self.text[host.clone()];
        if is_likely(text) || self.home.ends(text, 2) || self.text[host.end..end].starts_with('/') {
            return true;
        }
        let mut plain = String::new();
        let mut linked = false;
        for (i, c) in text.char_indices() {
            match self.link_at(host.start + i) {
                Some(_) => linked = true,
                None => plain.push(c),
            }
        }
        !linked || !plain.contains(is_letter) || (self.is_known(&plain) && is_likely(&plain))
    }

    /// What follows a host at `at` without a space.
    fn path_after(&self, at: usize, end: usize) -> Range<usize> {
        match self.text[at..end].chars().next() {
            Some('/' | '?' | '#') => at..self.reach(at, end, end),
            Some(c) if !is_letter(c) && !".:-_%+".contains(c) => at..self.reach(at, end, end),
            _ => at..at,
        }
    }

    fn address(
        &self,
        start: usize,
        host: Range<usize>,
        port: Option<&'a str>,
        user: Option<Range<usize>>,
        scheme: bool,
        path: Range<usize>,
    ) -> Address<'a> {
        let name = self.text[host.clone()].trim_end_matches(is_note);
        let short = name.len() <= MAX_HOST;
        let tail = &self.text[path.clone()];
        let more = tail.starts_with(['/', '?', '#']) && tail.contains(is_letter);
        Address {
            more: more || port.is_some(),
            start,
            end: path.end.max(host.end),
            port,
            user,
            scheme,
            path,
            ascii: short.then(|| ascii_host(name)).flatten(),
            plain: short && is_plain(name),
            host,
        }
    }

    /// How `a` reads to who opens `link`, which holds a part of it. `exact`:
    /// the label is the address itself. `turned`: letters of the line are
    /// written from right to left.
    fn reads(
        &self,
        a: &Address<'_>,
        link: &Linked<'_>,
        target: &Target,
        exact: bool,
        turned: bool,
    ) -> Reads {
        let own = &link.range;
        if exact && a.start > own.start && a.end <= own.end {
            // Another address inside the address.
            return Reads::Nothing;
        }
        if a.user.is_some() && a.scheme {
            // User info reads as the host it is not.
            return Reads::Other;
        }
        if let Some(user) = &a.user {
            let address = &self.text[user.start..a.host.end];
            if address.len() > MAX_HOST {
                return Reads::Other;
            }
            return match target.mail(address) {
                Reads::Own if turned => Reads::Turned,
                r => r,
            };
        }
        let mut same = target.is_host(a.ascii.as_deref()) && a.plain;
        if !same && own.start > a.host.start && own.start < a.host.end {
            // `Done.[a.example](…)`: more names before the right host.
            let held = &self.text[own.start..a.host.end];
            let before = &self.text[a.host.start..own.start];
            same = before.ends_with('.')
                && held.len() <= MAX_HOST
                && target.is_host(ascii_host(held).as_deref())
                && is_plain(held);
        }
        if !same || !target.is_port(a.port) {
            return Reads::Other;
        }
        let path = self.text[a.path.clone()].starts_with(['/', '?', '#']);
        if path && !exact && own.end > a.path.start && !self.is_path(a, own, target) {
            return Reads::OtherPath;
        }
        if (turned && a.more) || self.text[own.clone()].contains(is_right_to_left) {
            // Right-to-left letters turn the order of an address.
            return Reads::Turned;
        }
        Reads::Own
    }

    /// Whether the path `a` shows up to the end of the link is the one that
    /// opens, or its beginning.
    fn is_path(&self, a: &Address<'_>, own: &Range<usize>, target: &Target) -> bool {
        let most = if own.start > a.path.start {
            MAX_PART
        } else {
            MAX_PATH
        };
        let end = own.end.min(a.path.end);
        if end - a.path.start > most {
            return false;
        }
        let after = &self.text[end..a.path.end];
        // What a link says itself, or what it says with the text after it.
        target.has_path(&self.text[a.path.start..end])
            || (!after.is_empty()
                && a.path.end - a.path.start <= MAX_PATH
                && target.has_path(&self.text[a.path.clone()]))
    }
}

/// The letters and the signs of a host or a mail address `text` starts with.
fn token(text: &str) -> &str {
    let end = text.find(|c: char| !is_letter(c) && !"-_.:@%+".contains(c));
    &text[..end.unwrap_or(text.len())]
}

/// The number after `:` at the start of `text`.
fn port_after(text: &str) -> Option<&str> {
    let text = text.strip_prefix(':')?;
    let end = text.find(|c: char| !c.is_ascii_digit());
    let port = &text[..end.unwrap_or(text.len())];
    (!port.is_empty()).then_some(port)
}

/// What an address opens.
struct Target {
    url: Url,
    /// The path and the query as they are compared with a label's.
    path: OnceCell<String>,
    /// `mailto:` only: every recipient, in lower case.
    recipients: Vec<String>,
}

impl Target {
    fn parse(address: &str) -> Option<Self> {
        let url = Url::parse(address).ok()?;
        let mut recipients = Vec::new();
        if url.scheme() == "mailto" {
            let mut add = |list: &str| {
                let list = list.split(',').map(str::trim).filter(|r| !r.is_empty());
                recipients.extend(list.map(str::to_lowercase));
            };
            add(&decoded(url.path()));
            for (k, v) in url.query_pairs() {
                if ["to", "cc", "bcc"]
                    .iter()
                    .any(|n| k.eq_ignore_ascii_case(n))
                {
                    add(&v);
                }
            }
        } else {
            url.host_str().filter(|h| !h.is_empty())?;
        }
        Some(Self {
            url,
            path: OnceCell::new(),
            recipients,
        })
    }

    /// The host as the browser reads it. `mailto:`: that of the first
    /// recipient, or of the first at another host than this one.
    fn host(&self) -> Option<String> {
        if let Some(h) = self.url.host_str() {
            return Some(bare(h).to_owned());
        }
        let mut hosts = self.recipients.iter().map(|r| mail_host(r));
        let first = hosts.next()?;
        hosts.find(|h| *h != first).unwrap_or(first)
    }

    fn name(&self) -> String {
        let Some(host) = self.host() else {
            return "mailto".to_owned();
        };
        let host = match self.url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host,
        };
        let n = host.chars().count();
        if n <= HOST_CHARS {
            return host;
        }
        let end = host.chars().skip(n + 1 - HOST_CHARS);
        std::iter::once('…').chain(end).collect()
    }

    /// The host with the path: beside a label that names the right host.
    fn with_path(&self) -> String {
        let name = self.name();
        let most = ADDRESS_CHARS.max(name.chars().count());
        let mut full = name + &path_of(&self.url);
        if let Some(page) = self.url.fragment() {
            full = format!("{full}#{page}");
        }
        match full.char_indices().nth(most) {
            Some((cut, _)) => format!("{}…", &full[..cut]),
            None => full,
        }
    }

    /// How a mail address of a label reads.
    fn mail(&self, address: &str) -> Reads {
        match self.recipients.as_slice() {
            [one] if *one == address.to_lowercase() => Reads::Own,
            _ => Reads::Other,
        }
    }

    /// Whether the host `ascii` of a label is the one that opens.
    fn is_host(&self, ascii: Option<&str>) -> bool {
        ascii.is_some_and(|h| self.host().as_deref() == Some(bare(h)))
    }

    /// Whether a label with `port` names the one that opens: without a port
    /// it reads as the scheme's own.
    fn is_port(&self, port: Option<&str>) -> bool {
        match port {
            Some(p) => p.parse().ok() == self.url.port_or_known_default(),
            None => self.url.port().is_none(),
        }
    }

    /// Whether `path` (with its query) of a label is the path that opens, the
    /// first segments of it, or a form of it that an ellipsis shortens.
    fn has_path(&self, path: &str) -> bool {
        if self.url.scheme() == "mailto" {
            return true;
        }
        let compared = |path: &str| readable(&decoded(path));
        let real = self.path.get_or_init(|| compared(&path_of(&self.url)));
        let (path, page) = match path.split_once('#') {
            Some((path, page)) => (path, Some(page)),
            None => (path, None),
        };
        if let (Some(page), Some(real)) = (page, self.url.fragment())
            && !begins(&compared(real), &compared(page))
        {
            return false;
        }
        // As the browser reads it: `/a/../b` is `/b`.
        let read = Url::parse(&format!("https://h{path}"));
        read.is_ok_and(|url| begins(real, &compared(&path_of(&url))))
            || begins(real, &compared(path))
    }
}

/// Whether `path` is the beginning of `real` by whole segments, as it is or
/// without what closes a sentence.
fn begins(real: &str, path: &str) -> bool {
    let is_start = |path: &str| {
        let path = path.trim_end_matches('/');
        real.strip_prefix(path).is_some_and(|rest| {
            path.is_empty()
                || rest.is_empty()
                || rest.starts_with(['/', '?', '#'])
                || (path.contains('?') && rest.starts_with('&'))
        })
    };
    let closed = path.trim_end_matches(|c| c != '.' && is_closing(c));
    let short = closed.replace("...", "…");
    if short.contains('…') {
        return is_shortened(real, &short);
    }
    is_start(path) || is_start(path.trim_end_matches(is_closing))
}

/// Whether `short` is `real` with `…` for what is left out: what stands
/// before the first is the beginning, what stands after the last the end.
fn is_shortened(real: &str, short: &str) -> bool {
    let mut parts = short.split('…');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = real.strip_prefix(first) else {
        return false;
    };
    let last = parts.next_back().unwrap_or_default();
    for part in parts {
        let Some(at) = rest.find(part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    let page = rest.split('?').next().unwrap_or(rest);
    rest.ends_with(last) || page.ends_with(last)
}

fn path_of(url: &Url) -> String {
    match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    }
}

/// How a word of a label reads; the last of these counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reads {
    /// As no place.
    Nothing,
    /// As the place the link opens.
    Own,
    /// As that place, among right-to-left letters.
    Turned,
    /// As another page of the same host.
    OtherPath,
    /// As another host.
    Other,
}

/// Letters of scripts that are written without spaces.
fn is_unspaced(c: char) -> bool {
    matches!(c, '\u{0E00}'..='\u{0EFF}' | '\u{1000}'..='\u{109F}' | '\u{1780}'..='\u{17FF}'
        | '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}'
        | '\u{20000}'..='\u{3FFFF}')
}

/// The names in `text`, parted by `:` and where a script that is written
/// without spaces touches a Latin letter or a digit: `看github.com` holds a
/// host.
fn runs(text: &str) -> impl Iterator<Item = Range<usize>> {
    let mut at = 0;
    std::iter::from_fn(move || {
        while text[at..].starts_with(|c: char| !is_letter(c)) {
            at += text[at..].chars().next().map_or(1, char::len_utf8);
        }
        if at >= text.len() {
            return None;
        }
        let start = at;
        let mut last = None;
        let cut = text[start..].char_indices().find(|(_, c)| {
            let before = last.replace(*c);
            *c == ':'
                || before.is_some_and(|b: char| {
                    (is_unspaced(b) && c.is_ascii_alphanumeric())
                        || (b.is_ascii_alphanumeric() && is_unspaced(*c))
                })
        });
        at = cut.map_or(text.len(), |(i, _)| start + i);
        let len = text[start..at]
            .trim_end_matches(|c: char| !is_letter(c))
            .len();
        Some(start..start + len)
    })
}

/// Generic top-level domains that are no words of a sentence.
const DOMAINS: &[&str] = &[
    "app", "bank", "biz", "blog", "cloud", "club", "com", "dev", "edu", "gov", "icu", "info",
    "int", "mil", "mobi", "net", "online", "org", "site", "tech", "vip", "xyz", "укр", "рф",
];

/// Whether a host ends as most do: a country's two letters or one of
/// [`DOMAINS`]. A word of two letters with a capital starts a sentence.
fn is_likely(host: &str) -> bool {
    let last = last_name(host);
    if last.len() == 2 && last.is_ascii() {
        let b = last.as_bytes();
        return b.iter().all(u8::is_ascii_alphabetic)
            && !(b[0].is_ascii_uppercase() && b[1].is_ascii_lowercase());
    }
    DOMAINS.contains(&last.to_lowercase().as_str())
}

/// Endings of file names that are no top-level domain: a name that ends so
/// is no host. `md`, `rs`, `py`, `sh`, `zip` and others are both, so they
/// are not here.
const FILE_ENDINGS: &[&str] = &[
    "aab",
    "apk",
    "appimage",
    "avi",
    "bak",
    "bash",
    "bat",
    "bin",
    "bmp",
    "cfg",
    "class",
    "conf",
    "cpp",
    "crt",
    "cs",
    "css",
    "csv",
    "dart",
    "deb",
    "diff",
    "dll",
    "dmg",
    "doc",
    "docx",
    "eml",
    "eps",
    "epub",
    "exe",
    "flac",
    "gif",
    "go",
    "gradle",
    "gz",
    "heic",
    "hpp",
    "htm",
    "html",
    "ico",
    "ics",
    "img",
    "ini",
    "ipa",
    "ipynb",
    "iso",
    "jar",
    "java",
    "jpeg",
    "jpg",
    "js",
    "json",
    "jsonl",
    "jsx",
    "key",
    "kt",
    "kts",
    "less",
    "lock",
    "log",
    "lua",
    "mjs",
    "mkv",
    "msi",
    "odp",
    "ods",
    "odt",
    "ogg",
    "opus",
    "otf",
    "parquet",
    "patch",
    "pdf",
    "pem",
    "php",
    "pkg",
    "plist",
    "png",
    "ppt",
    "pptx",
    "properties",
    "proto",
    "psd",
    "rar",
    "rb",
    "rpm",
    "rtf",
    "sass",
    "scala",
    "scss",
    "service",
    "sql",
    "sqlite",
    "svg",
    "swift",
    "tar",
    "tgz",
    "tif",
    "tiff",
    "tmp",
    "toml",
    "ts",
    "tsv",
    "tsx",
    "ttf",
    "txt",
    "vue",
    "wasm",
    "wav",
    "webm",
    "webp",
    "woff",
    "xls",
    "xlsm",
    "xlsx",
    "xml",
    "xz",
    "yaml",
    "yml",
];

/// Top-level domains that are in no list: reserved names and those people use
/// inside a company.
const INNER_DOMAINS: &[&str] = &[
    "corp",
    "example",
    "home",
    "internal",
    "intranet",
    "invalid",
    "lan",
    "local",
    "localdomain",
    "localhost",
    "onion",
    "private",
    "test",
];

/// IANA's top-level domains, in their ASCII form.
static DOMAIN_LIST: LazyLock<Vec<&str>> = LazyLock::new(|| {
    let lines = include_str!("../data/tlds.txt").lines();
    lines.filter(|l| !l.starts_with('#')).collect()
});

/// The last name of a host without what stands behind it: `example.com-login`
/// still begins as a host.
fn last_name(host: &str) -> &str {
    let last = host.trim_end_matches('.').rsplit('.').next();
    let last = last.unwrap_or_default();
    let last = match last.split_once(['-', '_', '%', '+']) {
        Some((first, _)) if !first.eq_ignore_ascii_case("xn") => first,
        _ => last,
    };
    last.trim_end_matches(is_note)
}

/// The raised or circled number of a note behind a word: `example.com²`.
fn is_note(c: char) -> bool {
    matches!(c, 'ª' | 'º') || (c.is_numeric() && !c.is_ascii() && !c.is_alphabetic())
}

/// Whether `host` ends in a top-level domain, or in what is drawn like one, or
/// is an IPv4 address.
fn is_domain(host: &str) -> bool {
    let last = last_name(host);
    // A name has at most 63 letters.
    if last.len() > 256 {
        return false;
    }
    let listed = |name: String| {
        let name = name.as_str();
        INNER_DOMAINS.binary_search(&name).is_ok() || DOMAIN_LIST.binary_search(&name).is_ok()
    };
    ascii_host(last).is_some_and(listed)
        || host.parse::<std::net::Ipv4Addr>().is_ok()
        || (!last.is_ascii()
            && (is_mixed(last) || (in_latin(last).is_some_and(listed) && !is_sentence(host, last))))
}

/// Whether the letters of `name` are of more than one script.
fn is_mixed(name: &str) -> bool {
    let mut scripts = name.chars().filter_map(script);
    let first = scripts.next();
    scripts.any(|s| Some(s) != first)
}

/// A number for the script of a letter, as far as [`is_mixed`] needs it: one
/// for all that look like no other.
fn script(c: char) -> Option<u8> {
    Some(match c {
        c if !c.is_alphabetic() => return None,
        'ª' | 'º' | 'µ' | '\u{02B0}'..='\u{02FF}' => return None,
        '\0'..='\u{02AF}'
        | '\u{1D00}'..='\u{1DBF}'
        | '\u{1E00}'..='\u{1EFF}'
        | '\u{2C60}'..='\u{2C7F}'
        | '\u{A720}'..='\u{A7FF}'
        | '\u{AB30}'..='\u{AB6F}' => 0,
        '\u{0370}'..='\u{03FF}' | '\u{1F00}'..='\u{1FFF}' => 1,
        '\u{0400}'..='\u{052F}'
        | '\u{1C80}'..='\u{1C8F}'
        | '\u{2DE0}'..='\u{2DFF}'
        | '\u{A640}'..='\u{A69F}' => 2,
        '\u{0530}'..='\u{058F}' => 3,
        '\u{13A0}'..='\u{13FF}' | '\u{AB70}'..='\u{ABBF}' => 4,
        '\u{A4D0}'..='\u{A4FF}' => 5,
        '\u{2C80}'..='\u{2CFF}' => 6,
        _ => 7,
    })
}

/// `name` in the Latin letters it is drawn like; `None` when one of its
/// letters is like none.
fn in_latin(name: &str) -> Option<String> {
    let latin = |c: char| {
        if c.is_ascii() {
            return Some(c.to_ascii_lowercase());
        }
        let like = LATIN.iter().find(|(_, like)| like.contains(c));
        like.map(|(latin, _)| *latin)
    };
    name.chars().map(latin).collect()
}

/// Whether `last`, the end of `host`, is the first word of a sentence that
/// goes on without a space (`Готово.Со`): a capital and small letters behind a
/// word that is not drawn like a Latin one.
fn is_sentence(host: &str, last: &str) -> bool {
    let mut letters = last.chars();
    let word = letters.next().is_some_and(char::is_uppercase) && letters.all(char::is_lowercase);
    let before = host.trim_end_matches('.').rsplit('.').nth(1);
    word && before.is_some_and(|b| in_latin(b).is_none())
}

/// Letters that are drawn like a Latin one, or like it with a small mark.
const LATIN: &[(char, &str)] = &[
    ('a', "ǍǎǞǟǠǡǺǻȀȁȂȃȦȧḀḁẠạẢảẤấẦầẨẩẪẫẬậẮắẰằẲẳẴẵẶặᴀɑАΑᎪꓮаα"),
    ('b', "ḂḃḄḅḆḇʙɓƅВΒᏴꓐь"),
    ('c', "ḈḉᴄƈɕСϹᏟꓚсϲ"),
    ('d', "ḊḋḌḍḎḏḐḑḒḓᴅɖɗᎠꓓԀԁ"),
    ('e', "ȄȅȆȇȨȩḔḕḖḗḘḙḚḛḜḝẸẹẺẻẼẽẾếỀềỂểỄễỆệᴇɛǝəЕΕᎬꓰеҽєε"),
    ('f', "Ḟḟꜰƒꓝ"),
    ('g', "ǦǧǴǵḠḡɢɡɠԌᏀꓖԍ"),
    ('h', "ȞȟḢḣḤḥḦḧḨḩḪḫẖʜɦɧНΗᎻꓧһ"),
    ('i', "ǏǐȈȉȊȋḬḭḮḯỈỉỊịɪɩɨІΙꓲЇіїι"),
    ('j', "ǰᴊʝЈᎫꓙјϳ"),
    ('k', "ǨǩḰḱḲḳḴḵᴋƙКΚᏦꓗκ"),
    ('l', "ḶḷḸḹḺḻḼḽʟɭɫƚᏞꓡӀӏ"),
    ('m', "ḾḿṀṁṂṃᴍɱМΜᎷꓟ"),
    ('n', "ǸǹṄṅṆṇṈṉṊṋɴɲɳƞΝꓠη"),
    (
        'o',
        "ƠơǑǒǪǫǬǭȌȍȎȏȪȫȬȭȮȯȰȱṌṍṎṏṐṑṒṓỌọỎỏỐốỒồỔổỖỗỘộỚớỜờỞởỠỡỢợᴏɵОΟᎾꓳօՕоο",
    ),
    ('p', "ṔṕṖṗᴘƥРΡᏢꓑрρ"),
    ('q', "ɋʠԚԛ"),
    ('r', "ȐȑȒȓṘṙṚṛṜṝṞṟʀɾɽɼᎡꓣᏒ"),
    ('s', "ȘșṠṡṢṣṤṥṦṧṨṩꜱʂЅᏚꓢѕ"),
    ('t', "ȚțṪṫṬṭṮṯṰṱẗᴛƭʈŧТΤᎢꓔτ"),
    ('u', "ƯưǓǔǕǖǗǘǙǚǛǜȔȕȖȗṲṳṴṵṶṷṸṹṺṻỤụỦủỨứỪừỬửỮữỰựᴜʉꓴսυ"),
    ('v', "ṼṽṾṿᴠʋᏙꓦѴѵν"),
    ('w', "ẀẁẂẃẄẅẆẇẈẉẘᴡԜᎳꓪԝω"),
    ('x', "ẊẋẌẍХΧꓫхχ"),
    ('y', "ȲȳẎẏẙỲỳỴỵỶỷỸỹʏƴУΥᎽꓬҮуγ"),
    ('z', "ẐẑẒẓẔẕᴢʐʑƶΖᏃꓜ"),
];

/// Whether `text` could be a host: names with dots of which the last is
/// neither a number nor the ending of a file, or an IPv4 address.
fn is_host(text: &str) -> bool {
    let text = text.trim_end_matches('.');
    let Some((names, _)) = text.rsplit_once('.') else {
        return false;
    };
    if names.split('.').any(str::is_empty) {
        return false;
    }
    if text.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    let lower = last_name(text).to_ascii_lowercase();
    lower.starts_with("xn--")
        || (lower.chars().nth(1).is_some()
            && !lower.contains(|c: char| c.is_numeric() && !c.is_alphabetic())
            && FILE_ENDINGS.binary_search(&lower.as_str()).is_err())
}

/// `host` as the browser reads it; `None` when it is none.
fn ascii_host(host: &str) -> Option<String> {
    let simple = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
    let lower = host.to_ascii_lowercase();
    // A name that ends in a number is read as an address.
    let named = lower.ends_with(|c: char| c.is_ascii_alphabetic());
    if named && lower.bytes().all(simple) && !lower.contains("xn--") {
        return Some(lower);
    }
    let url = Url::parse(&format!("https://{host}/")).ok()?;
    url.host_str().map(str::to_owned)
}

/// A host to compare and to name: without `www.` and the root's dot.
fn bare(host: &str) -> &str {
    let host = host.trim_end_matches('.');
    host.strip_prefix("www.").unwrap_or(host)
}

/// The host of a mail address; `None` when its domain is not one host.
fn mail_host(address: &str) -> Option<String> {
    let domain = address.rsplit_once('@')?.1;
    let odd = |c: char| c.is_whitespace() || matches!(c, '/' | '\\' | '?' | '#' | ':' | '@');
    if domain.is_empty() || domain.contains(odd) {
        return None;
    }
    Some(bare(&ascii_host(domain)?).to_owned())
}

/// Whether `host` as drawn cannot be taken for another one: every name of it
/// is in one script, and none is made only of letters that look Latin.
fn is_plain(host: &str) -> bool {
    if host.is_ascii() {
        // A capital I among small letters is read as an l, but where a word
        // of `In` can start.
        return !host.split('.').any(|name| {
            let mut letters = name.char_indices().filter(|(_, c)| *c == 'I');
            name.contains(|c: char| c.is_ascii_lowercase())
                && letters.any(|(i, _)| {
                    let after = name[i + 1..].strip_prefix('n').unwrap_or_default();
                    !after.starts_with(|c: char| c.is_ascii_lowercase())
                })
        });
    }
    let foreign_end = host
        .trim_end_matches('.')
        .rsplit('.')
        .next()
        .is_some_and(|l| !l.is_ascii());
    host.split('.').all(|name| {
        let (mut latin, mut alike, mut other) = (false, false, false);
        let mut cyrillic_or_greek = [false; 2];
        for c in name.chars().flat_map(char::to_lowercase) {
            match c {
                '0'..='9' | '-' | '_' => {}
                'a'..='z' | 'ß'..='ö' | 'ø'..='ÿ' => latin = true,
                'ı' | 'ĸ' | 'ŀ' | 'ŉ' | 'ſ' => return false,
                'ā'..='ž' | 'ơ' | 'ư' | 'ș' | 'ț' => latin = true,
                // Letters made to look Latin, and scripts full of them.
                '\u{0180}'..='\u{036F}'
                | '\u{0530}'..='\u{058F}'
                | '\u{13A0}'..='\u{13FF}'
                | '\u{1D00}'..='\u{1EFF}'
                | '\u{2C60}'..='\u{2CFF}'
                | '\u{A4D0}'..='\u{A4FF}'
                | '\u{A640}'..='\u{A69F}'
                | '\u{A720}'..='\u{A7FF}'
                | '\u{AB30}'..='\u{ABBF}' => return false,
                '\u{0370}'..='\u{052F}' | '\u{1F00}'..='\u{1FFF}' => {
                    cyrillic_or_greek[usize::from(('\u{0400}'..'\u{1F00}').contains(&c))] = true;
                    if "асԁеԍһіїјӏорԗԛѕԝхуъьҽпгѵѡґєαγεηικνορτυχωϲϳ".contains(c)
                    {
                        alike = true;
                    } else {
                        other = true;
                    }
                }
                _ => other = true,
            }
        }
        let foreign = alike || other;
        !(latin && foreign)
            && !(cyrillic_or_greek[0] && cyrillic_or_greek[1])
            && (other || foreign_end || !alike)
    })
}

/// `text` as it is drawn, without what is not seen, and with one sign for
/// those that look the same: what an address is made of.
fn readable(text: &str) -> String {
    readable_pieces(std::iter::once(text)).0
}

/// [`readable`] of a text in pieces, and where each piece starts in it.
fn readable_pieces<'a>(pieces: impl Iterator<Item = &'a str>) -> (String, Vec<usize>) {
    let mut starts = Vec::new();
    let mut raw = String::new();
    for p in pieces {
        starts.push(raw.len());
        raw.push_str(&shown_label(p));
    }
    let mut out = String::with_capacity(raw.len());
    let mut piece = 0;
    let mut last = None;
    let mut chars = raw.char_indices().peekable();
    let ascii = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    while let Some((at, c)) = chars.next() {
        while starts.get(piece).is_some_and(|s| *s <= at) {
            starts[piece] = out.len();
            piece += 1;
        }
        // Between Latin letters a sign may be a part of an address;
        // elsewhere it ends a sentence or is a letter.
        let next = chars.peek().map(|(_, c)| *c);
        let inside = || ascii(last) && ascii(next);
        let read = match c {
            c if c.is_ascii() && c != '\\' => c,
            // Letters drawn as a gap.
            '\u{115F}' | '\u{1160}' | '\u{3164}' | '\u{FFA0}' | '\u{2800}' => ' ',
            '\u{2028}' => ' ',
            c if is_unseen(c) => continue,
            // Spaces too narrow to part two words.
            '\u{2006}' | '\u{2008}'..='\u{200A}' | '\u{202F}' | '\u{205F}' => continue,
            '\u{3002}' | '\u{FF61}' => match inside() {
                true => '.',
                false => ' ',
            },
            c if raised_dot(c) => {
                let catalan = |c: Option<char>| matches!(c, Some('l' | 'L'));
                match inside() && !(catalan(last) && catalan(next)) {
                    true => '.',
                    false => c,
                }
            }
            '\u{30CE}' | '\u{3033}' | '\u{4E3F}' if ascii(last) => '/',
            c if dot(c) => '.',
            c if slash(c) => '/',
            c if colon(c) => ':',
            '\u{FE6B}' => '@',
            '\u{FF01}'..='\u{FF5E}' => {
                let c = char::from_u32(u32::from(c) - 0xFEE0).unwrap_or(c);
                // As wide as a letter and its space, where it ends a sentence.
                let next = next.is_none_or(|n| n.is_ascii() || slash(n));
                match ",;!?()".contains(c) && !(last.is_some_and(|l| l.is_ascii()) && next) {
                    true => ' ',
                    false => c,
                }
            }
            '\u{3000}'..='\u{3004}' | '\u{3008}'..='\u{3020}' | '\u{3030}' => ' ',
            // A line under or through a Latin letter leaves it readable.
            c if last.is_none_or(|l: char| l.is_ascii()) && is_mark(c) => continue,
            c => c,
        };
        out.push(read);
        last = Some(read);
    }
    for s in &mut starts[piece..] {
        *s = out.len();
    }
    (out, starts)
}

/// Dots at the height of a small letter's middle or above.
fn raised_dot(c: char) -> bool {
    matches!(
        c,
        '\u{00B7}'
            | '\u{02D9}'
            | '\u{0387}'
            | '\u{2027}'
            | '\u{2219}'
            | '\u{22C5}'
            | '\u{2E31}'
            | '\u{2E33}'
            | '\u{30FB}'
            | '\u{A78F}'
            | '\u{FF65}'
    )
}

fn dot(c: char) -> bool {
    matches!(
        c,
        '.' | '\u{06D4}'
            | '\u{0701}'
            | '\u{0702}'
            | '\u{2024}'
            | '\u{A4F8}'
            | '\u{A60E}'
            | '\u{FE52}'
            | '\u{FF0E}'
    )
}

fn slash(c: char) -> bool {
    matches!(
        c,
        '/' | '\\'
            | '\u{1735}'
            | '\u{2044}'
            | '\u{2215}'
            | '\u{2216}'
            | '\u{2571}'
            | '\u{2572}'
            | '\u{27CB}'
            | '\u{27CD}'
            | '\u{29F5}'
            | '\u{29F8}'
            | '\u{29F9}'
            | '\u{2CC6}'
            | '\u{FE68}'
            | '\u{FF0F}'
            | '\u{FF3C}'
    )
}

fn colon(c: char) -> bool {
    matches!(
        c,
        ':' | '\u{02D0}'
            | '\u{02F8}'
            | '\u{0589}'
            | '\u{205A}'
            | '\u{2236}'
            | '\u{A789}'
            | '\u{FE55}'
            | '\u{FF1A}'
    )
}

/// What the names of a host are made of, whatever the script.
fn is_letter(c: char) -> bool {
    c.is_alphanumeric() || is_mark(c)
}

fn is_mark(c: char) -> bool {
    c.general_category_group() == GeneralCategoryGroup::Mark
}

/// What may close a sentence or a bracket after an address.
fn is_closing(c: char) -> bool {
    matches!(
        c,
        '.' | ',' | ':' | ';' | '!' | '?' | '\'' | '*' | '_' | ')' | ']' | '}' | '~'
    )
}

fn is_right_to_left(c: char) -> bool {
    matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFE}'
        | '\u{10800}'..='\u{10FFF}' | '\u{1E800}'..='\u{1EFFF}')
        && is_letter(c)
}

/// `text` with its `%XX` escapes decoded.
fn decoded(text: &str) -> String {
    if !text.contains('%') {
        return text.to_owned();
    }
    crate::deeplink::percent_decode(text)
}

#[cfg(test)]
#[path = "links_tests.rs"]
mod tests;

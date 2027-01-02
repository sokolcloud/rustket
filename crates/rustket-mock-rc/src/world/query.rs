//! What the text of a search asks for (`lib/parseMessageSearchQuery.ts`) and
//! which messages are that; [`super::searching`] says what is left out. The
//! words are compared as the database's text index does it (MongoDB's
//! `db/fts`).

use std::sync::LazyLock;

use super::lists::is_starred;
use super::*;

/// What the mock says to a pattern that it cannot run.
pub(super) const BEYOND: &str = "this mock cannot run such a pattern";

/// Why a pattern does not run.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Unread {
    /// JavaScript cannot read it.
    Broken,
    /// The database cannot, in its words.
    Refused(&'static str),
    /// Only the mock cannot.
    Beyond,
}

const UNCLOSED: &str = "missing closing parenthesis";
const UNOPENED: &str = "unmatched closing parenthesis";
const NO_CLASS_END: &str = "missing terminating ] for character class";
const NOTHING_REPEATED: &str = "quantifier does not follow a repeatable item";
const NOTHING_ESCAPED: &str = "\\ at end of pattern";
const NO_SUCH_ESCAPE: &str = "PCRE2 does not support \\F, \\L, \\l, \\N{name}, \\U, or \\u";
const ENDLESS_BEHIND: &str = "lookbehind assertion is not fixed length";

/// One character of a pattern and how often it may stand.
#[derive(Debug, PartialEq, Eq)]
struct One {
    /// Any of these; `None`: a dot.
    of: Option<Vec<char>>,
    /// May be missing.
    maybe: bool,
    /// May be repeated.
    many: bool,
    /// Takes all that it can and gives nothing back.
    greedy: bool,
}

impl One {
    fn new(of: Option<Vec<char>>) -> Self {
        let (maybe, many, greedy) = (false, false, false);
        Self {
            of,
            maybe,
            many,
            greedy,
        }
    }
}

/// A pattern of single characters, the dot and `[ab]` among them, each with a
/// `?`, `*` or `+`. Brackets around some of them change nothing.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Pattern {
    all: Vec<One>,
    any_case: bool,
    /// A dot stands for the end of a line too.
    dot_all: bool,
}

impl Pattern {
    /// One that JavaScript reads before the database does.
    fn new(text: &str, any_case: bool) -> Result<Self, Unread> {
        Self::read(text, any_case, true)
    }

    /// One that only the database reads: of what it refuses, this knows what
    /// stands before anything that the mock cannot run.
    pub(super) fn of_database(text: &str) -> Result<Self, Unread> {
        Self::read(text, true, false)
    }

    fn read(text: &str, any_case: bool, script: bool) -> Result<Self, Unread> {
        let (mut all, mut beyond, mut refused) = (vec![], false, None);
        let chars: Vec<char> = text.chars().collect();
        let after = |i: usize, what: &str| {
            let rest = chars.iter().skip(i).take(what.len());
            rest.copied().eq(what.chars())
        };
        let bad = |why| {
            if script {
                Unread::Broken
            } else {
                Unread::Refused(why)
            }
        };
        // The open brackets, each with whether it looks behind.
        let mut open: Vec<bool> = vec![];
        // Whether something stands before that can be repeated, and whether that
        // is the last of `all`.
        let mut before: Option<bool> = None;
        let mut i = 0;
        while let Some(c) = chars.get(i).copied() {
            i += 1;
            if beyond && !script {
                break;
            }
            match c {
                '\\' => {
                    let escaped = chars.get(i).copied();
                    let escaped = escaped.ok_or_else(|| bad(NOTHING_ESCAPED))?;
                    i += 1;
                    before = Some(!escaped.is_alphanumeric());
                    match escaped {
                        'F' | 'L' | 'l' | 'U' | 'u' if script => refused = Some(NO_SUCH_ESCAPE),
                        'F' | 'L' | 'l' | 'U' | 'u' => return Err(bad(NO_SUCH_ESCAPE)),
                        c if c.is_alphanumeric() => beyond = true,
                        c => all.push(One::new(Some(vec![c]))),
                    }
                }
                '[' => {
                    let from = i;
                    // `[]` holds nothing and `[^]` everything for JavaScript; for
                    // the database such a bracket is one of the characters.
                    i += usize::from(!script && after(i, "]"));
                    while *chars.get(i).ok_or_else(|| bad(NO_CLASS_END))? != ']' {
                        i += if chars[i] == '\\' { 2 } else { 1 };
                    }
                    let of = chars[from..i].to_vec();
                    i += 1;
                    let odd = of.iter().any(|c| matches!(c, '\\' | '-' | '[' | '^'));
                    if of.is_empty() || odd {
                        (beyond, before) = (true, Some(false));
                    } else {
                        all.push(One::new(Some(of)));
                        before = Some(true);
                    }
                }
                '(' => {
                    let behind = after(i, "?<=") || after(i, "?<!");
                    let known = behind || ["?:", "?=", "?!"].iter().any(|k| after(i, k));
                    if script && after(i, "?") && !known && !after(i, "?<") {
                        return Err(Unread::Broken);
                    }
                    beyond |= (after(i, "?") && !after(i, "?:")) || (!script && after(i, "*"));
                    i += match (behind, known) {
                        (true, _) => 3,
                        (_, true) => 2,
                        _ => usize::from(after(i, "?")),
                    };
                    open.push(behind);
                    before = None;
                }
                ')' => {
                    open.pop().ok_or_else(|| bad(UNOPENED))?;
                    before = Some(false);
                }
                '*' | '+' | '?' => {
                    let last = before.take().ok_or_else(|| bad(NOTHING_REPEATED))?;
                    // The database wants to know how far to look behind.
                    if c != '?' && open.contains(&true) {
                        refused = Some(ENDLESS_BEHIND);
                    }
                    let greedy = !script && after(i, "+");
                    i += usize::from(greedy || after(i, "?"));
                    match all.last_mut().filter(|_| last) {
                        Some(one) => {
                            (one.maybe, one.many) = (c != '+', c != '?');
                            one.greedy = greedy;
                        }
                        None => beyond = true,
                    }
                }
                // How often, if only numbers stand in it.
                '{' => {
                    let rest = &chars[i..];
                    let end = rest.iter().position(|c| *c == '}').unwrap_or(0);
                    let of_number = |c: &char| matches!(c, '0'..='9' | ',' | ' ');
                    if end > 0 && rest[..end].iter().all(of_number) {
                        if before.is_none() && rest[0].is_ascii_digit() {
                            return Err(bad(NOTHING_REPEATED));
                        }
                        i += end + 1;
                        i += usize::from(after(i, "?"));
                        (beyond, before) = (true, None);
                    } else {
                        all.push(One::new(Some(vec![c])));
                        before = Some(true);
                    }
                }
                '^' | '$' | '|' => (beyond, before) = (true, None),
                c => {
                    all.push(One::new((c != '.').then(|| vec![c])));
                    before = Some(true);
                }
            }
        }
        if beyond && !script {
            Err(Unread::Beyond)
        } else if !open.is_empty() {
            Err(bad(UNCLOSED))
        } else if let Some(why) = refused {
            Err(Unread::Refused(why))
        } else if beyond {
            Err(Unread::Beyond)
        } else {
            let dot_all = false;
            Ok(Self {
                all,
                any_case,
                dot_all,
            })
        }
    }

    /// That of `/<text>/<flags>` (`consumeMessageText`): what stands between
    /// the first slashes; `None` for a text that is no pattern.
    fn between_slashes(text: &str) -> Option<Result<Self, Unread>> {
        let (inside, flags) = text.strip_prefix('/')?.rsplit_once('/')?;
        let known = flags.chars().all(|c| "imxs".contains(c));
        if inside.is_empty() || inside.contains(['\n', '\r']) || !known {
            return None;
        }
        let mut parts = text.split('/').skip(1);
        let pattern = parts.next().unwrap_or_default();
        let flags = parts.next().unwrap_or_default();
        let plain: Vec<char> = flags.chars().filter(|c| *c != 'x').collect();
        let twice = |c: &char| plain.iter().filter(|o| *o == c).count() > 1;
        if plain.iter().any(|c| !"dgimsuvy".contains(*c) || twice(c)) {
            return Some(Err(Unread::Broken));
        }
        let mut read = Self::new(pattern, flags.contains('i'));
        if read.is_ok() && plain.iter().any(|c| "dgvy".contains(*c)) {
            read = Err(Unread::Refused("no such flag"));
        }
        // White space and remarks count for nothing under `x`.
        let spaced = pattern.contains(|c: char| c.is_whitespace() || c == '#');
        if read.is_ok() && flags.contains('x') && spaced {
            read = Err(Unread::Beyond);
        }
        if let Ok(read) = &mut read {
            read.dot_all = flags.contains('s');
        }
        Some(read)
    }

    pub(super) fn is_in(&self, text: &str) -> bool {
        let same =
            |a: char, b: char| a == b || (self.any_case && a.to_lowercase().eq(b.to_lowercase()));
        let chars: Vec<char> = text.chars().collect();
        // Where a part that fits so far may end.
        let mut ends = vec![true; chars.len() + 1];
        for one in &self.all {
            let fits = |c: &&char| match &one.of {
                Some(of) => of.iter().any(|of| same(*of, **c)),
                None => self.dot_all || **c != '\n',
            };
            let mut next = vec![false; ends.len()];
            for from in (0..ends.len()).filter(|i| ends[*i]) {
                let most = if one.many { chars.len() } else { 1 };
                let run = chars[from..].iter().take(most).take_while(fits).count();
                let least = if one.greedy { run } else { 0 };
                let least = least.max(usize::from(!one.maybe));
                (least..=run).for_each(|n| next[from + n] = true);
            }
            ends = next;
        }
        ends.contains(&true)
    }
}

/// The words that the database keeps out of its index (its list for English).
const COMMON: &str = "i me my myself we our ours ourselves you your yours yourself yourselves he \
    him his himself she her hers herself it its itself they them their theirs themselves what \
    which who whom this that these those am is are was were be been being have has had having do \
    does did doing would should could ought i'm you're he's she's it's we're they're i've you've \
    we've they've i'd you'd he'd she'd we'd they'd i'll you'll he'll she'll we'll they'll isn't \
    aren't wasn't weren't hasn't haven't hadn't doesn't don't didn't won't wouldn't shan't \
    shouldn't can't cannot couldn't mustn't let's that's who's what's here's there's when's \
    where's why's how's a an the and but if or because as until while of at by for with about \
    against between into through during before after above below to from up down in out on off \
    over under again further then once here there when where why how all any both each few more \
    most other some such no nor not only own same so than too very";

/// Where a word ends, beside ASCII: the characters of the first plane, in hex, as
/// an 8.9.4 had them.
const ENDS: &str = "\
    85 a0-a7 a9 ab-ae b0-b1 b6 bb bf d7 f7 37e 387 589-58a 5be 5c3 60c 61b 61f 6d4 700-70a 70c \
    7f8-7f9 830-83e 85e 964-965 e5a-e5b f08 f0d-f12 104a-104b 1361-1368 1400 166d-166e 1680 \
    16eb-16ed 1735-1736 17d4-17d6 17da 1802-1806 1808-1809 1944-1945 1aa8-1aab 1b5a-1b5b \
    1b5d-1b5f 1c3b-1c3f 1c7e-1c7f 2000-200a 2010-2029 202f-203e 2041-2053 2055-205f 207b 208b \
    2190-244a 2500-2775 2794-2bff 2e00-2e2e 2e30-2e5d 3000-3003 3008-3020 3030 30a0 30fb \
    a4fe-a4ff a60d-a60f a6f3-a6f7 a876-a877 a8ce-a8cf a92f a9c7-a9c9 aa5d-aa5f aadf aaf0-aaf1 \
    abeb fd3e-fd3f fe31-fe32 fe41-fe46 fe50-fe58 fe63 ff01-ff02 ff07 ff0c-ff0e ff1a-ff1b ff1f \
    ff61-ff65";

/// The accents and signs that count for nothing, likewise: standing alone, or put
/// upon the letter before.
const MARKS: &str = "\
    a8 af b4 b7-b8 2b0-344 346-34e 350-357 35d-362 374-375 37a 384-385 483-487 559 591-5a1 \
    5a3-5bd 5bf 5c1-5c2 5c4 64b-652 657-658 6df-6e0 6e5-6e6 6ea-6ec 730-74a 7a6-7b0 7eb-7f5 \
    818-819 8e3-8fe 93c 94d 951-954 971 9bc 9cd a3c a4d abc acd b3c b4d bcd c4d cbc ccd d4d \
    dca e47-e4c e4e ec8-ecc f18-f19 f35 f37 f39 f3e-f3f f82-f84 f86-f87 fc6 1037 1039-103a \
    1087-108d 108f 109a-109b 17c9-17d3 17dd 1939-193b 1a75-1a7f 1ab0-1abd 1b34 1b44 1b6b-1b73 \
    1baa-1bab 1c36-1c37 1c78-1c7d 1cd0-1ce8 1ced 1cf4 1cf8-1cf9 1d2c-1d6a 1dc4-1dcf 1df5 \
    1dfd-1dff 1fbd 1fbf-1fc1 1fcd-1fcf 1fdd-1fdf 1fed-1fef 1ffd-1ffe 2cef-2cf1 302a-302f \
    3099-309c 30fc a66f a67c-a67d a67f a69c-a69d a6f0-a6f1 a717-a721 a788 a7f8-a7f9 a8c4 \
    a8e0-a8f1 a92b-a92e a953 a9b3 a9c0 a9e5 aa7b-aa7d aabf aac1 aaf6 ab5b-ab5f abec-abed fb1e \
    fe20-fe2f feff ff3e ff40 ff70 ff9e-ff9f ffe3";

/// Letters, each before its forms with an accent.
const ACCENTS: &str = "\
    aàáâãäåāăąǎǟǡǻȁȃȧḁạảấầẩẫậắằẳẵặ bḃḅḇ cçćĉċčḉ dďḋḍḏḑḓ eèéêëēĕėęěȅȇȩḕḗḙḛḝẹẻẽếềểễệ fḟ gĝğġģǧǵḡ \
    hĥȟḣḥḧḩḫẖ iìíîïĩīĭįǐȉȋḭḯỉị jĵǰ kķǩḱḳḵ lĺļľḷḹḻḽ mḿṁṃ nñńņňǹṅṇṉṋ \
    oòóôõöōŏőơǒǫǭȍȏȫȭȯȱṍṏṑṓọỏốồổỗộớờởỡợ pṕṗ rŕŗřȑȓṙṛṝṟ sśŝşšșṡṣṥṧṩ tţťțṫṭṯṱẗ \
    uùúûüũūŭůűųưǔǖǘǚǜȕȗṳṵṷṹṻụủứừửữự vṽṿ wŵẁẃẅẇẉẘ xẋẍ yýÿŷȳẏẙỳỵỷỹ zźżžẑẓẕ æǣǽ øǿ ſẛ ʒǯ \
    αάἀἁἂἃἄἅἆἇὰάᾀᾁᾂᾃᾄᾅᾆᾇᾰᾱᾲᾳᾴᾶᾷ εέἐἑἒἓἔἕὲέ ηήἠἡἢἣἤἥἦἧὴήᾐᾑᾒᾓᾔᾕᾖᾗῂῃῄῆῇ ιΐίϊἰἱἲἳἴἵἶἷὶίῐῑῒΐῖῗ \
    οόὀὁὂὃὄὅὸό ρῤῥ σς υΰϋύὐὑὒὓὔὕὖὗὺύῠῡῢΰῦῧ ωώὠὡὢὣὤὥὦὧὼώᾠᾡᾢᾣᾤᾥᾦᾧῲῳῴῶῷ аӑӓ гѓ еѐёӗ жӂӝ зӟ ийѝӣӥ \
    кќ оӧ уўӯӱӳ чӵ ыӹ эӭ ії ѵѷ әӛ өӫ うゔ かが きぎ くぐ けげ こご さざ しじ すず せぜ そぞ ただ ちぢ つづ てで とど はばぱ ひびぴ \
    ふぶぷ へべぺ ほぼぽ ウヴ カガ キギ クグ ケゲ コゴ サザ シジ スズ セゼ ソゾ タダ チヂ ツヅ テデ トド ハバパ ヒビピ フブプ ヘベペ ホボポ ワヷ ヰヸ ヱヹ \
    ヲヺ";

/// The ranges of `all`, which ascend.
fn ranges(all: &str) -> Vec<(u32, u32)> {
    let hex = |text| u32::from_str_radix(text, 16).unwrap_or_default();
    let all = all.split_whitespace();
    all.map(|one| one.split_once('-').unwrap_or((one, one)))
        .map(|(from, to)| (hex(from), hex(to)))
        .collect()
}

fn among(all: &[(u32, u32)], c: char) -> bool {
    let c = u32::from(c);
    let at = all.partition_point(|(_, to)| *to < c);
    all.get(at).is_some_and(|(from, _)| *from <= c)
}

/// `text` as the index compares it.
fn folded(text: &str) -> String {
    static GONE: LazyLock<Vec<(u32, u32)>> = LazyLock::new(|| ranges(MARKS));
    static BARE: LazyLock<HashMap<char, char>> = LazyLock::new(|| {
        let all = ACCENTS.split_whitespace();
        let all = all.filter_map(|all| Some((all.chars().next()?, all)));
        all.flat_map(|(bare, all)| all.chars().map(move |c| (c, bare)))
            .collect()
    });
    let small = text.to_lowercase();
    let kept = small.chars().filter(|c| c.is_ascii() || !among(&GONE, *c));
    kept.map(|c| BARE.get(&c).copied().unwrap_or(c)).collect()
}

/// Whether a word ends at `c`. An emoji is part of one, as there.
fn parts(c: char) -> bool {
    static ALL: LazyLock<Vec<(u32, u32)>> = LazyLock::new(|| ranges(ENDS));
    if c.is_ascii() {
        return !(c.is_ascii_alphanumeric() || matches!(c, '_' | '\''));
    }
    among(&ALL, c)
}

fn common(word: &str) -> bool {
    COMMON.split(' ').any(|common| common == word)
}

/// The words of a text that the index has.
fn indexed(text: &str) -> Vec<String> {
    let small = text.to_lowercase();
    let words = small.split(parts).filter(|w| !w.is_empty() && !common(w));
    words.map(folded).collect()
}

/// A text for the index (`$text`).
#[derive(Debug, Default, PartialEq, Eq)]
struct Words {
    any: Vec<String>,
    none: Vec<String>,
    phrases: Vec<String>,
    no_phrases: Vec<String>,
}

impl Words {
    fn new(text: &str) -> Self {
        let small: Vec<char> = text.to_lowercase().chars().collect();
        let mut all = Self::default();
        // Where the phrase begins, and whether it has a minus.
        let mut quote: Option<(usize, bool)> = None;
        // A minus counts until the next white space, which is one of ASCII.
        let (mut i, mut minus) = (0, false);
        let space = |c: char| matches!(c, ' ' | '\t'..='\r');
        while let Some(c) = small.get(i).copied() {
            if parts(c) {
                if quote.is_none() {
                    let first = i == 0 || space(small[i - 1]);
                    minus = !space(c) && (minus || (c == '-' && first));
                }
                if c == '"' {
                    quote = match quote {
                        None => Some((i + 1, minus)),
                        Some((from, no)) => {
                            let phrase: String = small[from..i].iter().collect();
                            let to = if no {
                                &mut all.no_phrases
                            } else {
                                &mut all.phrases
                            };
                            to.extend(Some(folded(&phrase)).filter(|p| !p.trim().is_empty()));
                            None
                        }
                    };
                }
                i += 1;
                continue;
            }
            let end = small[i..].iter().position(|c| parts(*c));
            let end = end.map_or(small.len(), |n| i + n);
            let word: String = small[i..end].iter().collect();
            if !common(&word) {
                match quote {
                    Some((_, true)) => {}
                    None if minus => all.none.push(folded(&word)),
                    _ => all.any.push(folded(&word)),
                }
            }
            i = end;
        }
        all
    }

    /// How well `text` fits; `None`: not at all.
    fn score(&self, text: &str) -> Option<f64> {
        let words = indexed(text);
        let whole = folded(text);
        let count = |term: &String| words.iter().filter(|word| *word == term).count();
        let fits = self.any.iter().any(|term| count(term) > 0)
            && !self.none.iter().any(|term| count(term) > 0)
            && self.phrases.iter().all(|phrase| whole.contains(phrase))
            && !self.no_phrases.iter().any(|phrase| whole.contains(phrase));
        // `FTSSpec::_scoreStringV2`.
        let of = |term: &String| {
            let times = count(term);
            let often: f64 = (0..times).map(|n| 0.5_f64.powi(n as i32)).sum();
            let alone = if whole == *term { 1.1 } else { 1.0 };
            often * (0.5 * times as f64 / words.len().max(1) as f64 + 0.5) * alone
        };
        let mut terms = self.any.clone();
        terms.sort();
        terms.dedup();
        fits.then(|| terms.iter().map(of).sum())
    }
}

#[derive(Debug)]
enum Text {
    Any,
    Pattern(Pattern),
    Words(Words),
}

/// What a text asks for.
pub(super) struct Query {
    from: Vec<String>,
    mentions: Vec<String>,
    starred: bool,
    link: bool,
    pinned: bool,
    location: bool,
    label: Option<String>,
    description: Option<String>,
    title: Option<String>,
    /// Not before, not after and before this time.
    since: Option<DateTime<Utc>>,
    until: Option<DateTime<Utc>>,
    end: Option<DateTime<Utc>>,
    pub(super) oldest_first: bool,
    text: Text,
}

/// How long the user name at the head of `text` is.
fn name_len(text: &str) -> Option<usize> {
    let of_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_');
    let len = text.find(|c| !of_name(c)).unwrap_or(text.len());
    Some(len).filter(|len| *len > 0)
}

/// The same of a word or of one in quotes. Without quotes the character after
/// the word goes with it, as there.
fn word_len(text: &str) -> Option<usize> {
    if let Some(quoted) = text.strip_prefix('"')
        && let Some(end) = quoted.find('"').filter(|end| *end > 0)
    {
        return Some(end + 2);
    }
    let bare = text.strip_prefix('"').unwrap_or(text);
    let end = bare.find(|c: char| c.is_whitespace() || c == '"');
    let end = end.unwrap_or(bare.len());
    if end == 0 {
        return None;
    }
    let after = bare[end..].chars().next();
    let more = after.map_or(0, char::len_utf8);
    // Then a quote that stands right after the one character.
    let quote = after != Some('"') && bare[end + more..].starts_with('"');
    Some(text.len() - bare.len() + end + more + usize::from(quote))
}

/// The same of a date: a day, a month and a year of four digits.
fn date_len(text: &str) -> Option<usize> {
    let digits = |text: &str, most: usize| {
        let all = text.bytes().take(most).take_while(u8::is_ascii_digit);
        Some(all.count()).filter(|n| *n > 0)
    };
    let between = |at: usize| {
        text.get(at..)?
            .starts_with(['/', '.', '-'])
            .then_some(at + 1)
    };
    let month = between(digits(text, 2)?)?;
    let year = between(month + digits(&text[month..], 2)?)?;
    (digits(&text[year..], 4)? == 4).then_some(year + 4)
}

/// Takes every `<key><value>` out of `text` and gives the values; `len` says
/// how much after a key is its value.
fn take(
    text: &mut String,
    key: &str,
    any_case: bool,
    len: fn(&str) -> Option<usize>,
) -> Vec<String> {
    let (mut left, mut values) = (String::new(), vec![]);
    let mut rest = text.as_str();
    while let Some(c) = rest.chars().next() {
        let head = rest.get(..key.len());
        let here =
            head.is_some_and(|head| head == key || (any_case && head.eq_ignore_ascii_case(key)));
        let value = here.then(|| len(&rest[key.len()..])).flatten();
        if let Some(len) = value {
            let end = key.len() + len;
            values.push(rest[key.len()..end].to_owned());
            rest = &rest[end..];
        } else {
            left.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    *text = left;
    values
}

impl Query {
    /// `None`: a text that asks for nothing.
    pub(super) fn new(
        text: &str,
        me: (&str, f64),
        always_pattern: bool,
    ) -> Result<Option<Self>, Unread> {
        let (username, offset) = me;
        let mut text = text.to_owned();
        let mut from = take(&mut text, "from:", true, name_len);
        for name in from.iter_mut().filter(|name| *name == "me") {
            *name = username.to_owned();
        }
        let mentions = take(&mut text, "mention:", true, name_len);
        let mut has = |keys: &[&str]| {
            let had = text.len();
            for key in keys {
                take(&mut text, key, false, |_| Some(0));
            }
            text.len() < had
        };
        let starred = has(&["has:star"]);
        let link = has(&["has:url", "has:link"]);
        // Of the two at one place the server takes the first that fits.
        let pinned = has(&["is:pinned", "has:pin"]);
        let location = has(&["has:location", "has:map"]);
        let mut last = |key: &str| {
            let value = take(&mut text, key, false, word_len).pop()?;
            let value = value.trim_matches('"').trim().to_lowercase();
            Some(value).filter(|value| !value.is_empty())
        };
        let (label, description) = (last("label:"), last("file-desc:"));
        let title = last("file-title:");

        // The start of a day on a server in UTC, moved by the user's offset.
        let mut day = |key: &str, later: i64| {
            let date = take(&mut text, key, false, date_len).pop()?;
            let parts = date.split(['/', '.', '-']).map(str::parse::<i32>);
            let parts: Vec<i32> = parts.collect::<Result<_, _>>().ok()?;
            let &[day, month, year] = &parts[..] else {
                return None;
            };
            // A day or month that is none counts on from the last one.
            let months = year * 12 + month - 1;
            let (year, month) = (months.div_euclid(12), months.rem_euclid(12) + 1);
            let first = chrono::NaiveDate::from_ymd_opt(year, month.unsigned_abs(), 1)?;
            let start = first + TimeDelta::days(i64::from(day) - 1 + later);
            let start = start.and_hms_opt(0, 0, 0)?.and_utc();
            Some(start + TimeDelta::hours(offset as i64))
        };
        let (mut until, mut since, mut end) = (day("before:", 0), day("after:", 1), None);
        if let Some(at) = day("on:", 0) {
            (since, until, end) = (Some(at), None, Some(at + TimeDelta::days(1)));
        }
        let mut oldest_first = None;
        // The first of the words that fits is taken, and it is the shortest.
        let mut orders = vec![];
        for (key, asc) in [
            ("order:asc", true),
            ("sort:asc", true),
            ("order:desc", false),
            ("sort:desc", false),
        ] {
            if let Some(at) = text.rfind(key) {
                orders.push((at, asc));
            }
        }
        for key in ["order:asc", "sort:asc", "order:desc", "sort:desc"] {
            take(&mut text, key, false, |_| Some(0));
        }
        orders.sort_unstable();
        if let Some((_, asc)) = orders.pop() {
            oldest_first = Some(asc);
        }

        let rest = halved(text.trim());
        let text = if rest.is_empty() {
            Text::Any
        } else if let Some(pattern) = Pattern::between_slashes(&rest) {
            Text::Pattern(pattern?)
        } else if always_pattern {
            Text::Pattern(Pattern::new(&rest, true)?)
        } else {
            Text::Words(Words::new(&rest))
        };
        let bounds = [since, until, end];
        let asks = !from.is_empty()
            || !mentions.is_empty()
            || starred
            || link
            || pinned
            || location
            || label.is_some()
            || description.is_some()
            || title.is_some()
            || bounds.iter().any(Option::is_some)
            || !matches!(text, Text::Any);
        Ok(asks.then_some(Self {
            from,
            mentions,
            starred,
            link,
            pinned,
            location,
            label,
            description,
            title,
            since,
            until,
            end,
            oldest_first: oldest_first.unwrap_or(false),
            text,
        }))
    }

    /// The message as it is found, with its score where words were asked for.
    pub(super) fn finds(&self, m: &Value, me: &User) -> Option<Value> {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_lowercase();
        let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
        // The names are one pattern that is not bound to the ends; a dot of
        // theirs stands for any character.
        let named = |names: &[String], who: &Value| {
            let who = who.as_str().unwrap_or_default();
            let mut all = names.iter().map(|name| Pattern::new(name, true));
            all.any(|name| name.is_ok_and(|name| name.is_in(who)))
        };
        let files = |key: &str, part: &Option<String>| {
            let Some(part) = part else { return true };
            let all = list(&m["attachments"]);
            all.iter().any(|a| text(&a[key]).contains(part))
        };
        let labels = list(&m["attachments"][0]["labels"]);
        let label = self.label.as_ref();
        let at = m["ts"].as_str().and_then(time);
        let in_time = self.since.is_none_or(|since| at >= Some(since))
            && self.until.is_none_or(|until| at <= Some(until))
            && self.end.is_none_or(|end| at < Some(end));
        let fits = m["t"] != "rm"
            && m["_hidden"] != true
            && (self.from.is_empty() || named(&self.from, &m["u"]["username"]))
            && (self.mentions.is_empty()
                || list(&m["mentions"])
                    .iter()
                    .any(|one| named(&self.mentions, &one["username"])))
            && (!self.starred || is_starred(m, me))
            && (!self.link || !list(&m["urls"]).is_empty())
            && (!self.pinned || m["pinned"] == true)
            && (!self.location || m.get("location").is_some())
            && label.is_none_or(|label| labels.iter().any(|one| text(one).contains(label)))
            && files("description", &self.description)
            && files("title", &self.title)
            && in_time;
        if !fits {
            return None;
        }
        let msg = m["msg"].as_str().unwrap_or_default();
        match &self.text {
            Text::Any => Some(m.clone()),
            Text::Pattern(pattern) => pattern.is_in(msg).then(|| m.clone()),
            Text::Words(words) => {
                let mut m = m.clone();
                m["score"] = json!(words.score(msg)?);
                Some(m)
            }
        }
    }
}

/// Each two white spaces as one blank (`/\s\s/g`).
fn halved(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text.chars().peekable());
    while let Some(c) = rest.next() {
        let two = c.is_whitespace() && rest.next_if(|c| c.is_whitespace()).is_some();
        out.push(if two { ' ' } else { c });
    }
    out
}

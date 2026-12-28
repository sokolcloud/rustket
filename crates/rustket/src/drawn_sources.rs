//! A walk over the sources: every text the app draws goes through
//! `rustket_ui::widget::text`, which cleans it, and the strings iced draws
//! itself (labels, pick lists, placeholders) are known one by one.

#![allow(clippy::unwrap_used)]

use std::collections::{HashMap, HashSet};
use std::path::Path;

/// The one module that takes the text widgets from iced.
const HOME: &str = "rustket-ui/src/widget/text.rs";

/// The words and names of iced that draw a string which `HOME` did not clean.
const DRAWS: [&str; 6] = ["text", "rich_text", "Text", "Rich", "value", "markdown"];

/// Paths of iced under such a name that draw nothing.
const HARMLESS: [&str; 2] = [
    // The state of a text widget, looked at by a test.
    "iced::advanced::widget::text::State",
    // The mouse over a text.
    "iced::mouse::Interaction::Text",
];

/// Widgets that lay out and draw a text themselves: each cleans it where it
/// takes it, which its own tests hold.
const OWN_WIDGETS: &[(&str, &str)] = &[
    (
        "rustket-ui/src/widget/clamp.rs",
        "iced::advanced::text::Text",
    ),
    (
        "rustket-ui/src/widget/ellipsis.rs",
        "iced::advanced::text::Text",
    ),
    (
        "rustket-ui/src/widget/selectable/rich.rs",
        "iced::advanced::Text",
    ),
];

/// The one module that makes an editor of iced: it breaks a word wider than
/// the field.
const EDITOR_HOME: &str = "rustket-ui/src/widget/multiline.rs";

/// The ways to make one.
const EDITORS: [&str; 2] = ["text_editor", "TextEditor::new"];

/// Every string iced draws itself that is not a constant: file, call,
/// argument. A new one is cleaned (`shown_label`) where it can hold the words
/// of a member or a server, and gets its line here.
const DRAWN_BY_ICED: &[(&str, &str, &str)] = &[
    // Cleaned in `TextField::placeholder`.
    (
        "rustket-ui/src/widget/input.rs",
        "text_input",
        "&f.placeholder",
    ),
    // Cleaned in the helper or at the call.
    (
        "rustket/src/room/composer/view.rs",
        ".placeholder",
        "self.placeholder_text(ctx.workspace)",
    ),
    (
        "rustket/src/room/panel/common.rs",
        "text_input",
        "&shown_label(&placeholder)",
    ),
    (
        "rustket/src/screens/admin/common.rs",
        "text_input",
        "&shown_label(&placeholder)",
    ),
    (
        "rustket/src/screens/admin/settings/widgets.rs",
        "text_input",
        "&shown_label(placeholder.unwrap_or(\"\"))",
    ),
    (
        "rustket/src/screens/admin/settings/widgets.rs",
        ".label",
        "shown_label(&strip_tags(i18n.option_label(o))).into_owned()",
    ),
    (
        "rustket/src/screens/admin/users.rs",
        ".label",
        "shown_label(&r.name).into_owned()",
    ),
    (
        "rustket/src/uikit/elements.rs",
        "text_input",
        "&shown_label(placeholder.map_or(\"\", |p| env.take(tx::clip(&p.text))))",
    ),
    // `tx::line` and `tx::label` clean.
    (
        "rustket/src/uikit/elements.rs",
        "text_input",
        "&placeholder",
    ),
    (
        "rustket/src/uikit/elements.rs",
        "text_input",
        "&placeholder .map(|p| tx::line(env, p, None)) .unwrap_or_default()",
    ),
    (
        "rustket/src/uikit/elements.rs",
        ".placeholder",
        "placeholder .map(|p| tx::label(env, p, None)) .unwrap_or_default()",
    ),
    // Entries whose `Display` cleans the label.
    ("rustket/src/room/panel/invite.rs", "pick_list", "options"),
    (
        "rustket/src/room/panel/notify.rs",
        "pick_list",
        "alerts.clone()",
    ),
    ("rustket/src/room/panel/notify.rs", "pick_list", "sounds"),
    (
        "rustket/src/screens/account/preferences.rs",
        "pick_list",
        "langs",
    ),
    (
        "rustket/src/screens/account/preferences.rs",
        "pick_list",
        "choices",
    ),
    ("rustket/src/screens/admin/apps.rs", "pick_list", "opts"),
    (
        "rustket/src/screens/admin/settings/widgets.rs",
        "pick_list",
        "opts",
    ),
    (
        "rustket/src/screens/settings/notifications.rs",
        "pick_list",
        "time_choices(value)",
    ),
    (
        "rustket/src/screens/settings/notifications.rs",
        "pick_list",
        "hours",
    ),
    (
        "rustket/src/screens/settings/pickers.rs",
        "pick_list",
        "choices",
    ),
    (
        "rustket/src/screens/settings/sidebar.rs",
        "pick_list",
        "threads_limit_choices(limit)",
    ),
    (
        "rustket/src/screens/settings/sidebar.rs",
        "pick_list",
        "modes",
    ),
    (
        "rustket/src/screens/settings/sidebar.rs",
        "pick_list",
        "choices",
    ),
    (
        "rustket/src/workspace/status_menu.rs",
        "pick_list",
        "choices",
    ),
    // Functions of the app with such a name: nothing is drawn here.
    ("rustket/src/room/panel/settings.rs", "text_input", "theme"),
    // The app's own words.
    (
        "rustket/src/dialogs/quick_switcher.rs",
        "text_input",
        "&if self.forward.is_some() { t!(\"quick_switcher.forward_placeholder\") } \
         else { t!(\"quick_switcher.placeholder\") }",
    ),
    (
        "rustket/src/room/composer/poll.rs",
        "text_input",
        "&t!(\"poll.option_placeholder\", n = i + 1)",
    ),
    ("rustket/src/room/panel/notify.rs", ".label", "label"),
    ("rustket/src/room/panel/settings.rs", ".label", "label"),
    (
        "rustket/src/screens/account/preferences.rs",
        ".label",
        "label",
    ),
    (
        "rustket/src/screens/account/two_factor.rs",
        ".placeholder",
        "if password { \"\" } else { \"123456\" }",
    ),
    (
        "rustket/src/screens/admin/guard.rs",
        ".placeholder",
        "if password { \"\" } else { \"123456\" }",
    ),
    (
        "rustket/src/screens/admin/integrations.rs",
        "pick_list",
        "OutgoingEvent::ALL.map(Event)",
    ),
    (
        "rustket/src/screens/admin/integrations.rs",
        "pick_list",
        "DELAYS",
    ),
    (
        "rustket/src/screens/admin/settings/widgets.rs",
        "pick_list",
        "TimeUnit::ALL.map(Unit)",
    ),
    (
        "rustket/src/screens/admin/statuses.rs",
        "pick_list",
        "KINDS",
    ),
    ("rustket/src/screens/login.rs", ".placeholder", "user_ph"),
    (
        "rustket/src/screens/login.rs",
        ".placeholder",
        "if tf.method == TwoFactorMethod::Password { String::new() } \
         else { \"123456\".to_owned() }",
    ),
    (
        "rustket/src/screens/settings/notifications.rs",
        ".label",
        "weekday_label(wd)",
    ),
    (
        "rustket/src/screens/settings/sidebar.rs",
        ".label",
        "t!(ty.i18n_key()).into_owned()",
    ),
    (
        "rustket/src/screens/settings/sidebar.rs",
        ".placeholder",
        "t!(c.i18n_key())",
    ),
    ("rustket/src/search/view.rs", "text_input", "&placeholder"),
];

/// What is drawn as people wrote it, with the direction marks a label loses:
/// file, call, argument. No name, title or link belongs here: a mark at the
/// start of a line turns the whole line.
const PROSE: &[(&str, &str, &str)] = &[
    (
        "rustket/src/room/render/attachments.rs",
        "prose",
        "cx.take(short).to_owned()",
    ),
    (
        "rustket/src/screens/admin/moderation.rs",
        "prose",
        "part.to_owned()",
    ),
    ("rustket/src/later/view.rs", "prose", "line"),
    ("rustket/src/room/panel.rs", "prose_line", "title"),
    ("rustket/src/inbox/view.rs", "prose_line", "title"),
    ("rustket/src/inbox/view.rs", "prose", "place"),
    (
        "rustket-ui/src/widget/sidebar.rs",
        "prose_line",
        "p.title.clone()",
    ),
    (
        "rustket-ui/src/widget/clamp.rs",
        "prose_line",
        "tail_text(&state.text, at, info.rtl)",
    ),
    ("rustket/src/room/header.rs", "prose_line", "text_"),
    ("rustket/src/room/composer/edits.rs", "prose_line", "first"),
    (
        "rustket/src/room/panel/user_info.rs",
        "prose",
        "status_text.unwrap_or_else(|| common::status_label(status))",
    ),
    (
        "rustket-ui/src/widget/sidebar.rs",
        "prose_line",
        "p.subtitle.clone().unwrap_or_default()",
    ),
    (
        "rustket/src/dialogs/create_room.rs",
        "prose",
        "excerpt.as_str()",
    ),
    (
        "rustket/src/drafts/missed.rs",
        "prose",
        "it.preview.clone()",
    ),
    (
        "rustket/src/drafts/view.rs",
        "prose",
        "preview(&m.msg, PREVIEW_CHARS)",
    ),
    (
        "rustket/src/drafts/view.rs",
        "prose",
        "preview(text_, PREVIEW_CHARS)",
    ),
    ("rustket/src/omnichannel/canned.rs", "prose_line", "first"),
    (
        "rustket/src/omnichannel/panel/canned.rs",
        "prose",
        "r.text.clone()",
    ),
    // Another function of that name: nothing is drawn here.
    ("rustket/src/room/composer/text.rs", "clamp", "text"),
    ("rustket/src/room/composer/view.rs", "prose_line", "detail"),
    ("rustket/src/room/header.rs", "prose_line", "line"),
    ("rustket/src/room/header.rs", "prose_line", "one_line"),
    ("rustket/src/room/panel/common.rs", "prose", "s.to_owned()"),
    (
        "rustket/src/room/panel/messages.rs",
        "clamp",
        "thread_preview(ws, m, use_real, ctx.prefs.clock_24h)",
    ),
    ("rustket/src/room/timeline/dialogs.rs", "prose", "excerpt"),
    (
        "rustket/src/room/timeline/poll_card.rs",
        "prose",
        "option.clone()",
    ),
    (
        "rustket/src/room/timeline/poll_card.rs",
        "prose",
        "p.question.clone()",
    ),
    ("rustket/src/room/timeline/row.rs", "prose_line", "label"),
    ("rustket/src/screens/directory.rs", "prose_line", "s"),
    (
        "rustket/src/uikit/text.rs",
        "prose",
        "env.take(&s).to_owned()",
    ),
];

/// The functions that draw it.
const PROSE_CALLS: [&str; 3] = ["prose", "prose_line", "clamp"];

/// The one module that takes `t!` from `rust_i18n`: its own cleans what
/// stands in a sentence.
const SENTENCES: &str = "rustket/src/i18n.rs";

/// The end of the string, character or comment that starts at `i`, if one
/// does, and whether it is a comment.
fn opaque(s: &str, i: usize) -> Option<(usize, bool)> {
    let rest = &s[i..];
    let word_before = s[..i]
        .chars()
        .next_back()
        .is_some_and(|c| c.is_alphanumeric() || c == '_');
    if rest.starts_with("//") {
        return Some((rest.find('\n').map_or(s.len(), |n| i + n), true));
    }
    if rest.starts_with("/*") {
        return Some((rest.find("*/").map_or(s.len(), |n| i + n + 2), true));
    }
    if rest.starts_with('r') && !word_before {
        let hashes = rest[1..].bytes().take_while(|b| *b == b'#').count();
        if rest[1 + hashes..].starts_with('"') {
            let open = 2 + hashes;
            let end = format!("\"{}", "#".repeat(hashes));
            return Some((
                i + open + rest[open..].find(&end).unwrap() + end.len(),
                false,
            ));
        }
    }
    if rest.starts_with('"') {
        let mut escaped = false;
        for (n, c) in rest.char_indices().skip(1) {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => return Some((i + n + 1, false)),
                _ => {}
            }
        }
    }
    // A character, not a lifetime.
    if let Some(inner) = rest.strip_prefix('\'') {
        let mut chars = inner.char_indices();
        let (_, first) = chars.next()?;
        if first == '\\' {
            let (after, _) = chars.next()?;
            let from = after + 1;
            return Some((i + 1 + from + inner[from..].find('\'')? + 1, false));
        }
        if let Some((n, '\'')) = chars.next() {
            return Some((i + 1 + n + 1, false));
        }
    }
    None
}

/// `s` without comments; with `strings` false, without the contents of
/// strings and characters too.
fn code(s: &str, strings: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(c) = s[i..].chars().next() {
        match opaque(s, i) {
            Some((end, comment)) => {
                if !comment && strings {
                    out.push_str(&s[i..end]);
                } else if !comment {
                    out.push_str("\"\"");
                }
                i = end;
            }
            None => {
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

/// The arguments of the call whose bracket opened just before `from`, each on
/// one line.
fn arguments(s: &str, from: usize) -> Vec<String> {
    let (mut depth, mut start, mut i) = (0, from, from);
    let mut out = Vec::new();
    while let Some(c) = s[i..].chars().next() {
        if let Some((end, _)) = opaque(s, i) {
            i = end;
            continue;
        }
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' if depth == 0 => break,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += c.len_utf8();
    }
    out.push(&s[start..i]);
    out.iter()
        .map(|a| a.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|a| !a.is_empty())
        .collect()
}

/// A literal, or `t!` of a literal key without arguments.
fn is_constant(arg: &str) -> bool {
    let a = arg.trim_start_matches('&');
    let a = [".into_owned()", ".to_string()"]
        .iter()
        .find_map(|end| a.strip_suffix(end))
        .unwrap_or(a);
    let a = a
        .strip_prefix("t!(")
        .and_then(|a| a.strip_suffix(')'))
        .map_or(a, |a| a.trim().trim_end_matches(',').trim());
    a.starts_with('"') && opaque(a, 0) == Some((a.len(), false))
}

/// The full paths a `use` of `tree` brings in, with the name each gets.
fn imports(tree: &str, before: &str, out: &mut Vec<(String, String)>) {
    let tree = tree.trim();
    if let Some(open) = tree.find('{') {
        let head = format!("{before}{}", tree[..open].trim());
        for part in arguments(tree, open + 1) {
            imports(&part, &head, out);
        }
        return;
    }
    let (path, name) = match tree.split_once(" as ") {
        Some((p, n)) => (p.trim(), Some(n.trim().to_owned())),
        None => (tree, None),
    };
    let full = format!("{before}{path}").replace(char::is_whitespace, "");
    let full = full.trim_start_matches("::");
    let full = full.strip_suffix("::self").unwrap_or(full).to_owned();
    let name = name.unwrap_or_else(|| full.rsplit("::").next().unwrap().to_owned());
    out.push((name, full));
}

fn is_name(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Every path of two or more parts in `s` (`a::b::c`).
fn paths(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut now = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if is_name(c) {
            now.push(c);
        } else if c == ':' && chars.peek() == Some(&':') {
            chars.next();
            now.push_str("::");
        } else {
            if now.contains("::") {
                out.push(std::mem::take(&mut now));
            }
            now.clear();
        }
    }
    if now.contains("::") {
        out.push(now);
    }
    out
}

/// Whether the full path `p` names a text widget of iced, its module, or
/// everything of a module that holds one.
fn takes_text(p: &str) -> bool {
    if HARMLESS.contains(&p) {
        return false;
    }
    let mut parts = p.split("::");
    if !matches!(parts.next(), Some("iced" | "iced_widget" | "iced_core")) {
        return false;
    }
    let parts: Vec<&str> = parts.collect();
    let widgets = p.starts_with("iced_widget") || parts.contains(&"widget");
    match parts.last() {
        Some(&"*") => return widgets || parts.len() == 1,
        None => return true,
        _ => {}
    }
    if widgets {
        // `widget::text_input`, `widget::text_editor::Content`… are others.
        parts.iter().any(|x| DRAWS.contains(x))
    } else {
        // `advanced::text` is the renderer's side; its `Text` is what a
        // widget of one's own hands to it.
        parts.contains(&"Text") || parts == ["advanced"]
    }
}

/// Whether the full path `p` names the `t!` that cleans nothing.
fn takes_sentence(p: &str) -> bool {
    matches!(p, "rust_i18n" | "rust_i18n::t" | "rust_i18n::*")
}

/// What `source` takes of iced's texts: the imports and paths.
fn taken(source: &str) -> Vec<String> {
    taken_by(source, takes_text)
}

/// The imports of `source` (name, full path) and its code without them.
fn uses(source: &str) -> (Vec<(String, String)>, String) {
    let s = code(source, false);
    let mut names = Vec::new();
    let mut rest = String::new();
    let mut from = 0;
    while let Some(n) = s[from..].find("use ") {
        let at = from + n;
        let starts = !s[..at].chars().next_back().is_some_and(is_name);
        let end = s[at..].find(';').map(|e| at + e);
        match end {
            Some(end) if starts => {
                imports(&s[at + 4..end], "", &mut names);
                rest.push_str(&s[from..at]);
                from = end + 1;
            }
            _ => {
                rest.push_str(&s[from..at + 4]);
                from = at + 4;
            }
        }
    }
    rest.push_str(&s[from..]);
    (names, rest)
}

/// The uses of [`PROSE_CALLS`] that are no plain call, which
/// [`first_arguments`] does not see: under another name, or handed over as a
/// function (`clamp` is a method of numbers too, so only its import counts).
fn unseen_prose(source: &str) -> Vec<String> {
    let (names, rest) = uses(source);
    let mut out: Vec<String> = names
        .into_iter()
        .filter(|(name, full)| {
            let last = full.rsplit("::").next().unwrap();
            PROSE_CALLS.contains(&last) && name != last
        })
        .map(|(name, full)| format!("{full} as {name}"))
        .collect();
    for call in &PROSE_CALLS[..2] {
        for (at, _) in rest.match_indices(call) {
            let before = &rest[..at];
            let after = &rest[at + call.len()..];
            let part = before.chars().next_back().is_some_and(is_name)
                || after.chars().next().is_some_and(is_name);
            if !part && !before.ends_with("fn ") && !after.trim_start().starts_with('(') {
                out.push((*call).to_owned());
            }
        }
    }
    out
}

/// The imports and paths of `source` that `takes` names.
fn taken_by(source: &str, takes: fn(&str) -> bool) -> Vec<String> {
    let (names, rest) = uses(source);
    let mut out: Vec<String> = names
        .iter()
        .map(|(_, full)| full.clone())
        .filter(|p| takes(p))
        .collect();
    let known: HashMap<&str, &str> = names
        .iter()
        .map(|(n, full)| (n.as_str(), full.as_str()))
        .collect();
    for p in paths(&rest) {
        let p = p.trim_start_matches("::");
        let (head, tail) = p.split_once("::").unwrap_or((p, ""));
        let full = match known.get(head) {
            Some(full) => format!("{full}::{tail}"),
            None => p.to_owned(),
        };
        if takes(full.trim_end_matches("::")) {
            out.push(full);
        }
    }
    out
}

/// The strings `source` hands to widgets of iced that draw them, but for
/// constants: `(call, argument)`.
fn handed_over(source: &str) -> Vec<(&'static str, String)> {
    const CALLS: [&str; 6] = [
        ".label",
        ".placeholder",
        "pick_list",
        "combo_box",
        "radio",
        "text_input",
    ];
    first_arguments(source, &CALLS)
}

/// The first argument of each of `calls` in `source`, but for constants.
fn first_arguments(source: &str, calls: &[&'static str]) -> Vec<(&'static str, String)> {
    let s = code(source, true);
    let mut out = Vec::new();
    for &call in calls {
        let mut from = 0;
        while let Some(n) = s[from..].find(call) {
            let at = from + n;
            from = at + call.len();
            let before = s[..at].chars().next_back();
            let whole = call.starts_with('.') || !before.is_some_and(|c| is_name(c) || c == '.');
            let open = s[from..].trim_start();
            if !whole || !open.starts_with('(') || s[..at].ends_with("fn ") {
                continue;
            }
            let args = arguments(&s, s.len() - open.len() + 1);
            // The label of `radio` is its first argument, the entries of a
            // list and the placeholder of an input as well.
            if let Some(a) = args.first()
                && !is_constant(a)
            {
                out.push((call, a.clone()));
            }
        }
    }
    out
}

/// The `.rs` files of the two crates that draw, by their path from `crates/`
/// with `/` between the parts.
fn sources() -> Vec<(String, String)> {
    fn walk(dir: &Path, name: &str, out: &mut Vec<(String, String)>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            let name = format!("{name}/{}", p.file_name().unwrap().to_str().unwrap());
            if p.is_dir() {
                walk(&p, &name, out);
            } else if name.ends_with(".rs") {
                let text = std::fs::read_to_string(&p).unwrap();
                out.push((name, text.replace("\r\n", "\n")));
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut out = Vec::new();
    for c in ["rustket", "rustket-ui"] {
        walk(&crates.join(c).join("src"), &format!("{c}/src"), &mut out);
    }
    out
}

/// `calls` are exactly those of `table`; `advice` for one that is not.
fn listed(
    calls: &HashSet<(String, &'static str, String)>,
    table: &[(&str, &'static str, &str)],
    advice: &str,
) {
    let table: HashSet<_> = table
        .iter()
        .map(|(f, c, a)| ((*f).to_owned(), *c, (*a).to_owned()))
        .collect();
    let new: Vec<_> = calls.difference(&table).collect();
    assert!(new.is_empty(), "{advice}: {new:#?}");
    let gone: Vec<_> = table.difference(calls).collect();
    assert!(gone.is_empty(), "no longer in the sources: {gone:#?}");
}

/// An editor with iced's own wrapping hides the end of a long word, and what
/// is typed there.
#[test]
fn every_editor_is_a_multiline() {
    let made: Vec<_> = sources()
        .into_iter()
        .filter(|(name, _)| name != "rustket/src/drawn_sources.rs")
        .flat_map(|(name, text)| {
            let calls = first_arguments(&text, &EDITORS);
            calls.into_iter().map(move |(call, _)| (name.clone(), call))
        })
        .collect();
    assert_eq!(
        made,
        [(EDITOR_HOME.to_owned(), "TextEditor::new")],
        "take `rustket_ui::widget::multiline`"
    );
    for source in [
        "iced::widget::text_editor(&c)",
        "TextEditor::new(c)",
        "text_editor::TextEditor::new(&c)",
    ] {
        assert_eq!(first_arguments(source, &EDITORS).len(), 1, "{source}");
    }
    let content = "text_editor::Content::with_text(&c)";
    assert_eq!(first_arguments(content, &EDITORS), []);
}

/// A text drawn past `rustket_ui::widget::text` is drawn as a member wrote
/// it, with characters that turn a line's direction.
#[test]
fn no_module_takes_text_from_iced() {
    let sources = sources();
    assert!(sources.len() > 250, "{}", sources.len());
    let mut wrong = Vec::new();
    let mut found = HashSet::new();
    let mut calls = HashSet::new();
    let mut prose = HashSet::new();
    for (name, text) in &sources {
        if name != HOME {
            for p in taken(text) {
                let own = (name.as_str(), p.as_str());
                if OWN_WIDGETS.contains(&own) {
                    found.insert(own.0.to_owned());
                } else {
                    wrong.push(format!("{name}: {p}"));
                }
            }
        }
        if name != SENTENCES {
            for p in taken_by(text, takes_sentence) {
                wrong.push(format!("{name}: {p} (take crate::i18n::t)"));
            }
        }
        // This file calls them with samples, as the tests of their own crate.
        if name != "rustket/src/drawn_sources.rs" {
            let text = match name.starts_with("rustket-ui/") {
                true => text.split("mod tests {").next().unwrap(),
                false => text,
            };
            for (call, arg) in first_arguments(text, &PROSE_CALLS) {
                prose.insert((name.clone(), call, arg));
            }
            for used in unseen_prose(text) {
                wrong.push(format!("{name}: {used} (call it by its own name)"));
            }
        }
        // The examples of the rule itself, below.
        if name != "rustket/src/drawn_sources.rs" {
            for (call, arg) in handed_over(text) {
                calls.insert((name.clone(), call, arg));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "take these from rustket_ui::widget (`text`, `rich_text`, `text::…`): {wrong:#?}"
    );
    assert_eq!(found.len(), OWN_WIDGETS.len(), "{found:?}");
    listed(
        &calls,
        DRAWN_BY_ICED,
        "iced draws these itself: clean what a member or a server can write \
         with `shown_label`, then list them in DRAWN_BY_ICED",
    );
    listed(
        &prose,
        PROSE,
        "these keep their direction marks: a name, a title or a link goes \
         through `text` or `ellipsis`; list what people wrote in PROSE",
    );
}

/// The walk sees iced's texts in every way of writing them.
#[test]
fn the_walk_sees_every_way_to_iced_s_text() {
    for bad in [
        "use iced::widget::text;",
        "use iced::widget::{column, text};",
        "use iced::{Element, widget::{row, text::{self, Wrapping}}};",
        "use iced::widget::text as label;",
        "use iced::widget::{Text, row};",
        "use iced::widget::rich_text;",
        "use iced::widget::*;",
        "use iced::*;",
        "use iced as i;",
        "use iced_widget::text;",
        "use iced::advanced::widget::{Tree, text::Text};",
        "use iced::advanced::text::Text;",
        "pub use iced::widget::{\n    text, // a comment\n    row,\n};",
        "use iced::widget;\nfn f() { widget::text(x) }",
        "use iced::widget as w;\nfn f() { w::text(x) }",
        "use iced::advanced;\nfn f() { advanced::widget::Text::new(x) }",
        "fn f() { iced::widget::text(x) }",
        "fn f() { ::iced::widget::Text::new(x) }",
        "fn f() { iced::widget::text!(\"{x}\") }",
        "type T<'a> = iced::widget::text::Rich<'a, ()>;",
        "macro_rules! t { ($x:expr) => { iced::widget::text($x) } }",
    ] {
        assert!(!taken(bad).is_empty(), "{bad}");
    }
    for good in [
        "use iced::widget::{column, text_input, text_editor};",
        "use iced::widget::text_input;",
        "use iced::advanced::text::{Paragraph as _, Renderer};",
        "use rustket_ui::widget::text;\nfn f() { text(x) }",
        "use rustket_ui::widget::{self, text::{Rich, Span}};\nfn f() { widget::text(x) }",
        "// use iced::widget::text;\nfn f() { g(\"iced::widget::text\") }",
    ] {
        assert_eq!(taken(good), Vec::<String>::new(), "{good}");
    }
    for (source, bad) in [
        ("use rust_i18n::t;", true),
        ("use rust_i18n::{locale, t};", true),
        ("fn f() { rust_i18n::t!(\"a.b\") }", true),
        ("fn f() { ::rust_i18n::t!(\"a.b\") }", true),
        ("use crate::i18n::t;\nfn f() { t!(\"a.b\") }", false),
        (
            "rust_i18n::i18n!(\"locales\");\nfn f() { rust_i18n::locale() }",
            false,
        ),
    ] {
        assert_eq!(
            !taken_by(source, takes_sentence).is_empty(),
            bad,
            "{source}"
        );
    }
    for (source, bad) in [
        ("use rustket_ui::widget::{prose as p, text};", 1),
        ("use rustket_ui::widget::clamp as c;", 1),
        ("fn f() { names.map(widget::prose) }", 1),
        (
            "use rustket_ui::widget::{clamp, prose};\nfn f() { prose(x); n.clamp(0, 1); prosecute }",
            0,
        ),
    ] {
        assert_eq!(unseen_prose(source).len(), bad, "{source}");
    }
    assert_eq!(
        first_arguments("prose(topic).size(1); x.prose(y); ellipsis(z)", &["prose"]),
        [("prose", "topic".to_owned())]
    );
    assert_eq!(
        handed_over("f().label(name).size(1); checkbox(on).label(t!(\"a.b\").into_owned())"),
        [(".label", "name".to_owned())]
    );
    assert_eq!(
        handed_over("text_input(&t!(\"a.b\", room = room), v); text_input(\"\", v)"),
        [("text_input", "&t!(\"a.b\", room = room)".to_owned())]
    );
    assert_eq!(
        handed_over("pick_list(vec![a, b], Some(x), M); /* .label(x) */ '\"'; .placeholder(p)"),
        [
            (".placeholder", "p".to_owned()),
            ("pick_list", "vec![a, b]".to_owned())
        ]
    );
}

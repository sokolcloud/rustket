//! The walk (design §3.3.2): one pass that checks the identifiers, removes
//! unknown keys, bounds structures and strings by their rules, then the
//! budget pass in the table's order (§3.3.4), and the weight (§3.3.3).
//!
//! The pass reads a [`Src`]: an owned value it moves from (strings are cut in
//! their own buffer) or a borrowed one it copies the kept parts of. Both go
//! through the same code, so both front ends give equal results. The walk
//! recurses only along the tables (attachments at most four levels deep);
//! raw values and `md` trees are measured iteratively and never descended.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Map, Value};

use super::text::{self, ELLIPSIS};
use super::{
    Class, Elem, Fixed, Flag, ID_ENTRY_COST, Keep, ListRule, MAP_NODE_COST, MAX_FIXED, MAX_ID,
    MAX_LABEL, MAX_URL, MAX_USERNAME, MAX_VALUE_DEPTH, Mark, Note, Over, PREVIEW_META_KEYS,
    Profile, Refused, Rule, Short, Slot, Table, VALUE_COST,
};

/// Attachment levels kept (the top level is 1).
pub(super) const MAX_ATTACHMENT_DEPTH: usize = 4;
/// Attachments kept per list.
pub(super) const MAX_ATTACHMENTS_PER_LEVEL: usize = 128;
/// Attachments kept in one record.
pub(super) const MAX_ATTACHMENTS: usize = 512;
/// Reaction keys kept.
pub(super) const MAX_REACTION_KEYS: usize = 256;
/// Usernames kept per reaction (the tail).
pub(super) const MAX_REACTION_USERS: usize = 10_000;
/// `urls[].meta` entries kept.
pub(super) const MAX_META_ENTRIES: usize = 32;
/// Bytes of an `AttachmentField.value` string.
pub(super) const MAX_FIELD_VALUE: usize = 16 * 1024;
/// Characters of plain text read from an `md` tree for its preview
/// ([`Class::MdPreview`]): what the desktop's room-list preview reads
/// (`PREVIEW_SOURCE_CHARS` in `rustket-core/src/room_list.rs`).
pub(super) const PREVIEW_SOURCE_CHARS: usize = 8192;

/// A value the walk reads: owned (moved from) or borrowed (copied from).
pub(crate) enum Src<'a> {
    Own(Value),
    Ref(&'a Value),
}

enum Fields<'a> {
    Own(serde_json::map::IntoIter),
    Ref(serde_json::map::Iter<'a>),
    None,
}

impl<'a> Iterator for Fields<'a> {
    type Item = (Cow<'a, str>, Src<'a>);
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Own(i) => i.next().map(|(k, v)| (Cow::Owned(k), Src::Own(v))),
            Self::Ref(i) => i
                .next()
                .map(|(k, v)| (Cow::Borrowed(k.as_str()), Src::Ref(v))),
            Self::None => None,
        }
    }
}

enum Items<'a> {
    Own(std::vec::IntoIter<Value>),
    Ref(std::slice::Iter<'a, Value>),
    None,
}

impl<'a> Iterator for Items<'a> {
    type Item = Src<'a>;
    fn next(&mut self) -> Option<Src<'a>> {
        match self {
            Self::Own(i) => i.next().map(Src::Own),
            Self::Ref(i) => i.next().map(Src::Ref),
            Self::None => None,
        }
    }
}

impl DoubleEndedIterator for Items<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        match self {
            Self::Own(i) => i.next_back().map(Src::Own),
            Self::Ref(i) => i.next_back().map(Src::Ref),
            Self::None => None,
        }
    }
}

impl<'a> Src<'a> {
    fn get(&self) -> &Value {
        match self {
            Self::Own(v) => v,
            Self::Ref(v) => v,
        }
    }

    fn into_value(self) -> Value {
        match self {
            Self::Own(v) => v,
            Self::Ref(v) => v.clone(),
        }
    }

    fn into_fields(self) -> Fields<'a> {
        match self {
            Self::Own(Value::Object(m)) => Fields::Own(m.into_iter()),
            Self::Ref(Value::Object(m)) => Fields::Ref(m.iter()),
            _ => Fields::None,
        }
    }

    fn into_items(self) -> Items<'a> {
        match self {
            Self::Own(Value::Array(a)) => Items::Own(a.into_iter()),
            Self::Ref(Value::Array(a)) => Items::Ref(a.iter()),
            _ => Items::None,
        }
    }

    /// The string cut at `at` (a char boundary) with `tail`; anything else as it is.
    fn into_cut(self, at: usize, tail: Option<char>) -> Value {
        match self {
            Self::Own(Value::String(mut s)) => {
                text::cut_owned(&mut s, at, tail);
                Value::String(s)
            }
            Self::Ref(Value::String(s)) => Value::String(text::cut_copy(s, at, tail)),
            other => other.into_value(),
        }
    }

    /// The entries of an array, each to be taken once by index.
    fn into_slots(self) -> Slots<'a> {
        match self {
            Self::Own(Value::Array(a)) => Slots::Own(a),
            Self::Ref(Value::Array(a)) => Slots::Ref(a),
            _ => Slots::Own(Vec::new()),
        }
    }

    /// The entries at `idx` (ascending) of an array.
    fn into_selected(self, idx: &[usize]) -> Vec<Value> {
        match self {
            Self::Own(Value::Array(a)) => {
                let mut want = idx.iter().peekable();
                a.into_iter()
                    .enumerate()
                    .filter_map(|(i, v)| {
                        (want.peek() == Some(&&i)).then(|| {
                            want.next();
                            v
                        })
                    })
                    .collect()
            }
            Self::Ref(Value::Array(a)) => idx.iter().filter_map(|i| a.get(*i).cloned()).collect(),
            _ => Vec::new(),
        }
    }
}

enum Slots<'a> {
    Own(Vec<Value>),
    Ref(&'a [Value]),
}

impl<'a> Slots<'a> {
    fn take(&mut self, i: usize) -> Src<'a> {
        match self {
            Self::Own(a) => Src::Own(a.get_mut(i).map(std::mem::take).unwrap_or_default()),
            Self::Ref(a) => Src::Ref(a.get(i).unwrap_or(&Value::Null)),
        }
    }
}

/// Step 1: the identifiers that place the record (rules with [`Over::Refuse`]).
/// Absent is not refused (the model takes its default); `null` is refused
/// where the model refuses it too.
pub(crate) fn check_ids(v: &Value, t: &Table) -> Result<(), Refused> {
    let Some(o) = v.as_object() else {
        return Ok(());
    };
    for r in t.rules.iter().filter(|r| r.over == Over::Refuse) {
        match o.get(r.key) {
            None => {}
            Some(Value::Null) if r.slot != Slot::Req => {}
            Some(Value::String(s)) if s.len() <= r.bound => {}
            Some(Value::String(s)) => {
                return Err(Refused {
                    field: r.key,
                    len: Some(s.len()),
                });
            }
            Some(_) => {
                return Err(Refused {
                    field: r.key,
                    len: None,
                });
            }
        }
    }
    Ok(())
}

/// A value that the model rejects in this slot as it rejects `v`, without
/// `v`'s content (a wrong-typed field of the record itself).
fn surrogate(r: &Rule, v: &Value) -> Value {
    match (v, r.class) {
        (Value::Null, _) => Value::Null,
        (_, Class::Fixed(Fixed::Bool)) => Value::String(String::new()),
        _ => Value::Bool(false),
    }
}

/// Whether the model accepts `v` (not `null`) in slot `r`, deep through
/// strict nested objects and lists, so a lenient container can drop what its
/// model would skip.
fn fits(v: &Value, r: &Rule) -> bool {
    if r.slot == Slot::Any {
        return true;
    }
    match r.class {
        Class::Id
        | Class::Username
        | Class::KeyId
        | Class::Token
        | Class::Url
        | Class::NameList
        | Class::Key
        | Class::Blob
        | Class::Label
        | Class::LabelBytes
        | Class::Prose
        | Class::Text => v.is_string(),
        Class::Md | Class::MdPreview | Class::Attachments(_) => v.is_array(),
        Class::Value | Class::Exempt | Class::FieldValue | Class::Fixed(Fixed::Date) => true,
        Class::Fixed(Fixed::Bool) => v.is_boolean(),
        Class::Fixed(Fixed::UInt) => v.is_u64(),
        Class::Fixed(Fixed::U32) => v.as_u64().is_some_and(|n| n <= u64::from(u32::MAX)),
        Class::Fixed(Fixed::Int) => v.is_i64(),
        Class::Fixed(Fixed::Float) => v.is_number(),
        Class::Record(_) => v.is_object(),
        Class::Object(t) => valid_object(v, t),
        Class::List(l) => match v.as_array() {
            None => false,
            Some(_) if r.slot == Slot::Lenient => true,
            Some(a) => a.iter().all(|x| elem_fits(x, &l.elem)),
        },
        Class::Reactions(_) | Class::UrlMeta => v.is_object(),
    }
}

fn elem_fits(v: &Value, e: &Elem) -> bool {
    match e {
        Elem::Str(..) => v.is_string(),
        Elem::Object(t) => valid_object(v, t),
    }
}

/// Whether the model of table `t` accepts the object `v` (its strict fields).
fn valid_object(v: &Value, t: &Table) -> bool {
    let Some(o) = v.as_object() else {
        return false;
    };
    t.rules
        .iter()
        .filter(|r| matches!(r.slot, Slot::Opt | Slot::Req))
        .all(|r| match o.get(r.key) {
            None => true,
            Some(Value::Null) => r.slot == Slot::Opt,
            Some(x) => fits(x, r),
        })
}

/// A reaction entry its model accepts (`usernames: Vec<String>`,
/// `names: Option<Vec<String>>`).
fn reaction_valid(v: &Value) -> bool {
    let Some(o) = v.as_object() else {
        return false;
    };
    let strings = |x: &Value| x.as_array().is_some_and(|a| a.iter().all(Value::is_string));
    o.get("usernames").is_none_or(strings)
        && o.get("names").is_none_or(|n| n.is_null() || strings(n))
}

/// Approximate JSON text size of `v`, read until it passes `limit` or `v`
/// is deeper than `max_depth`; `None` then. A string or a key counts the
/// bytes it holds, not its JSON text: a character JSON escapes is one byte
/// here and up to six in text, so a value within `limit` can serialize to
/// about six times as much (what is held, and weighed, is `limit`).
pub(super) fn json_size(v: &Value, limit: usize, max_depth: usize) -> Option<usize> {
    json_size_peak(v, limit, max_depth).0
}

/// [`json_size`], and the most entries its stack held.
pub(super) fn json_size_peak(v: &Value, limit: usize, max_depth: usize) -> (Option<usize>, usize) {
    let mut size = 0usize;
    let mut stack = vec![(v, 1usize)];
    let mut peak = stack.len();
    while let Some((v, depth)) = stack.pop() {
        if depth > max_depth {
            return (None, peak);
        }
        let add = match v {
            Value::Null | Value::Bool(_) => 5,
            Value::Number(_) => 20,
            Value::String(s) => s.len().saturating_add(2),
            // Each entry adds at least 3 (a separator and its shortest
            // value), each object entry 6 and its key: past the limit
            // before the entries are held.
            Value::Array(a) => {
                if size.saturating_add(a.len().saturating_mul(3)) >= limit {
                    return (None, peak);
                }
                stack.extend(a.iter().map(|c| (c, depth + 1)));
                2 + a.len()
            }
            Value::Object(o) => {
                if size.saturating_add(o.len().saturating_mul(6)) >= limit {
                    return (None, peak);
                }
                for (k, c) in o {
                    size = size.saturating_add(k.len() + 4);
                    stack.push((c, depth + 1));
                }
                2
            }
        };
        peak = peak.max(stack.len());
        size = size.saturating_add(add);
        if size > limit {
            return (None, peak);
        }
    }
    (Some(size), peak)
}

/// Weight of a value: string and key bytes plus [`VALUE_COST`] per value.
pub(crate) fn weight(v: &Value) -> u64 {
    let mut w = 0u64;
    let mut stack = vec![v];
    while let Some(v) = stack.pop() {
        match v {
            Value::String(s) => w += node_weight(s.len()),
            Value::Array(a) => {
                w += node_weight(0);
                stack.extend(a);
            }
            Value::Object(o) => {
                w += node_weight(0);
                for (k, c) in o {
                    w += key_weight(k.len());
                    stack.push(c);
                }
            }
            _ => w += node_weight(0),
        }
    }
    w
}

/// [`MAP_NODE_COST`] for every object of `v` that has an entry.
pub(crate) fn map_nodes(v: &Value) -> u64 {
    let mut n = 0u64;
    let mut stack = vec![v];
    while let Some(v) = stack.pop() {
        match v {
            Value::Array(a) => stack.extend(a),
            Value::Object(o) if !o.is_empty() => {
                n += 1;
                stack.extend(o.values());
            }
            _ => {}
        }
    }
    n * MAP_NODE_COST
}

/// What the field `key` adds to the cost of the walked record `v`: its share
/// of [`weigh_record`] and of [`raw_map_nodes`]; 0 without it.
pub(crate) fn field_cost(v: &Value, key: &str, t: &Table) -> u64 {
    match (v.get(key), t.rule(key)) {
        (Some(x), Some(r)) => field_weight(r, x).saturating_add(field_map_nodes(x, r.class)),
        _ => 0,
    }
}

/// What the fields of a walked record cost to keep beyond their weight, at
/// any depth of its tables: [`map_nodes`] of the values its model keeps raw,
/// and [`ID_ENTRY_COST`] for every field an object entry of an identifier
/// list can have (its weight counts the entry as one string).
pub(crate) fn raw_map_nodes(v: &Value, t: &Table) -> u64 {
    let field = |(k, x): (&String, &Value)| t.rule(k).map_or(0, |r| field_map_nodes(x, r.class));
    v.as_object().map_or(0, |o| o.iter().map(field).sum())
}

/// [`raw_map_nodes`] of the value `x` of one field.
fn field_map_nodes(x: &Value, class: Class) -> u64 {
    let nested = |v: &Value, t: &'static Table| match v {
        Value::Array(a) => a.iter().map(|x| raw_map_nodes(x, t)).sum(),
        _ => raw_map_nodes(v, t),
    };
    match class {
        Class::Value | Class::Exempt | Class::UrlMeta => map_nodes(x),
        Class::Object(t) | Class::Attachments(t) => nested(x, t),
        Class::List(ListRule {
            elem: Elem::Object(t),
            id_cost,
            ..
        }) => {
            let entries = x.as_array().map_or(0, Vec::len);
            let entry = if *id_cost {
                t.rules.len() * ID_ENTRY_COST
            } else {
                0
            };
            nested(x, t).saturating_add((entries * entry) as u64)
        }
        Class::Record(p) => nested(x, p.table),
        _ => 0,
    }
}

/// The part of [`weight`] one value adds apart from its children:
/// [`VALUE_COST`] plus the bytes of a string (0 for any other value).
pub(crate) const fn node_weight(string_len: usize) -> u64 {
    (VALUE_COST as u64).saturating_add(string_len as u64)
}

/// The part of [`weight`] an object key adds: its bytes.
pub(crate) const fn key_weight(key_len: usize) -> u64 {
    key_len as u64
}

/// Weight of one entry of an identifier list: [`ID_ENTRY_COST`] plus the
/// bytes of a string entry, or the bytes of an object entry's string values
/// (keys and other values count nothing: the walk keeps only the table's
/// string fields).
fn id_entry_weight(v: &Value) -> u64 {
    let bytes: usize = match v {
        Value::String(s) => s.len(),
        Value::Object(o) => o.values().filter_map(Value::as_str).map(str::len).sum(),
        _ => 0,
    };
    (bytes + ID_ENTRY_COST) as u64
}

fn reaction_weight(key: &str, v: &Value) -> u64 {
    let mut w = (key.len() + VALUE_COST) as u64;
    if let Some(o) = v.as_object() {
        for (k, list) in o {
            w += (k.len() + VALUE_COST) as u64;
            if let Some(a) = list.as_array() {
                w += a.iter().map(id_entry_weight).sum::<u64>();
            }
        }
    }
    w
}

fn entry_weight(l: &ListRule, v: &Value) -> u64 {
    if l.id_cost {
        id_entry_weight(v)
    } else {
        weight(v)
    }
}

/// Weight of the value of a top-level field under its rule.
fn field_weight(r: &Rule, v: &Value) -> u64 {
    let inner = match (r.class, v) {
        (Class::List(l), Value::Array(a)) if l.id_cost => {
            VALUE_COST as u64 + a.iter().map(id_entry_weight).sum::<u64>()
        }
        (Class::Reactions(_), Value::Object(o)) => {
            VALUE_COST as u64 + o.iter().map(|(k, x)| reaction_weight(k, x)).sum::<u64>()
        }
        _ => weight(v),
    };
    r.key.len() as u64 + inner
}

#[cfg(test)]
pub(super) fn field_weight_for_tests(r: &Rule, v: &Value) -> u64 {
    field_weight(r, v)
}

/// Weight of a walked record under its top table.
pub(crate) fn weigh_record(v: &Value, t: &Table) -> u32 {
    let w = match v.as_object() {
        Some(o) => {
            VALUE_COST as u64
                + o.iter()
                    .map(|(k, x)| match t.rule(k) {
                        Some(r) => field_weight(r, x),
                        None => k.len() as u64 + weight(x),
                    })
                    .sum::<u64>()
        }
        None => weight(v),
    };
    u32::try_from(w).unwrap_or(u32::MAX)
}

enum Out {
    /// The value, and whether it was cut (its rule's `drops` apply).
    Keep(Value, bool),
    Remove,
    DropEntry,
}

struct Walker {
    notes: Vec<Note>,
    /// Attachments taken so far (pre-order).
    attachments: usize,
    /// Current attachment level (0 outside attachments).
    level: usize,
    /// Index of the top-level attachment being walked.
    top: Option<u32>,
    /// Original entry counts of lists with a total, by key.
    counts: Vec<(&'static str, u32)>,
    /// Original username counts of reactions, by key.
    reaction_counts: BTreeMap<String, u32>,
    /// The record is a direct message (`t` is `d`): the parts of a NAMELIST
    /// are usernames.
    dm: bool,
    /// Something of a known field was cut or dropped (for [`Profile::pruned`]).
    lost: bool,
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Walks a record whose identifiers passed [`check_ids`]: the bounded value,
/// the notes and the weight.
pub(crate) fn run(src: Src<'_>, p: &Profile) -> (Value, Vec<Note>, u32) {
    if !src.get().is_object() {
        // A record is an object (serde would read an array by position): the
        // model rejects the `null` that stands for anything else.
        return (Value::Null, Vec::new(), VALUE_COST as u32);
    }
    let mut w = Walker {
        notes: Vec::new(),
        attachments: 0,
        level: 0,
        top: None,
        counts: Vec::new(),
        reaction_counts: BTreeMap::new(),
        dm: src.get().get("t").and_then(Value::as_str) == Some("d"),
        lost: false,
    };
    let mut out = w.object(src, p.table).unwrap_or_default();
    w.budget(&mut out, p);
    if w.lost
        && let Some(f) = p.pruned
    {
        w.notes.push(Note::Flag(f));
    }
    let atts = out
        .get("attachments")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    w.notes
        .retain(|n| !matches!(n, Note::AttachmentCut(i) if *i as usize >= atts));
    let out = Value::Object(out);
    let weight = weigh_record(&out, p.table);
    (out, w.notes, weight)
}

impl Walker {
    fn note_mark(&mut self, mark: Option<Mark>, original_len: usize) {
        match mark {
            None => {}
            Some(Mark::TextCut) => self.notes.push(Note::TextCut(original_len as u64)),
            Some(Mark::AttachmentCut) => {
                if let Some(i) = self.top {
                    self.notes.push(Note::AttachmentCut(i));
                }
            }
            Some(Mark::Flag(f)) => self.notes.push(Note::Flag(f)),
        }
    }

    /// An object under table `t`; `None` when a rule drops the whole entry.
    fn object(&mut self, src: Src<'_>, t: &'static Table) -> Option<Map<String, Value>> {
        let notes = self.notes.len();
        let mut out = Map::new();
        let mut drops: Vec<&'static str> = Vec::new();
        for (k, v) in src.into_fields() {
            let Some(r) = t.rule(&k) else {
                continue;
            };
            match self.field(r, v) {
                Out::Keep(x, cut) => {
                    if cut && let Some(d) = r.drops {
                        drops.push(d);
                    }
                    out.insert(k.into_owned(), x);
                }
                Out::Remove => {}
                Out::DropEntry => {
                    self.notes.truncate(notes);
                    self.lost = true;
                    return None;
                }
            }
        }
        for d in drops {
            out.remove(d);
        }
        Some(out)
    }

    fn field(&mut self, r: &'static Rule, src: Src<'_>) -> Out {
        let v = src.get();
        if v.is_null() {
            return Out::Keep(Value::Null, false);
        }
        if !fits(v, r) {
            return match r.slot {
                Slot::Lenient => Out::Remove,
                // Only the record's own fields get here (lenient containers
                // drop what does not fit): the model rejects the record as before.
                _ => Out::Keep(surrogate(r, v), false),
            };
        }
        if r.omit {
            return Out::Remove;
        }
        match r.class {
            Class::Id
            | Class::Username
            | Class::KeyId
            | Class::Token
            | Class::Url
            | Class::NameList
            | Class::Key
            | Class::Blob => self.exact(r, src),
            Class::Label | Class::LabelBytes | Class::Prose | Class::Text => self.cut(r, src),
            Class::Md => {
                let kept = match src {
                    Src::Own(mut v) => crate::models::md::normalize(&mut v).then_some(v),
                    Src::Ref(v) => crate::models::md::normalized(v),
                };
                if kept.is_none() {
                    self.lost = true;
                    self.note_mark(r.mark, 0);
                }
                kept.map_or(Out::Remove, |v| Out::Keep(v, false))
            }
            Class::MdPreview => self.md_preview(r, src),
            Class::Record(p) => {
                // A refused nested record is absent (its field is lenient).
                if check_ids(v, p.table).is_err() {
                    self.lost = true;
                    return Out::Remove;
                }
                let (out, notes, _) = run(src, p);
                if !notes.is_empty() {
                    self.notes.push(Note::LastMessage(notes));
                }
                Out::Keep(out, false)
            }
            Class::Value => {
                if json_size(v, r.bound, MAX_VALUE_DEPTH).is_some() {
                    Out::Keep(src.into_value(), false)
                } else {
                    self.note_mark(r.mark, 0);
                    self.lost = true;
                    Out::Remove
                }
            }
            Class::Exempt => {
                if json_size(v, usize::MAX, MAX_VALUE_DEPTH).is_none() {
                    self.lost = true;
                    return Out::Remove;
                }
                Out::Keep(src.into_value(), false)
            }
            Class::Fixed(_) => {
                // No model reads a date, number or boolean that long.
                if json_size(v, MAX_FIXED, 4).is_none() {
                    self.lost = true;
                    return match r.slot {
                        Slot::Req => Out::Keep(surrogate(r, v), false),
                        Slot::Lenient | Slot::Opt | Slot::Any => Out::Remove,
                    };
                }
                Out::Keep(src.into_value(), false)
            }
            Class::Object(t) => match self.object(src, t) {
                Some(m) => Out::Keep(Value::Object(m), false),
                None => {
                    self.note_mark(r.mark, 0);
                    Out::Remove
                }
            },
            Class::List(l) => self.list(r, l, src),
            Class::Reactions(_) => self.reactions(src),
            Class::Attachments(t) => self.attachments(t, src),
            Class::UrlMeta => self.url_meta(src),
            Class::FieldValue => match v {
                Value::String(s) => match text::prose_cut(s, MAX_FIELD_VALUE) {
                    Some(at) => {
                        self.lost = true;
                        Out::Keep(src.into_cut(at, Some(ELLIPSIS)), true)
                    }
                    None => Out::Keep(src.into_value(), false),
                },
                Value::Number(_) | Value::Bool(_) => Out::Keep(src.into_value(), false),
                _ => {
                    self.lost = true;
                    Out::Remove
                }
            },
        }
    }

    /// Exact classes: kept whole or handled by `over`. A NAMELIST of a
    /// direct message is over when one of its comma-separated parts is over
    /// [`MAX_USERNAME`] (all or nothing).
    fn exact(&mut self, r: &'static Rule, src: Src<'_>) -> Out {
        // Another type in an `Any` slot (a model that reads any value, as
        // `AgentStatus`): its type kept, not its content.
        if !src.get().is_string() {
            return Out::Keep(surrogate(r, src.get()), false);
        }
        let s = src.get().as_str().unwrap_or_default();
        let len = s.len();
        let part_over = || {
            matches!(r.class, Class::NameList)
                && self.dm
                && s.split(',').any(|p| p.trim().len() > MAX_USERNAME)
        };
        if len <= r.bound && !part_over() {
            return Out::Keep(src.into_value(), false);
        }
        self.lost = true;
        self.note_mark(r.mark, len);
        match r.over {
            Over::Empty => Out::Keep(Value::String(String::new()), true),
            Over::DropEntry => Out::DropEntry,
            Over::CutChars(n) => {
                let at = src
                    .get()
                    .as_str()
                    .and_then(|s| text::char_index(s, n))
                    .unwrap_or(len);
                Out::Keep(src.into_cut(at, Some(ELLIPSIS)), true)
            }
            Over::Refuse | Over::Remove | Over::Cut => Out::Remove,
        }
    }

    /// Cut classes: LABEL, PROSE, TEXT.
    fn cut(&mut self, r: &'static Rule, src: Src<'_>) -> Out {
        let Some(s) = src.get().as_str() else {
            return Out::Keep(src.into_value(), false);
        };
        let (at, tail) = match r.class {
            Class::Label => (text::label_cut_chars(s, r.bound), Some(ELLIPSIS)),
            Class::LabelBytes => (text::label_cut_bytes(s, r.bound), Some(ELLIPSIS)),
            Class::Prose => (text::prose_cut(s, r.bound), Some(ELLIPSIS)),
            _ => (text::text_cut(s, r.bound), None),
        };
        let Some(at) = at else {
            return Out::Keep(src.into_value(), false);
        };
        let len = s.len();
        self.note_mark(r.mark, len);
        self.lost = true;
        Out::Keep(src.into_cut(at, tail), true)
    }

    /// The light `md` (design §3.3.5): the tree bounded by `md::normalize`
    /// and read once, as the model reads it, for the first
    /// [`PREVIEW_SOURCE_CHARS`] of its plain text, without the quote links in
    /// it (once it is cut to plain text they cannot be told from an address
    /// someone wrote); kept as one paragraph of one plain text holding the
    /// first `r.bound` characters of that text with whitespace runs as one
    /// space. An empty tree stays empty (the model then reads `msg`); a tree
    /// the model would drop is absent.
    fn md_preview(&mut self, r: &'static Rule, src: Src<'_>) -> Out {
        let tree = match src {
            Src::Own(mut v) => crate::models::md::normalize(&mut v).then_some(v),
            Src::Ref(v) => crate::models::md::normalized(v),
        };
        let Some(tree) = tree else {
            self.lost = true;
            return Out::Remove;
        };
        let Ok(root) = serde_json::from_value::<crate::models::md::Root>(tree) else {
            return Out::Remove;
        };
        if root.is_empty() {
            return Out::Keep(Value::Array(Vec::new()), false);
        }
        let raw = crate::models::md::to_preview_text(&root, PREVIEW_SOURCE_CHARS);
        let words = raw
            .split_whitespace()
            .enumerate()
            .flat_map(|(i, w)| (i > 0).then_some(' ').into_iter().chain(w.chars()));
        let mut text: String = words.take(r.bound).collect();
        // A cut after a space would not survive a second walk.
        text.truncate(text.trim_end().len());
        Out::Keep(
            serde_json::json!([{"type": "PARAGRAPH", "value": [{"type": "PLAIN_TEXT", "value": text}]}]),
            false,
        )
    }

    /// One list entry, `None` when it is dropped.
    fn entry(&mut self, e: &Elem, src: Src<'_>) -> Option<Value> {
        match e {
            Elem::Str(_, bound) => {
                let s = src.get().as_str()?;
                (s.len() <= *bound).then(|| src.into_value())
            }
            Elem::Object(t) => self.object(src, t).map(Value::Object),
        }
    }

    fn list(&mut self, r: &'static Rule, l: &'static ListRule, src: Src<'_>) -> Out {
        let all = src.get().as_array().map_or(&[][..], Vec::as_slice);
        let (n, valid) = (
            all.len(),
            all.iter().filter(|x| elem_fits(x, &l.elem)).count(),
        );
        // Per entry: whether dropping it is marked.
        let marked: Option<Vec<bool>> = l.shown.map(|shown| {
            all.iter()
                .map(|x| elem_fits(x, &l.elem) && shown(x))
                .collect()
        });
        let (at, kept) = match l.keep {
            Keep::Newest(key) => self.newest(l, key, src).into_iter().unzip(),
            Keep::Head | Keep::Tail => {
                // Indexes of the kept entries, needed only to mark by entry.
                let track = marked.is_some();
                let mut at = Vec::new();
                let mut kept = Vec::new();
                let items = src.into_items();
                let mut take = |w: &mut Self, i: usize, x: Src<'_>| {
                    if kept.len() < l.max
                        && elem_fits(x.get(), &l.elem)
                        && let Some(v) = w.entry(&l.elem, x)
                    {
                        if track {
                            at.push(i);
                        }
                        kept.push(v);
                    }
                    kept.len() < l.max
                };
                if l.keep == Keep::Head {
                    for (i, x) in items.enumerate() {
                        if !take(self, i, x) {
                            break;
                        }
                    }
                } else {
                    for (j, x) in items.rev().enumerate() {
                        if !take(self, n - 1 - j, x) {
                            break;
                        }
                    }
                    at.reverse();
                    kept.reverse();
                }
                (at, kept)
            }
        };
        let dropped = match marked {
            None => kept.len() < valid,
            Some(m) => {
                let mut kept_at = vec![false; n];
                for i in at {
                    kept_at[i] = true;
                }
                m.iter().zip(kept_at).any(|(m, k)| *m && !k)
            }
        };
        self.listed(r, l, valid, kept, dropped)
    }

    /// The entries of a [`Keep::Newest`] list that are kept, with their
    /// indexes, newest first.
    fn newest(&mut self, l: &'static ListRule, key: &str, src: Src<'_>) -> Vec<(usize, Value)> {
        let mut order: Vec<(usize, Option<crate::RcDate>)> = src
            .get()
            .as_array()
            .map(|a| {
                a.iter()
                    .enumerate()
                    .filter(|(_, x)| elem_fits(x, &l.elem))
                    .map(|(i, x)| {
                        let date = x.get(key).and_then(|d| crate::RcDate::deserialize(d).ok());
                        (i, date)
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Stable: among equal dates the earlier entry comes first.
        order.sort_by_key(|(_, date)| std::cmp::Reverse(*date));
        let mut slots = src.into_slots();
        let mut picked: Vec<(usize, Value)> = Vec::new();
        for (i, _) in order {
            if picked.len() == l.max {
                break;
            }
            if let Some(v) = self.entry(&l.elem, slots.take(i)) {
                picked.push((i, v));
            }
        }
        picked
    }

    /// The list's value and notes, `kept` of `valid` entries; `marked`: a
    /// dropped entry sets the list's mark.
    fn listed(
        &mut self,
        r: &'static Rule,
        l: &'static ListRule,
        valid: usize,
        kept: Vec<Value>,
        marked: bool,
    ) -> Out {
        self.lost |= kept.len() < valid;
        if let Some(t) = l.total {
            self.counts.push((r.key, count(valid)));
            if kept.len() < valid {
                self.notes.push(Note::Total(t, count(valid)));
            }
        }
        if marked && let Some(f) = l.mark {
            self.notes.push(Note::Flag(f));
        }
        Out::Keep(Value::Array(kept), false)
    }

    fn reactions(&mut self, src: Src<'_>) -> Out {
        let mut out = Map::new();
        let mut more = 0u32;
        for (k, x) in src.into_fields() {
            if !reaction_valid(x.get()) {
                continue;
            }
            if k.len() > MAX_ID || out.len() == MAX_REACTION_KEYS {
                more += 1;
                continue;
            }
            let (v, original, kept) = self.reaction(x);
            if kept < original {
                self.lost = true;
                self.notes
                    .push(Note::ReactionTotal(k.to_string(), count(original)));
            }
            self.reaction_counts.insert(k.to_string(), count(original));
            out.insert(k.into_owned(), v);
        }
        if more > 0 {
            self.notes.push(Note::MoreReactions(more));
            self.lost = true;
        }
        Out::Keep(Value::Object(out), false)
    }

    /// One reaction: the last usernames that are not over-long, `names` at
    /// the same indexes. The value, the original and the kept count.
    fn reaction(&mut self, src: Src<'_>) -> (Value, usize, usize) {
        let (mut users, mut names) = (None, None);
        for (k, x) in src.into_fields() {
            match &*k {
                "usernames" => users = Some(x),
                "names" => names = Some(x),
                _ => {}
            }
        }
        let mut out = Map::new();
        let Some(users) = users else {
            if let Some(n) = names {
                out.insert("names".to_owned(), n.into_value());
            }
            return (Value::Object(out), 0, 0);
        };
        let all = users.get().as_array().map_or(&[][..], Vec::as_slice);
        let original = all.len();
        let mut idx: Vec<usize> = all
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, u)| u.as_str().is_some_and(|s| s.len() <= MAX_USERNAME))
            .map(|(i, _)| i)
            .take(MAX_REACTION_USERS)
            .collect();
        idx.reverse();
        let kept = idx.len();
        if kept == original {
            out.insert("usernames".to_owned(), users.into_value());
            if let Some(n) = names {
                // Names past the usernames name nobody.
                let extra = n.get().as_array().is_some_and(|a| a.len() > original);
                let all: Vec<usize> = if extra {
                    (0..original).collect()
                } else {
                    Vec::new()
                };
                out.insert("names".to_owned(), self.names(n, extra.then_some(&all[..])));
            }
        } else {
            out.insert(
                "usernames".to_owned(),
                Value::Array(users.into_selected(&idx)),
            );
            if let Some(n) = names {
                out.insert("names".to_owned(), self.names(n, Some(&idx)));
            }
        }
        (Value::Object(out), original, kept)
    }

    /// Reaction `names`, at `idx` when the usernames were cut (or the names
    /// outnumber them), each a LABEL.
    fn names(&mut self, src: Src<'_>, idx: Option<&[usize]>) -> Value {
        if src.get().is_null() {
            return Value::Null;
        }
        let names = match idx {
            Some(idx) => src.into_selected(idx),
            None => match src.into_value() {
                Value::Array(a) => a,
                _ => Vec::new(),
            },
        };
        Value::Array(
            names
                .into_iter()
                .map(
                    |n| match n.as_str().and_then(|s| text::label_cut_chars(s, MAX_LABEL)) {
                        Some(at) => Src::Own(n).into_cut(at, Some(ELLIPSIS)),
                        None => n,
                    },
                )
                .collect(),
        )
    }

    fn attachments(&mut self, t: &'static Table, src: Src<'_>) -> Out {
        if self.level == MAX_ATTACHMENT_DEPTH {
            self.lost |= src.get().as_array().is_some_and(|a| !a.is_empty());
            return Out::Remove;
        }
        self.level += 1;
        let top = self.level == 1;
        let mut out = Vec::new();
        let mut more = 0u32;
        for x in src.into_items() {
            if !valid_object(x.get(), t) {
                continue;
            }
            if out.len() == MAX_ATTACHMENTS_PER_LEVEL || self.attachments == MAX_ATTACHMENTS {
                self.lost = true;
                if top {
                    more += 1;
                }
                continue;
            }
            self.attachments += 1;
            if top {
                self.top = Some(count(out.len()));
            }
            if let Some(m) = self.object(x, t) {
                out.push(Value::Object(m));
            }
        }
        if top {
            self.top = None;
            if more > 0 {
                self.notes.push(Note::MoreAttachments(more));
            }
        }
        self.level -= 1;
        Out::Keep(Value::Array(out), false)
    }

    /// `urls[].meta`: the string entries of [`PREVIEW_META_KEYS`] first,
    /// then the others in key order, up to [`MAX_META_ENTRIES`]; only a
    /// dropped preview entry (over 8 KiB) is marked.
    fn url_meta(&mut self, src: Src<'_>) -> Out {
        let preview = |k: &str| PREVIEW_META_KEYS.contains(&k);
        let fits = |x: &Value| x.as_str().is_some_and(|s| s.len() <= MAX_URL);
        let previews = src.get().as_object().map_or(0, |o| {
            o.iter().filter(|(k, x)| preview(k) && fits(x)).count()
        });
        let mut others = MAX_META_ENTRIES.saturating_sub(previews);
        let mut out = Map::new();
        let mut hidden = false;
        for (k, x) in src.into_fields() {
            if !x.get().is_string() {
                continue;
            }
            if preview(&k) {
                if !fits(x.get()) {
                    hidden = true;
                    continue;
                }
            } else if others == 0 || k.len() > MAX_ID || !fits(x.get()) {
                self.lost = true;
                continue;
            } else {
                others -= 1;
            }
            out.insert(k.into_owned(), x.into_value());
        }
        if hidden {
            self.notes.push(Note::Flag(Flag::PartHidden));
            self.lost = true;
        }
        Out::Keep(Value::Object(out), false)
    }

    /// Step 5: the parts of the record in the table's order within the
    /// profile's budget.
    fn budget(&mut self, out: &mut Map<String, Value>, p: &Profile) {
        let mut remaining = p.budget.saturating_sub(VALUE_COST) as u64;
        let mut orders: Vec<u8> = p.table.rules.iter().map(|r| r.order).collect();
        orders.sort_unstable();
        orders.dedup();
        for order in orders {
            let mut room = p
                .share(order)
                .map_or(remaining, |s| (s as u64).min(remaining));
            for r in p.table.rules.iter().filter(|r| r.order == order) {
                let Some(v) = out.get_mut(r.key) else {
                    continue;
                };
                let w = field_weight(r, v);
                match r.short {
                    Short::Keep => remaining = remaining.saturating_sub(w),
                    Short::Tail | Short::Head => {
                        let before = field_weight(r, v);
                        let used = self.trim(r, v, room);
                        self.lost |= field_weight(r, v) < before;
                        room = room.saturating_sub(used);
                        remaining = remaining.saturating_sub(used);
                    }
                    // Apart from the budget: what it keeps leaves the
                    // remaining weight to the later parts.
                    Short::Capped(cap) => {
                        if w > cap {
                            self.lost = true;
                            out.remove(r.key);
                            self.note_mark(r.mark, 0);
                        }
                    }
                    Short::Drop(mark) => {
                        if w <= remaining {
                            remaining -= w;
                        } else {
                            self.lost = true;
                            out.remove(r.key);
                            if let Some(f) = mark {
                                self.notes.push(Note::Flag(f));
                            }
                        }
                    }
                    Short::Fit(mark) => {
                        if w <= remaining {
                            remaining -= w;
                            continue;
                        }
                        self.lost = true;
                        let base = (r.key.len() + VALUE_COST) as u64;
                        // Whether one of the removed entries is marked.
                        let shown = match r.class {
                            Class::List(l) => l.shown,
                            _ => None,
                        };
                        let marked = |a: &[Value]| shown.is_none_or(|f| a.iter().any(f));
                        let hidden = match v {
                            Value::Array(a) if base <= remaining => {
                                let mut used = base;
                                let n = a
                                    .iter()
                                    .take_while(|x| {
                                        used += weight(x);
                                        used <= remaining
                                    })
                                    .count();
                                let hidden = marked(&a[n..]);
                                a.truncate(n);
                                remaining -= field_weight(r, v);
                                hidden
                            }
                            _ => {
                                let hidden = v.as_array().is_none_or(|a| marked(a));
                                out.remove(r.key);
                                hidden
                            }
                        };
                        if hidden && let Some(f) = mark {
                            self.notes.push(Note::Flag(f));
                        }
                    }
                    Short::Attachments => {
                        let Value::Array(a) = v else {
                            remaining = remaining.saturating_sub(w);
                            continue;
                        };
                        let mut used = (r.key.len() + VALUE_COST) as u64;
                        let mut keep = a.len();
                        for (i, x) in a.iter_mut().enumerate() {
                            let mut wx = weight(x);
                            if used + wx > remaining {
                                self.lost = true;
                                strip_md(x);
                                wx = weight(x);
                            }
                            if used + wx > remaining {
                                keep = i;
                                break;
                            }
                            used += wx;
                        }
                        if keep < a.len() {
                            self.notes
                                .push(Note::MoreAttachments(count(a.len() - keep)));
                            a.truncate(keep);
                        }
                        remaining = remaining.saturating_sub(used);
                    }
                }
            }
        }
    }

    /// Trims a membership list (tail) or a reference list (head) to `room`;
    /// the weight it keeps. A list is kept, maybe empty, also when `room` is
    /// less than its base (`key.len() + VALUE_COST`; a total needs its list),
    /// and an attachment list as `[]` the same way (`Short::Attachments`), so
    /// each such rule can pass the budget by its base (a `null` at such a key
    /// weighs its base too). What else a record keeps beyond its budget (its
    /// `Keep` parts at any order, its capped parts) is said at
    /// `Short::Capped`; the most per profile is pinned in `CEILINGS`
    /// (`tests/bounded_inflate.rs`).
    fn trim(&mut self, r: &'static Rule, v: &mut Value, room: u64) -> u64 {
        let base = (r.key.len() + VALUE_COST) as u64;
        match (r.class, v) {
            (Class::Reactions(_), Value::Object(m)) => {
                let mut used = base;
                let mut more = 0u32;
                let keys: Vec<String> = m.keys().cloned().collect();
                for k in keys {
                    let Some(x) = m.get_mut(&k) else {
                        continue;
                    };
                    let w = reaction_weight(&k, x);
                    if used + w <= room {
                        used += w;
                        continue;
                    }
                    let (kept, before) = trim_reaction(&k, x, room.saturating_sub(used));
                    if kept == 0 {
                        m.remove(&k);
                        more += 1;
                        continue;
                    }
                    used += reaction_weight(&k, x);
                    let original = self
                        .reaction_counts
                        .get(&k)
                        .copied()
                        .unwrap_or(count(before));
                    self.notes.push(Note::ReactionTotal(k, original));
                }
                if more > 0 {
                    self.notes.push(Note::MoreReactions(more));
                }
                used
            }
            (Class::List(l), Value::Array(a)) => {
                let mut used = base;
                let n = a.len();
                let kept = match l.keep {
                    Keep::Tail => {
                        let mut from = n;
                        while from > 0 {
                            let w = entry_weight(l, &a[from - 1]);
                            if used + w > room {
                                break;
                            }
                            used += w;
                            from -= 1;
                        }
                        a.drain(..from);
                        n - from
                    }
                    Keep::Head | Keep::Newest(_) => {
                        let mut to = 0;
                        while to < n {
                            let w = entry_weight(l, &a[to]);
                            if used + w > room {
                                break;
                            }
                            used += w;
                            to += 1;
                        }
                        a.truncate(to);
                        to
                    }
                };
                if kept < n {
                    if let Some(t) = l.total {
                        let original = self
                            .counts
                            .iter()
                            .find(|(k, _)| *k == r.key)
                            .map_or(count(n), |(_, c)| *c);
                        self.notes.push(Note::Total(t, original));
                    }
                    if let Some(f) = l.mark {
                        self.notes.push(Note::Flag(f));
                    }
                }
                used
            }
            (_, v) => field_weight(r, v),
        }
    }
}

/// Keeps the last usernames of a reaction that fit `room` (with `names` at
/// the same indexes); the count kept and the count before.
fn trim_reaction(key: &str, v: &mut Value, room: u64) -> (usize, usize) {
    let Some(o) = v.as_object_mut() else {
        return (0, 0);
    };
    let fixed = (key.len() + VALUE_COST) as u64
        + o.keys().map(|k| (k.len() + VALUE_COST) as u64).sum::<u64>();
    let users: Vec<Value> = match o.get_mut("usernames") {
        Some(Value::Array(a)) => std::mem::take(a),
        _ => Vec::new(),
    };
    let names: Option<Vec<Value>> = match o.get_mut("names") {
        Some(Value::Array(a)) => Some(std::mem::take(a)),
        _ => None,
    };
    let mut used = fixed;
    let mut from = users.len();
    while from > 0 {
        let mut w = id_entry_weight(&users[from - 1]);
        if let Some(n) = names.as_ref().and_then(|n| n.get(from - 1)) {
            w += id_entry_weight(n);
        }
        if used + w > room {
            break;
        }
        used += w;
        from -= 1;
    }
    let kept = users.len() - from;
    if let Some(n) = names {
        let n: Vec<Value> = n.into_iter().skip(from).collect();
        o.insert("names".to_owned(), Value::Array(n));
    }
    let before = users.len();
    o.insert(
        "usernames".to_owned(),
        Value::Array(users.into_iter().skip(from).collect()),
    );
    (kept, before)
}

/// Removes every `md` and `descriptionMd` of an attachment and its nested ones.
fn strip_md(v: &mut Value) {
    let mut stack = vec![v];
    while let Some(v) = stack.pop() {
        if let Some(o) = v.as_object_mut() {
            o.remove("md");
            o.remove("descriptionMd");
            if let Some(Value::Array(a)) = o.get_mut("attachments") {
                stack.extend(a.iter_mut());
            }
        }
    }
}

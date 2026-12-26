# Vendored cosmic-text 0.15.0 (Rustket patch)

This is cosmic-text 0.15.0 as published on crates.io (`Cargo.toml`, licences, change log and
sources as shipped) with changes, each marked "Rustket patch", in
`src/shape.rs`, `src/font/system.rs`, `src/font/fallback/mod.rs`, `src/edit/editor.rs` and
`src/buffer.rs`.
Left out are the fonts, samples, screenshots, tests, benchmarks, scripts and `Cargo.lock`. The root
`Cargo.toml` wires it in for every build and keeps it out of the workspace:

```toml
[workspace]
exclude = ["vendor/cosmic-text", "vendor/iced_graphics", "vendor/iced_tiny_skia", "vendor/winit"]

[patch.crates-io]
cosmic-text = { path = "vendor/cosmic-text" }
```

## Why

The published release panics on some texts, and a panic while a text is laid out ends the client.
It also shapes a line with every installed font as long as one character has no glyph.

What holds now:

- A line with paragraphs of both directions is laid out in the direction of its first one.
- Direction marks may be nested as deep as the algorithm allows.
- The levels of a paragraph are computed over its own bytes, not over the whole line for each.
- A syllable may have any length. The shaper counts 255 characters in one of an Indic script, and in
  Khmer, Thai, Lao and some twenty other scripts its price grows with the square of the length. So a
  run with characters of any script but the simple ones (Latin, Cyrillic, Greek, Hebrew, Arabic, Han
  and the like) is cut after 64 characters in which no letter starts a new syllable. Marks, signs,
  digits and letters after a joiner go on with the syllable before them (`syllable_cuts`).
- A glyph's range of the text is never empty and never ends before it starts, also when the shaper
  puts the characters of a syllable in another order: such a glyph ends with its first character.
- A long word in a paragraph of the other direction, broken over several lines, keeps all its
  letters: the published release leaves some out at the first break.
- An endless width counts as no width: a line is then as wide as its text, and right-to-left text
  starts at that width.
- The line of an editor's cursor is laid out also while it is scrolled out of view: iced's editor
  panics without its layout after an edit there.
- Home, End, and a click beside a line or under the last one go to the start or the end of the line's
  text. The release takes the glyph drawn first or last for them, which in a line of both directions
  is one from its middle: Home in a Hebrew line that begins with 123 went behind the 2.
- An editor scrolls to the line its cursor is moved to, by a key, a click or typing, wherever in the
  text that is (`layout_cursor`). The release finds that line only at the edge of a glyph that agrees
  with the cursor's affinity and takes the paragraph's first line otherwise: after a step to the left
  and Delete, and with `line_ends` also after a click into an empty field, a long paragraph went on
  below the field and did not scroll. What a change of the size does to the view is up to iced
  (`vendor/iced_graphics`).
- No room stays empty below a scrolled text (`shape_until_scroll`). The release moves the view back
  only from a later paragraph: scrolled inside the first one it stayed where it was when the text got
  shorter or the lines longer, and hid lines there was room for.
- A word wider than the line is broken between the shaper's clusters, never between the glyphs of
  one letter and its marks (`pieces`). The release breaks between any two glyphs: Thai "สำ" was
  parted, and Down did not get past such a break. A syllable of two clusters may still be parted
  between them (Hindi "हिन्" and "दी"). Only a cluster that is itself wider than the line falls apart
  into its glyphs.

What a line costs, in `shape_run`:

- A fallback font is shaped only if its character map can draw at least one of the clusters still
  missing (`fonts_for`, which knows how the shaper takes characters apart, sorts marks, puts
  characters together and replaces them).
- The glyphs of a fallback font are put in in one pass (`merge_glyphs`).
- The first searches ask one font after the other. Once they took 16,384 looks (one at
  a long cluster counts as several), one index over all fonts says which of them have a character
  (`FontIndex`, made in some tens of milliseconds), and the turns of the fonts are kept for each set of font attributes
  (`FallbackOrder`). A cluster then costs one look, whatever its characters are and however many
  fonts there are.
- At most 8 fallback fonts per run (a word, as a rule) are shaped without drawing anything.
- The index and the turns are about the fonts only and are made again after `db_mut`, that is when a font is added.
  Nothing about a text is remembered: how a word looks does not depend on the texts before it.

The glyphs are those of the published release, with two exceptions. Letters with marks of a foreign
script, or marks without a letter: there the release could put a part of a cluster beside the
unknown glyph or draw a character a second time at the end of the run; now one font draws the whole
cluster, or it stays unknown, as it does after 8 fonts that could not. And syllables that no language has, or as many
signs and digits in one run with characters of such a script, see above: each piece is shaped for itself.

`FontSystem::shape_work` counts the work; the tests in `crates/rustket-ui/tests/text_engine.rs` read
it and hold the rest.

## The diff

```diff
--- cosmic-text-0.15.0/src/buffer.rs
+++ vendor/cosmic-text/src/buffer.rs
@@ -94,6 +94,18 @@
     }
 }
 
+/// Rustket patch: the cursors (index and affinity) at the start and at the end of the text of a
+/// visual line. Its glyphs stand in the order they are drawn: in a line of both directions the
+/// first and the last one may belong to the middle of the text.
+fn line_ends(glyphs: &[LayoutGlyph]) -> ((usize, Affinity), (usize, Affinity)) {
+    let start = glyphs.iter().map(|glyph| glyph.start).min();
+    let end = glyphs.iter().map(|glyph| glyph.end).max();
+    (
+        (start.unwrap_or(0), Affinity::After),
+        end.map_or((0, Affinity::After), |end| (end, Affinity::Before)),
+    )
+}
+
 /// An iterator of visible text lines, see [`LayoutRun`]
 #[derive(Debug)]
 pub struct LayoutRunIter<'b> {
@@ -473,7 +485,8 @@
                 }
             }
 
-            if total_height < scroll_end && self.scroll.line > 0 {
+            // Rustket patch: also inside the first line, whose visual lines may have become fewer.
+            if total_height < scroll_end && (self.scroll.line > 0 || self.scroll.vertical > 0.0) {
                 // Need to scroll up to stay inside of buffer
                 self.scroll.vertical -= scroll_end - total_height;
             } else {
@@ -514,9 +527,21 @@
             }
         }
 
-        // Fall back to start of line
-        //TODO: should this be the end of the line?
-        Some(LayoutCursor::new(cursor.line, 0, 0))
+        // Rustket patch: no edge of a glyph has this index and affinity. The cursor stands behind
+        // the text but belongs to what follows it, or among blanks left out at the end of a visual
+        // line: it is in the last visual line that starts before it, not in the first one.
+        let (layout_i, glyphs) = layout
+            .iter()
+            .map(|layout_line| &layout_line.glyphs)
+            .enumerate()
+            .take_while(|(_, glyphs)| line_ends(glyphs).0 .0 <= cursor.index)
+            .last()
+            .map_or((0, &[][..]), |(layout_i, glyphs)| (layout_i, &glyphs[..]));
+        let glyph_i = glyphs
+            .iter()
+            .position(|glyph| glyph.start <= cursor.index && cursor.index < glyph.end)
+            .unwrap_or(glyphs.len());
+        Some(LayoutCursor::new(cursor.line, layout_i, glyph_i))
     }
 
     /// Shape the provided line index and return the result
@@ -907,13 +932,13 @@
                 let mut new_cursor_affinity = Affinity::After;
 
                 let mut first_glyph = true;
+                let mut before_line = false;
 
                 'hit: for (glyph_i, glyph) in run.glyphs.iter().enumerate() {
                     if first_glyph {
                         first_glyph = false;
                         if (run.rtl && x > glyph.x) || (!run.rtl && x < 0.0) {
-                            new_cursor_glyph = 0;
-                            new_cursor_char = 0;
+                            before_line = true;
                         }
                     }
                     if x >= glyph.x && x <= glyph.x + glyph.w {
@@ -957,11 +982,10 @@
                         new_cursor.affinity = new_cursor_affinity;
                     }
                     None => {
-                        if let Some(glyph) = run.glyphs.last() {
-                            // Position at end of line
-                            new_cursor.index = glyph.end;
-                            new_cursor.affinity = Affinity::Before;
-                        }
+                        // Rustket patch: beside the line, at the start or the end of its text.
+                        let (start, end) = line_ends(run.glyphs);
+                        (new_cursor.index, new_cursor.affinity) =
+                            if before_line { start } else { end };
                     }
                 }
 
@@ -969,11 +993,9 @@
 
                 break;
             } else if runs.peek().is_none() && y > run.line_y {
-                let mut new_cursor = Cursor::new(run.line_i, 0);
-                if let Some(glyph) = run.glyphs.last() {
-                    new_cursor = run.cursor_from_glyph_right(glyph);
-                }
-                new_cursor_opt = Some(new_cursor);
+                // Rustket patch: as above, the end of the text.
+                let (_, (index, affinity)) = line_ends(run.glyphs);
+                new_cursor_opt = Some(Cursor::new_with_affinity(run.line_i, index, affinity));
             }
         }
 
@@ -1007,12 +1029,8 @@
 
                 let (new_index, new_affinity) =
                     layout_line.glyphs.get(layout_cursor.glyph).map_or_else(
-                        || {
-                            layout_line
-                                .glyphs
-                                .last()
-                                .map_or((0, Affinity::After), |glyph| (glyph.end, Affinity::Before))
-                        },
+                        // Rustket patch: the end of the text, see `line_ends`.
+                        || line_ends(&layout_line.glyphs).1,
                         |glyph| (glyph.start, Affinity::After),
                     );
 
@@ -1157,17 +1175,11 @@
                 )?;
             }
             Motion::Home => {
-                let mut layout_cursor = self.layout_cursor(font_system, cursor)?;
-                layout_cursor.glyph = 0;
-                #[allow(unused_assignments)]
-                {
-                    (cursor, cursor_x_opt) = self.cursor_motion(
-                        font_system,
-                        cursor,
-                        cursor_x_opt,
-                        Motion::LayoutCursor(layout_cursor),
-                    )?;
-                }
+                // Rustket patch: the start of the text, see `line_ends`.
+                let layout_cursor = self.layout_cursor(font_system, cursor)?;
+                let layout = self.line_layout(font_system, layout_cursor.line)?;
+                let layout_line = layout.get(layout_cursor.layout).or(layout.last())?;
+                (cursor.index, cursor.affinity) = line_ends(&layout_line.glyphs).0;
                 cursor_x_opt = None;
             }
             Motion::SoftHome => {
--- cosmic-text-0.15.0/src/edit/editor.rs
+++ vendor/cosmic-text/src/edit/editor.rs
@@ -284,6 +284,12 @@
             self.cursor_moved = false;
         } else {
             self.with_buffer_mut(|buffer| buffer.shape_until_scroll(font_system, prune));
+            // Rustket patch: the cursor's line keeps a layout while it is scrolled out of view;
+            // iced asks for it to place the cursor.
+            let line = self.cursor.line;
+            self.with_buffer_mut(|buffer| {
+                buffer.line_layout(font_system, line);
+            });
         }
     }
 
--- cosmic-text-0.15.0/src/font/fallback/mod.rs
+++ vendor/cosmic-text/src/font/fallback/mod.rs
@@ -269,6 +269,11 @@
         &mut self.font_system.shape_buffer
     }
 
+    /// Rustket patch: for the search of a fallback font (`shape::draw_missing`).
+    pub(crate) fn font_system(&mut self) -> &mut FontSystem {
+        self.font_system
+    }
+
     fn face_contains_family(&self, id: fontdb::ID, family_name: &str) -> bool {
         self.font_system
             .db()
--- cosmic-text-0.15.0/src/font/system.rs
+++ vendor/cosmic-text/src/font/system.rs
@@ -1,4 +1,5 @@
 use crate::{Attrs, Font, FontMatchAttrs, HashMap, ShapeBuffer};
+use unicode_script::Script;
 use alloc::boxed::Box;
 use alloc::collections::BTreeSet;
 use alloc::string::String;
@@ -8,6 +9,7 @@
 use core::ops::{Deref, DerefMut};
 use fontdb::Query;
 use skrifa::raw::{ReadError, TableProvider as _};
+use skrifa::MetadataProvider as _;
 
 // re-export fontdb and harfrust
 pub use fontdb;
@@ -81,6 +83,184 @@
     }
 }
 
+/// Rustket patch: how much work shaping took so far, counted for tests.
+#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
+pub struct ShapeWork {
+    /// Embedding levels looked at, one for each byte of a line.
+    pub levels: usize,
+    /// Runs of text shaped, once for each font they were shaped with.
+    pub shapes: usize,
+    /// Clusters looked up in the character map of a fallback font, or in the index over all fonts.
+    pub lookups: usize,
+}
+
+/// Rustket patch: fonts asked for the characters they have. A set of fonts is a slice of bits.
+pub(crate) trait CharFonts {
+    /// Adds the fonts that have `c` to `set`.
+    fn add(&self, c: char, set: &mut [u64]);
+    /// Adds every font.
+    fn add_all(&self, set: &mut [u64]);
+}
+
+/// Rustket patch: the characters of one font. Without a map that can be read it may have any.
+pub(crate) struct FontChars<'a>(Option<skrifa::charmap::Charmap<'a>>);
+
+impl CharFonts for FontChars<'_> {
+    fn add(&self, c: char, set: &mut [u64]) {
+        if self.0.as_ref().map_or(true, |map| map.map(c).is_some()) {
+            self.add_all(set);
+        }
+    }
+
+    fn add_all(&self, set: &mut [u64]) {
+        set[0] = 1;
+    }
+}
+
+/// Rustket patch: which fonts have a character, for all characters and all fonts, which are numbered.
+pub(crate) struct FontIndex {
+    fonts: Vec<fontdb::ID>,
+    numbers: HashMap<fontdb::ID, usize>,
+    /// All fonts, and those that may have any character.
+    all: Vec<u64>,
+    any: Vec<u64>,
+    pages: HashMap<u32, IndexPage>,
+}
+
+/// Rustket patch: 256 characters. Neighbours often have the same fonts, so each set is kept once.
+struct IndexPage {
+    set_of: [u16; 256],
+    sets: Vec<u64>,
+}
+
+impl FontIndex {
+    fn new(db: &fontdb::Database) -> Self {
+        let fonts: Vec<_> = db.faces().map(|face| face.id).collect();
+        let width = fonts.len().div_ceil(64).max(1);
+        let (mut all, mut any) = (alloc::vec![0; width], alloc::vec![0; width]);
+        // The characters of each font, a page after the other.
+        let mut chars: Vec<(u32, usize, [u64; 4])> = Vec::new();
+        for (number, id) in fonts.iter().enumerate() {
+            all[number / 64] |= 1 << (number % 64);
+            let first = chars.len();
+            let mut add = |c: u32| {
+                let (page, bit) = (c / 256, c as usize % 256);
+                // A map is sorted, but for the second place of a symbol.
+                let at = match chars[first..].last() {
+                    Some(last) if last.0 == page => chars.len() - 1,
+                    _ => chars[first..]
+                        .iter()
+                        .position(|entry| entry.0 == page)
+                        .map_or_else(
+                            || {
+                                chars.push((page, number, [0; 4]));
+                                chars.len() - 1
+                            },
+                            |at| first + at,
+                        ),
+                };
+                chars[at].2[bit / 64] |= 1 << (bit % 64);
+            };
+            let read = db.with_face_data(*id, |data, face| {
+                let font = skrifa::FontRef::from_index(data, face).ok()?;
+                let charmap = font.charmap();
+                for (c, _) in charmap.mappings() {
+                    add(c);
+                    // Symbol fonts have their characters at U+F000 too.
+                    if charmap.is_symbol() && (0xf000..=0xf0ff).contains(&c) {
+                        add(c - 0xf000);
+                    }
+                }
+                charmap.has_map().then_some(())
+            });
+            if read.flatten().is_none() {
+                any[number / 64] |= 1 << (number % 64);
+            }
+        }
+
+        chars.sort_unstable_by_key(|(page, number, _)| (*page, *number));
+        let mut pages = HashMap::default();
+        for entries in chars.chunk_by(|a, b| a.0 == b.0) {
+            let mut page = IndexPage {
+                set_of: [0; 256],
+                sets: Vec::new(),
+            };
+            let mut known: HashMap<Vec<u64>, u16> = HashMap::default();
+            for (c, set_of) in page.set_of.iter_mut().enumerate() {
+                let mut set = alloc::vec![0; width];
+                for (_, number, chars) in entries {
+                    if chars[c / 64] & (1 << (c % 64)) != 0 {
+                        set[number / 64] |= 1 << (number % 64);
+                    }
+                }
+                let next = known.len() as u16;
+                *set_of = *known.entry(set).or_insert_with_key(|set| {
+                    page.sets.extend_from_slice(set);
+                    next
+                });
+            }
+            page.sets.shrink_to_fit();
+            pages.insert(entries[0].0, page);
+        }
+
+        Self {
+            numbers: fonts.iter().enumerate().map(|(i, id)| (*id, i)).collect(),
+            fonts,
+            all,
+            any,
+            pages,
+        }
+    }
+
+    /// The length of a set.
+    pub(crate) fn width(&self) -> usize {
+        self.all.len()
+    }
+
+    pub(crate) fn id(&self, number: usize) -> fontdb::ID {
+        self.fonts[number]
+    }
+}
+
+impl CharFonts for FontIndex {
+    fn add(&self, c: char, set: &mut [u64]) {
+        let c = c as usize;
+        let page = self.pages.get(&((c / 256) as u32));
+        let with = page.map(|page| &page.sets[usize::from(page.set_of[c % 256]) * self.width()..]);
+        for (i, word) in set.iter_mut().enumerate() {
+            *word |= self.any[i] | with.map_or(0, |with| with[i]);
+        }
+    }
+
+    fn add_all(&self, set: &mut [u64]) {
+        set.copy_from_slice(&self.all);
+    }
+}
+
+/// Rustket patch: the turns of the fallback fonts, as `FontFallbackIter` gives them, by their
+/// numbers in the index.
+pub(crate) struct FallbackOrder {
+    /// For the generic monospace family: the other monospaced fonts.
+    monospaced: Vec<usize>,
+    /// The first font of each family.
+    families: HashMap<String, usize>,
+    /// Those of the common fallback families, then all that are not forbidden.
+    rest: Vec<usize>,
+}
+
+impl FallbackOrder {
+    /// All fonts for a text with `scripts`; some may come twice.
+    pub(crate) fn fonts(&self, fallbacks: &Fallbacks, scripts: &[Script]) -> Vec<usize> {
+        let mut fonts = self.monospaced.clone();
+        for script in scripts {
+            let families = fallbacks.script_fallback(*script).iter();
+            fonts.extend(families.filter_map(|family| self.families.get(*family)));
+        }
+        fonts.extend(&self.rest);
+        fonts
+    }
+}
+
 /// Access to the system fonts.
 pub struct FontSystem {
     /// The locale of the system.
@@ -121,6 +301,19 @@
 
     /// List of fallbacks
     pub(crate) fallbacks: Fallbacks,
+
+    /// Rustket patch: made once searches for a fallback font took many looks, see
+    /// [`Self::wants_font_index`].
+    font_index: Option<Arc<FontIndex>>,
+
+    /// Rustket patch: clusters looked up since fonts were last added.
+    looks: usize,
+
+    /// Rustket patch: see [`FallbackOrder`].
+    fallback_orders: HashMap<FontMatchAttrs, Arc<FallbackOrder>>,
+
+    /// Rustket patch: see [`ShapeWork`].
+    pub(crate) work: ShapeWork,
 }
 
 impl fmt::Debug for FontSystem {
@@ -134,6 +327,10 @@
 
 impl FontSystem {
     const FONT_MATCHES_CACHE_SIZE_LIMIT: usize = 256;
+
+    /// Rustket patch: see [`Self::wants_font_index`].
+    const LOOKS_BEFORE_INDEX: usize = 1 << 14;
+
     /// Create a new [`FontSystem`], that allows access to any installed system fonts
     ///
     /// # Timing
@@ -222,7 +419,106 @@
             shape_buffer: ShapeBuffer::default(),
             dyn_fallback: Box::new(impl_fallback),
             fallbacks,
+            font_index: None,
+            looks: 0,
+            fallback_orders: HashMap::default(),
+            work: ShapeWork::default(),
+        }
+    }
+
+    /// Rustket patch: the characters of `font`.
+    pub(crate) fn charmap<'a>(&self, font: &'a Font) -> FontChars<'a> {
+        FontChars(
+            self.db
+                .face(font.id())
+                .and_then(|face| skrifa::FontRef::from_index(font.data(), face.index).ok())
+                .map(|font| font.charmap())
+                .filter(|charmap| charmap.has_map()),
+        )
+    }
+
+    /// Rustket patch: adds to the count of looks. A look reads the whole cluster, so `length`, the
+    /// bytes of all of them, counts too.
+    pub(crate) fn looked_up(&mut self, clusters: usize, length: usize) {
+        self.looks += clusters + length / 16;
+        self.work.lookups += clusters;
+    }
+
+    /// Rustket patch: whether searches took enough looks so far for the index to pay.
+    pub(crate) const fn wants_font_index(&self) -> bool {
+        // The order of the turns depends on the text with this feature.
+        !cfg!(feature = "monospace_fallback") && self.looks >= Self::LOOKS_BEFORE_INDEX
+    }
+
+    /// Rustket patch: the index over all fonts.
+    pub(crate) fn font_index(&mut self) -> Arc<FontIndex> {
+        let db = &self.db;
+        self.font_index
+            .get_or_insert_with(|| Arc::new(FontIndex::new(db)))
+            .clone()
+    }
+
+    /// Rustket patch: the turns of the fallback fonts for `attrs`.
+    pub(crate) fn fallback_order(
+        &mut self,
+        attrs: &Attrs<'_>,
+        index: &FontIndex,
+    ) -> Arc<FallbackOrder> {
+        if let Some(order) = self.fallback_orders.get(&attrs.into()) {
+            return order.clone();
+        }
+        let keys = self.get_font_matches(attrs);
+        let number = |key: &FontMatchKey| index.numbers.get(&key.id).copied();
+        let families_of = |key: &FontMatchKey| {
+            let face = self.db.face(key.id);
+            face.map_or(&[][..], |face| &face.families)
+        };
+
+        let mut families = HashMap::default();
+        for key in keys.iter().filter(|key| key.font_weight_diff == 0) {
+            if let Some(number) = number(key) {
+                for (name, _) in families_of(key) {
+                    families.entry(name.clone()).or_insert(number);
+                }
+            }
+        }
+        let mut monospaced = Vec::new();
+        if attrs.family == fontdb::Family::Monospace {
+            let mut keys: Vec<_> = keys.iter().filter(|key| self.is_monospace(key.id)).collect();
+            keys.sort();
+            monospaced.extend(keys.into_iter().filter_map(number));
         }
+        let mut rest: Vec<usize> = self
+            .fallbacks
+            .common_fallback()
+            .iter()
+            .filter_map(|family| families.get(*family).copied())
+            .collect();
+        let forbidden = self.fallbacks.forbidden_fallback();
+        rest.extend(
+            keys.iter()
+                .filter(|key| {
+                    let names = families_of(key);
+                    !names.iter().any(|(name, _)| forbidden.contains(&name.as_str()))
+                })
+                .filter_map(number),
+        );
+
+        let order = Arc::new(FallbackOrder {
+            monospaced,
+            families,
+            rest,
+        });
+        if self.fallback_orders.len() >= Self::FONT_MATCHES_CACHE_SIZE_LIMIT {
+            self.fallback_orders.clear();
+        }
+        self.fallback_orders.insert(attrs.into(), order.clone());
+        order
+    }
+
+    /// Rustket patch: the work done since this font system was made.
+    pub const fn shape_work(&self) -> ShapeWork {
+        self.work
     }
 
     /// Create a new [`FontSystem`] with a pre-specified locale and font database.
@@ -243,6 +539,10 @@
     /// Get a mutable reference to the database.
     pub fn db_mut(&mut self) -> &mut fontdb::Database {
         self.font_matches_cache.clear();
+        // Rustket patch: these are about the fonts so far.
+        self.font_index = None;
+        self.looks = 0;
+        self.fallback_orders.clear();
         &mut self.db
     }
 
--- cosmic-text-0.15.0/src/shape.rs
+++ vendor/cosmic-text/src/shape.rs
@@ -4,8 +4,8 @@
 
 use crate::fallback::FontFallbackIter;
 use crate::{
-    math, Align, AttrsList, CacheKeyFlags, Color, Font, FontSystem, LayoutGlyph, LayoutLine,
-    Metrics, Wrap,
+    math, Align, Attrs, AttrsList, CacheKeyFlags, CharFonts, Color, Font, FontSystem, LayoutGlyph,
+    LayoutLine, Metrics, Wrap,
 };
 #[cfg(not(feature = "std"))]
 use alloc::vec::Vec;
@@ -52,6 +52,39 @@
         end_run: usize,
         span_rtl: bool,
     ) {
+        // Rustket patch: see `syllable_cuts`.
+        if self == Self::Advanced {
+            let cuts = syllable_cuts(line, start_run..end_run);
+            if !cuts.is_empty() {
+                let mut start = start_run;
+                for end in cuts.into_iter().chain([end_run]) {
+                    self.run_piece(glyphs, font_system, line, attrs_list, start, end, span_rtl);
+                    start = end;
+                }
+                return;
+            }
+        }
+        self.run_piece(
+            glyphs,
+            font_system,
+            line,
+            attrs_list,
+            start_run,
+            end_run,
+            span_rtl,
+        );
+    }
+
+    fn run_piece(
+        self,
+        glyphs: &mut Vec<ShapeGlyph>,
+        font_system: &mut FontSystem,
+        line: &str,
+        attrs_list: &AttrsList,
+        start_run: usize,
+        end_run: usize,
+        span_rtl: bool,
+    ) {
         match self {
             #[cfg(feature = "swash")]
             Self::Basic => shape_skip(font_system, glyphs, line, attrs_list, start_run, end_run),
@@ -263,6 +296,15 @@
         }
     }
 
+    // Rustket patch: the shaper may leave clusters out of order. A glyph whose end would lie before
+    // its start then ends with its first character.
+    for glyph in &mut glyphs[glyph_start..] {
+        if glyph.end <= glyph.start {
+            glyph.end =
+                glyph.start + line[glyph.start..].chars().next().map_or(0, char::len_utf8);
+        }
+    }
+
     // Restore the buffer to save an allocation.
     scratch.harfrust_buffer = Some(glyph_buffer.clear());
 
@@ -314,101 +356,535 @@
     let font = font_iter.next().expect("no default font found");
 
     let glyph_start = glyphs.len();
-    let mut missing = {
+    let missing = {
         let scratch = font_iter.shape_caches();
         shape_fallback(
             scratch, glyphs, &font, line, attrs_list, start_run, end_run, span_rtl,
         )
     };
 
-    //TODO: improve performance!
-    while !missing.is_empty() {
-        let Some(font) = font_iter.next() else {
-            break;
-        };
-
-        log::trace!(
-            "Evaluating fallback with font '{}'",
-            font_iter.face_name(font.id())
+    // Rustket patch: see `draw_missing`.
+    font_iter.font_system().work.shapes += 1;
+    if !missing.is_empty() {
+        draw_missing(
+            glyphs,
+            glyph_start,
+            &mut font_iter,
+            font.id(),
+            &scripts,
+            &attrs,
+            line,
+            attrs_list,
+            start_run..end_run,
+            span_rtl,
         );
+    }
+
+    // Debug missing font fallbacks
+    font_iter.check_missing(&line[start_run..end_run]);
+
+    /*
+    for glyph in glyphs.iter() {
+        log::trace!("'{}': {}, {}, {}, {}", &line[glyph.start..glyph.end], glyph.x_advance, glyph.y_advance, glyph.x_offset, glyph.y_offset);
+    }
+    */
+
+    // Restore the scripts buffer.
+    font_system.shape_buffer.scripts = scripts;
+}
+
+/// Rustket patch: how many fallback fonts may be shaped for one run without drawing anything.
+const MAX_VAIN_TRIES: usize = 8;
+
+/// Rustket patch: a cluster without a glyph.
+struct Missing {
+    start: usize,
+    end: usize,
+    /// Which of the sets of fonts found for the run is its own.
+    fonts: usize,
+}
+
+/// Rustket patch: gives the clusters of a run that its own font does not draw to the first
+/// fallback font that does.
+///
+/// The result is the one of shaping the run with every fallback font in turn. Fonts whose
+/// character map cannot draw any of the clusters are passed over, and the glyphs of a font are put
+/// in in one pass. Nothing about the text is remembered: what a run looks like does not depend on
+/// the texts before it.
+fn draw_missing(
+    glyphs: &mut Vec<ShapeGlyph>,
+    glyph_start: usize,
+    font_iter: &mut FontFallbackIter<'_>,
+    default_font: fontdb::ID,
+    scripts: &[Script],
+    attrs: &Attrs<'_>,
+    line: &str,
+    attrs_list: &AttrsList,
+    run: Range<usize>,
+    rtl: bool,
+) {
+    let mut missing: Vec<Missing> = glyphs[glyph_start..]
+        .iter()
+        .filter(|glyph| glyph.glyph_id == 0)
+        .map(|glyph| Missing {
+            start: glyph.start,
+            end: glyph.end,
+            fonts: 0,
+        })
+        .collect();
+    missing.sort_unstable_by_key(|cluster| cluster.start);
+    missing.dedup_by_key(|cluster| cluster.start);
+
+    let mut vain_tries = 0;
+    // Shapes the run with a font and returns whether to go on.
+    let mut try_font = |font_system: &mut FontSystem, font: &Font, missing: &mut Vec<Missing>| {
         let mut fb_glyphs = Vec::new();
-        let scratch = font_iter.shape_caches();
-        let fb_missing = shape_fallback(
-            scratch,
+        font_system.work.shapes += 1;
+        shape_fallback(
+            &mut font_system.shape_buffer,
             &mut fb_glyphs,
-            &font,
+            font,
             line,
             attrs_list,
-            start_run,
-            end_run,
-            span_rtl,
+            run.start,
+            run.end,
+            rtl,
         );
+        if !merge_glyphs(glyphs, glyph_start, fb_glyphs, missing, rtl) {
+            vain_tries += 1;
+        }
+        !missing.is_empty() && vain_tries < MAX_VAIN_TRIES
+    };
 
-        // Insert all matching glyphs
-        let mut fb_i = 0;
-        while fb_i < fb_glyphs.len() {
-            let start = fb_glyphs[fb_i].start;
-            let end = fb_glyphs[fb_i].end;
-
-            // Skip clusters that are not missing, or where the fallback font is missing
-            if !missing.contains(&start) || fb_missing.contains(&start) {
-                fb_i += 1;
-                continue;
-            }
-
-            let mut missing_i = 0;
-            while missing_i < missing.len() {
-                if missing[missing_i] >= start && missing[missing_i] < end {
-                    // println!("No longer missing {}", missing[missing_i]);
-                    missing.remove(missing_i);
-                } else {
-                    missing_i += 1;
-                }
+    // As long as few searches went far, each font is asked when its turn comes.
+    let mut tried = Vec::from([default_font]);
+    let mut set = [0];
+    while !font_iter.font_system().wants_font_index() {
+        let Some(font) = font_iter.next() else {
+            return;
+        };
+        log::trace!(
+            "Evaluating fallback with font '{}'",
+            font_iter.face_name(font.id())
+        );
+        if tried.contains(&font.id()) {
+            continue;
+        }
+        let font_system = font_iter.font_system();
+        let charmap = font_system.charmap(&font);
+        let (mut looked_at, mut length) = (0, 0);
+        let useful = missing.iter().any(|cluster| {
+            looked_at += 1;
+            length += cluster.end - cluster.start;
+            fonts_for(&line[cluster.start..cluster.end], rtl, &charmap, &mut set);
+            set != [0]
+        });
+        font_system.looked_up(looked_at, length);
+        if useful {
+            tried.push(font.id());
+            if !try_font(font_system, &font, &mut missing) {
+                return;
             }
+        }
+    }
 
-            // Find prior glyphs
-            let mut i = glyph_start;
-            while i < glyphs.len() {
-                if glyphs[i].start >= start && glyphs[i].end <= end {
-                    break;
-                }
-                i += 1;
+    // After that the fonts of a cluster come from an index over all of them.
+    let font_system = font_iter.font_system();
+    let index = font_system.font_index();
+    let width = index.width();
+    let mut sets = alloc::vec![0; missing.len() * width];
+    font_system.work.lookups += missing.len();
+    for (i, cluster) in missing.iter_mut().enumerate() {
+        let set = &mut sets[i * width..(i + 1) * width];
+        fonts_for(&line[cluster.start..cluster.end], rtl, &*index, set);
+        cluster.fonts = i * width;
+    }
+    if sets.iter().all(|word| *word == 0) {
+        return;
+    }
+    let order = font_system.fallback_order(attrs, &index);
+    for font in order.fonts(&font_system.fallbacks, scripts) {
+        let (word, bit) = (font / 64, 1 << (font % 64));
+        if !missing.iter().any(|c| sets[c.fonts + word] & bit != 0) {
+            continue;
+        }
+        let id = index.id(font);
+        if tried.contains(&id) {
+            continue;
+        }
+        tried.push(id);
+        if let Some(font) = font_system.get_font(id, attrs.weight) {
+            if !try_font(font_system, &font, &mut missing) {
+                return;
             }
+        }
+    }
+}
 
-            // Remove prior glyphs
-            while i < glyphs.len() {
-                if glyphs[i].start >= start && glyphs[i].end <= end {
-                    let _glyph = glyphs.remove(i);
-                    // log::trace!("Removed {},{} from {}", _glyph.start, _glyph.end, i);
-                } else {
-                    break;
-                }
+/// Rustket patch: puts the clusters of `fb_glyphs` that are drawn and still `missing` in the place
+/// of the glyphs from `glyph_start` on, and takes them out of `missing`. Returns whether there were
+/// any. Both lists of glyphs are in visual order.
+fn merge_glyphs(
+    glyphs: &mut Vec<ShapeGlyph>,
+    glyph_start: usize,
+    fb_glyphs: Vec<ShapeGlyph>,
+    missing: &mut Vec<Missing>,
+    rtl: bool,
+) -> bool {
+    let mut taken: Vec<Range<usize>> = fb_glyphs
+        .chunk_by(|a, b| a.start == b.start)
+        .filter(|cluster| {
+            missing
+                .binary_search_by_key(&cluster[0].start, |c| c.start)
+                .is_ok()
+                && cluster.iter().all(|glyph| glyph.glyph_id != 0)
+        })
+        .map(|cluster| cluster[0].start..cluster[0].end)
+        .collect();
+    if taken.is_empty() {
+        return false;
+    }
+
+    let mut old = glyphs.split_off(glyph_start).into_iter().peekable();
+    let mut new = fb_glyphs.into_iter().peekable();
+    for cluster in &taken {
+        let inside =
+            |glyph: &ShapeGlyph| glyph.start >= cluster.start && glyph.end <= cluster.end;
+        while let Some(glyph) = old.next_if(|glyph| {
+            if rtl {
+                glyph.start >= cluster.end
+            } else {
+                glyph.start < cluster.start
             }
+        }) {
+            glyphs.push(glyph);
+        }
+        while old.next_if(inside).is_some() {}
+        while new.next_if(|glyph| !inside(glyph)).is_some() {}
+        while let Some(glyph) = new.next_if(inside) {
+            glyphs.push(glyph);
+        }
+    }
+    glyphs.extend(old);
 
-            while fb_i < fb_glyphs.len() {
-                if fb_glyphs[fb_i].start >= start && fb_glyphs[fb_i].end <= end {
-                    let fb_glyph = fb_glyphs.remove(fb_i);
-                    // log::trace!("Insert {},{} from font {} at {}", fb_glyph.start, fb_glyph.end, font_i, i);
-                    glyphs.insert(i, fb_glyph);
-                    i += 1;
-                } else {
-                    break;
+    if rtl {
+        taken.reverse();
+    }
+    let mut ranges = taken.iter().peekable();
+    missing.retain(|cluster| {
+        while ranges.next_if(|range| range.end <= cluster.start).is_some() {}
+        !ranges
+            .peek()
+            .is_some_and(|range| range.start <= cluster.start)
+    });
+    true
+}
+
+/// Rustket patch: sets `out` to those of `fonts` that can draw `cluster`, going by the characters
+/// they have. None is left out that the shaper would draw it with, which also takes a character
+/// apart, puts characters together and replaces some. The work grows with the length of the
+/// cluster and not with the number of fonts.
+fn fonts_for(cluster: &str, rtl: bool, fonts: &impl CharFonts, out: &mut [u64]) {
+    let mut chars = cluster.chars();
+    let first = chars.next().unwrap_or(' ');
+    #[cfg(not(feature = "swash"))]
+    {
+        fonts.add_all(out);
+        if chars.next().is_none() {
+            fonts_with(first, rtl, fonts, out);
+        }
+    }
+    #[cfg(feature = "swash")]
+    {
+        use swash::text::Codepoint;
+
+        if chars.next().is_none() && first.decompose().chars() == [first] {
+            fonts_with(first, rtl, fonts, out);
+            return;
+        }
+
+        // The canonical parts of the characters, each with the number of its character. Beside a
+        // variation selector the shaper takes every character as it is.
+        let whole =
+            cluster.contains(|c| matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}'));
+        let mut parts: Vec<(usize, char)> = Vec::new();
+        if !whole {
+            for (i, c) in cluster.chars().enumerate() {
+                parts.extend(c.decompose().chars().iter().map(|part| (i, *part)));
+            }
+        }
+        // What the first of them can be put together to, with a bit for each part in it.
+        let forms = composed(&parts[..min(parts.len(), 64)]);
+        let mut form_fonts = alloc::vec![0; forms.len() * out.len()];
+        for ((form, _), set) in forms.iter().zip(form_fonts.chunks_mut(out.len())) {
+            fonts_with(*form, rtl, fonts, set);
+        }
+
+        // Each character as it is, or each of its parts, alone or in one of the forms.
+        fonts.add_all(out);
+        let (mut direct, mut split, mut part_fonts) =
+            (Vec::from(&*out), Vec::from(&*out), Vec::from(&*out));
+        let mut at = 0;
+        for (i, c) in cluster.chars().enumerate() {
+            fonts_with(c, rtl, fonts, &mut direct);
+            if !whole {
+                split.fill(!0);
+                while let Some((_, part)) = parts.get(at).filter(|(owner, _)| *owner == i) {
+                    fonts_with(*part, rtl, fonts, &mut part_fonts);
+                    for ((_, mask), set) in forms.iter().zip(form_fonts.chunks(out.len())) {
+                        if at < 64 && mask & (1 << at) != 0 {
+                            either(&mut part_fonts, set);
+                        }
+                    }
+                    both(&mut split, &part_fonts);
+                    at += 1;
                 }
+                either(&mut direct, &split);
+            }
+            both(out, &direct);
+            if out.iter().all(|word| *word == 0) {
+                return;
             }
         }
     }
+}
 
-    // Debug missing font fallbacks
-    font_iter.check_missing(&line[start_run..end_run]);
+/// Rustket patch: the characters that some of `parts` make together, each with a bit for every part
+/// in it. As in the shaper, marks are first put in the order of their classes.
+#[cfg(feature = "swash")]
+fn composed(parts: &[(usize, char)]) -> Vec<(char, u64)> {
+    use swash::text::Codepoint;
 
-    /*
-    for glyph in glyphs.iter() {
-        log::trace!("'{}': {}, {}, {}, {}", &line[glyph.start..glyph.end], glyph.x_advance, glyph.y_advance, glyph.x_offset, glyph.y_offset);
+    /// More than any cluster of a language makes.
+    const MAX_FORMS: usize = 64;
+
+    let mut sorted: Vec<(u8, usize)> = parts
+        .iter()
+        .enumerate()
+        .map(|(i, (_, c))| (shaper_class(*c), i))
+        .collect();
+    for marks in sorted.chunk_by_mut(|a, b| (a.0 == 0) == (b.0 == 0)) {
+        if marks[0].0 != 0 {
+            marks.sort_by_key(|(class, _)| *class);
+        }
     }
-    */
 
-    // Restore the scripts buffer.
-    font_system.shape_buffer.scripts = scripts;
+    // First the parts themselves, as far as something can follow them.
+    let mut forms: Vec<(char, u64)> = Vec::new();
+    let mut made: Vec<(char, u64)> = Vec::new();
+    for (class, i) in sorted {
+        let c = parts[i].1;
+        for at in 0..forms.len() {
+            let (base, mask) = forms[at];
+            let form = match (base, c) {
+                // The shaper's one exception to the exclusions of Unicode.
+                ('\u{09af}', '\u{09bc}') => Some('\u{09df}'),
+                // `char::compose` makes invalid characters of some pairs with these.
+                (_, '\u{1161}'..='\u{11c2}') => compose_hangul(base, c),
+                (_, '\u{5b4}'..='\u{5c2}') => compose_hebrew(base, c),
+                _ => char::compose(base, c),
+            };
+            if let Some(form) = form.filter(|_| made.len() < MAX_FORMS) {
+                made.push((form, mask | 1 << i));
+                forms.push((form, mask | 1 << i));
+            }
+        }
+        if class == 0 {
+            forms.push((c, 1 << i));
+        }
+    }
+    made
+}
+
+/// Rustket patch: the class by which the shaper sorts a mark. It has an order of its own for Hebrew
+/// points.
+#[cfg(feature = "swash")]
+fn shaper_class(c: char) -> u8 {
+    use swash::text::Codepoint;
+
+    match c.combining_class() {
+        14 => 23,
+        17 => 20,
+        18 => 21,
+        19 => 14,
+        21 => 12,
+        23 => 13,
+        24 => 10,
+        25 => 11,
+        class => class,
+    }
+}
+
+/// Rustket patch: adds the fonts of `other`.
+fn either(set: &mut [u64], other: &[u64]) {
+    for (word, other) in set.iter_mut().zip(other) {
+        *word |= other;
+    }
+}
+
+/// Rustket patch: leaves only the fonts that `other` has too.
+fn both(set: &mut [u64], other: &[u64]) {
+    for (word, other) in set.iter_mut().zip(other) {
+        *word &= other;
+    }
+}
+
+/// Rustket patch: the syllable of a Hangul leading consonant and vowel, or of a syllable without a
+/// trailing consonant and one.
+#[cfg(feature = "swash")]
+fn compose_hangul(a: char, b: char) -> Option<char> {
+    let (a, b) = (u32::from(a), u32::from(b));
+    match (a, b) {
+        (0x1100..=0x1112, 0x1161..=0x1175) => {
+            char::from_u32(0xac00 + ((a - 0x1100) * 21 + (b - 0x1161)) * 28)
+        }
+        (0xac00..=0xd7a3, 0x11a8..=0x11c2) if (a - 0xac00) % 28 == 0 => {
+            char::from_u32(a + (b - 0x11a7))
+        }
+        _ => None,
+    }
+}
+
+/// Rustket patch: the presentation form of a Hebrew letter with a point, as the shaper takes it for
+/// fonts that have the letter or the point only so.
+#[cfg(feature = "swash")]
+fn compose_hebrew(a: char, b: char) -> Option<char> {
+    Some(match (a, b) {
+        ('\u{5d9}', '\u{5b4}') => '\u{fb1d}',
+        ('\u{5f2}', '\u{5b7}') => '\u{fb1f}',
+        ('\u{5e9}', '\u{5c1}') => '\u{fb2a}',
+        ('\u{5e9}', '\u{5c2}') => '\u{fb2b}',
+        ('\u{fb49}', '\u{5c1}') | ('\u{fb2a}', '\u{5bc}') => '\u{fb2c}',
+        ('\u{fb49}', '\u{5c2}') | ('\u{fb2b}', '\u{5bc}') => '\u{fb2d}',
+        ('\u{5d0}', '\u{5b7}') => '\u{fb2e}',
+        ('\u{5d0}', '\u{5b8}') => '\u{fb2f}',
+        ('\u{5d0}'..='\u{5ea}', '\u{5bc}') => {
+            return char::from_u32(0xfb30 + (u32::from(a) - 0x5d0));
+        }
+        ('\u{5d5}', '\u{5b9}') => '\u{fb4b}',
+        ('\u{5d1}', '\u{5bf}') => '\u{fb4c}',
+        ('\u{5db}', '\u{5bf}') => '\u{fb4d}',
+        ('\u{5e4}', '\u{5bf}') => '\u{fb4e}',
+        _ => return None,
+    })
+}
+
+/// Rustket patch: sets `out` to the fonts that draw `c`: those that have it and those with which the
+/// shaper leaves it out or takes the glyph of another character.
+fn fonts_with(c: char, rtl: bool, fonts: &impl CharFonts, out: &mut [u64]) {
+    out.fill(0);
+    fonts.add(c, out);
+    let mut with_both = |a, b| {
+        let (mut set, mut other) = (alloc::vec![0; out.len()], alloc::vec![0; out.len()]);
+        fonts.add(a, &mut set);
+        fonts.add(b, &mut other);
+        both(&mut set, &other);
+        either(out, &set);
+    };
+    match c {
+        // Default ignorable characters.
+        '\u{ad}'
+        | '\u{34f}'
+        | '\u{61c}'
+        | '\u{17b4}'..='\u{17b5}'
+        | '\u{180b}'..='\u{180e}'
+        | '\u{200b}'..='\u{200f}'
+        | '\u{202a}'..='\u{202e}'
+        | '\u{2060}'..='\u{206f}'
+        | '\u{fe00}'..='\u{fe0f}'
+        | '\u{feff}'
+        | '\u{fff0}'..='\u{fff8}'
+        | '\u{1d173}'..='\u{1d17a}'
+        | '\u{e0000}'..='\u{e0fff}' => fonts.add_all(out),
+        // Spaces.
+        '\t' | '\u{a0}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => {
+            fonts.add(' ', out);
+        }
+        '\u{2011}' => fonts.add('\u{2010}', out),
+        // Thai and Lao SARA AM.
+        '\u{e33}' => with_both('\u{e4d}', '\u{e32}'),
+        '\u{eb3}' => with_both('\u{ecd}', '\u{eb2}'),
+        #[cfg(feature = "swash")]
+        _ if rtl => {
+            if let Some(mirrored) = swash::text::Codepoint::mirror(c) {
+                fonts.add(mirrored, out);
+            }
+        }
+        _ => {}
+    }
+}
+
+/// Rustket patch: where to cut the run so that the shaper gets no syllable longer than it can count
+/// (255 characters after it took them apart, each into three at most) and none whose price grows
+/// with the square of its length. Concerned are the scripts whose syllables it looks for. A
+/// syllable of a language is far shorter and is never cut; signs and digits without a letter
+/// between them count as one.
+fn syllable_cuts(line: &str, run: Range<usize>) -> Vec<usize> {
+    const MAX_SYLLABLE: usize = 64;
+
+    let text = &line[run.clone()];
+    let mut cuts = Vec::new();
+    if text.len() <= MAX_SYLLABLE
+        || !text.contains(|c: char| {
+            !matches!(
+                c.script(),
+                Script::Common
+                    | Script::Inherited
+                    | Script::Unknown
+                    | Script::Latin
+                    | Script::Greek
+                    | Script::Cyrillic
+                    | Script::Armenian
+                    | Script::Georgian
+                    | Script::Hebrew
+                    | Script::Arabic
+                    | Script::Syriac
+                    | Script::Han
+                    | Script::Hiragana
+                    | Script::Katakana
+                    | Script::Hangul
+            )
+        })
+    {
+        return cuts;
+    }
+    let mut length = 0;
+    // Whether a letter would belong to the syllable before it.
+    #[cfg(feature = "swash")]
+    let mut joins = true;
+    #[cfg_attr(not(feature = "swash"), allow(unused_variables))]
+    for (i, c) in text.char_indices() {
+        #[cfg(feature = "swash")]
+        {
+            use swash::text::{Category, Codepoint};
+
+            // Thai and Lao SARA AM are letters that are drawn on the one before them.
+            joins |= c.combining_class() == 9 || matches!(c, '\u{e33}' | '\u{eb3}');
+            // Only a letter starts a new syllable for sure: signs and digits may belong to the
+            // one before them.
+            if matches!(
+                c.category(),
+                Category::Letter
+                    | Category::CasedLetter
+                    | Category::LowercaseLetter
+                    | Category::UppercaseLetter
+                    | Category::TitlecaseLetter
+                    | Category::ModifierLetter
+                    | Category::OtherLetter
+            ) {
+                if !joins {
+                    length = 0;
+                }
+                joins = false;
+            }
+        }
+        if length == MAX_SYLLABLE {
+            cuts.push(run.start + i);
+            length = 0;
+        }
+        length += 1;
+    }
+    cuts
 }
 
 #[cfg(feature = "shape-run-cache")]
@@ -868,6 +1344,29 @@
     }
 }
 
+/// Rustket patch: the parts of a word that stay together where it is broken over several lines, as
+/// the number of their glyphs and their width. A part is a cluster as the shaper makes them: the
+/// glyphs of one letter with its marks, or of a syllable or a part of one, which stand next to each
+/// other also in right-to-left text. Only a cluster wider than the line falls apart into its glyphs.
+fn pieces(
+    glyphs: &[ShapeGlyph],
+    font_size: f32,
+    width_opt: Option<f32>,
+) -> impl DoubleEndedIterator<Item = (usize, f32)> + '_ {
+    let width = move |piece: &[ShapeGlyph]| {
+        piece
+            .iter()
+            .fold(0.0, |width, glyph| width + glyph.width(font_size))
+    };
+    glyphs
+        .chunk_by(|a, b| a.start == b.start)
+        .flat_map(move |cluster| {
+            let fits = width(cluster) <= width_opt.unwrap_or(f32::INFINITY);
+            cluster.chunks(if fits { cluster.len() } else { 1 })
+        })
+        .map(move |piece| (piece.len(), width(piece)))
+}
+
 /// A shaped line (or paragraph)
 #[derive(Clone, Debug)]
 pub struct ShapeLine {
@@ -907,11 +1406,7 @@
     }
 
     /// Shape a line into a set of spans, using a scratch buffer. If [`unicode_bidi::BidiInfo`]
-    /// detects multiple paragraphs, they will be joined.
-    ///
-    /// # Panics
-    ///
-    /// Will panic if `line` contains multiple paragraphs that do not have matching direction
+    /// detects multiple paragraphs, they will be joined, all with the direction of the first one.
     pub fn new(
         font_system: &mut FontSystem,
         line: &str,
@@ -927,10 +1422,6 @@
     /// See [`Self::new`].
     ///
     /// Reuses as much of the pre-existing internal allocations as possible.
-    ///
-    /// # Panics
-    ///
-    /// Will panic if `line` contains multiple paragraphs that do not have matching direction
     pub fn build(
         &mut self,
         font_system: &mut FontSystem,
@@ -946,12 +1437,17 @@
         cached_spans.clear();
         cached_spans.extend(spans.drain(..).rev());
 
-        let bidi = unicode_bidi::BidiInfo::new(line, None);
-        let rtl = if bidi.paragraphs.is_empty() {
-            false
-        } else {
-            bidi.paragraphs[0].level.is_rtl()
-        };
+        let mut bidi = unicode_bidi::BidiInfo::new(line, None);
+        let first_level = bidi.paragraphs.first().map(|para| para.level);
+        let rtl = first_level.is_some_and(|level| level.is_rtl());
+        // Rustket patch: a line has one direction, that of its first paragraph.
+        if bidi
+            .paragraphs
+            .iter()
+            .any(|para| Some(para.level) != first_level)
+        {
+            bidi = unicode_bidi::BidiInfo::new(line, first_level);
+        }
 
         log::trace!("Line {}: '{}'", if rtl { "RTL" } else { "LTR" }, line);
 
@@ -961,19 +1457,15 @@
 
             let line_range = para_info.range.clone();
             let levels = Self::adjust_levels(&unicode_bidi::Paragraph::new(&bidi, para_info));
+            font_system.work.levels += levels.len();
 
             // Find consecutive level runs. We use this to create Spans.
             // Each span is a set of characters with equal levels.
             let mut start = line_range.start;
-            let mut run_level = levels[start];
-            spans.reserve(line_range.end - start + 1);
+            let mut run_level = levels[0];
+            spans.reserve(levels.len() + 1);
 
-            for (i, &new_level) in levels
-                .iter()
-                .enumerate()
-                .take(line_range.end)
-                .skip(start + 1)
-            {
+            for (i, &new_level) in (line_range.start..).zip(&levels).skip(1) {
                 if new_level != run_level {
                     // End of the previous run, start of a new one.
                     let mut span = cached_spans.pop().unwrap_or_else(ShapeSpan::empty);
@@ -1029,19 +1521,18 @@
     }
 
     // A modified version of first part of unicode_bidi::bidi_info::visual_run
+    // Rustket patch: the levels of the paragraph's own bytes, not of the whole line.
     fn adjust_levels(para: &unicode_bidi::Paragraph) -> Vec<unicode_bidi::Level> {
         use unicode_bidi::BidiClass::{B, BN, FSI, LRE, LRI, LRO, PDF, PDI, RLE, RLI, RLO, S, WS};
-        let text = para.info.text;
-        let levels = &para.info.levels;
-        let original_classes = &para.info.original_classes;
-
-        let mut levels = levels.clone();
-        let line_classes = &original_classes[..];
+        let range = para.para.range.clone();
+        let text = &para.info.text[range.clone()];
+        let line_classes = &para.info.original_classes[range.clone()];
+        let mut levels = para.info.levels[range.clone()].to_vec();
         let line_levels = &mut levels[..];
 
         // Reset some whitespace chars to paragraph level.
         // <http://www.unicode.org/reports/tr9/#L1>
-        let mut reset_from: Option<usize> = Some(0);
+        let mut reset_from: Option<usize> = (range.start == 0).then_some(0);
         let mut reset_to: Option<usize> = None;
         for (i, c) in text.char_indices() {
             match line_classes[i] {
@@ -1112,7 +1603,10 @@
         // <http://www.unicode.org/reports/tr9/#L2>
 
         // Stop at the lowest *odd* level.
-        min_level = min_level.new_lowest_ge_rtl().expect("Level error");
+        // Rustket patch: none above the deepest level, so there is nothing to turn around.
+        let Ok(min_level) = min_level.new_lowest_ge_rtl() else {
+            return runs;
+        };
 
         while max_level >= min_level {
             // Look for the start of a sequence of consecutive runs of max_level or higher.
@@ -1176,6 +1670,10 @@
         layout_lines: &mut Vec<LayoutLine>,
         match_mono_width: Option<f32>,
     ) {
+        // Rustket patch: an endless width is no width, or the glyphs of a right-to-left line
+        // start at infinity.
+        let width_opt = width_opt.filter(|width| *width != f32::INFINITY);
+
         fn add_to_visual_line(
             vl: &mut VisualLine,
             span_index: usize,
@@ -1291,20 +1789,23 @@
                                 number_of_blanks = 0;
                                 word_range_width = 0.;
 
-                                fitting_start = (i, 0);
+                                // Rustket patch: (i, 0) left out the word's last piece.
+                                fitting_start = (i + 1, 0);
                             }
 
-                            for (glyph_i, glyph) in word.glyphs.iter().enumerate().rev() {
-                                let glyph_width = glyph.width(font_size);
-                                if current_visual_line.w + (word_range_width + glyph_width)
+                            let mut end = word.glyphs.len();
+                            for (count, piece_width) in
+                                pieces(&word.glyphs, font_size, width_opt).rev()
+                            {
+                                if current_visual_line.w + (word_range_width + piece_width)
                                     <= width_opt.unwrap_or(f32::INFINITY)
                                 {
-                                    word_range_width += glyph_width;
+                                    word_range_width += piece_width;
                                 } else {
                                     add_to_visual_line(
                                         &mut current_visual_line,
                                         span_index,
-                                        (i, glyph_i + 1),
+                                        (i, end),
                                         fitting_start,
                                         word_range_width,
                                         number_of_blanks,
@@ -1314,9 +1815,10 @@
                                         cached_visual_lines.pop().unwrap_or_default();
 
                                     number_of_blanks = 0;
-                                    word_range_width = glyph_width;
-                                    fitting_start = (i, glyph_i + 1);
+                                    word_range_width = piece_width;
+                                    fitting_start = (i, end);
                                 }
+                                end -= count;
                             }
                         } else {
                             // Wrap::Word, Wrap::WordOrGlyph
@@ -1418,18 +1920,18 @@
                                 fitting_start = (i, 0);
                             }
 
-                            for (glyph_i, glyph) in word.glyphs.iter().enumerate() {
-                                let glyph_width = glyph.width(font_size);
-                                if current_visual_line.w + (word_range_width + glyph_width)
+                            let mut start = 0;
+                            for (count, piece_width) in pieces(&word.glyphs, font_size, width_opt) {
+                                if current_visual_line.w + (word_range_width + piece_width)
                                     <= width_opt.unwrap_or(f32::INFINITY)
                                 {
-                                    word_range_width += glyph_width;
+                                    word_range_width += piece_width;
                                 } else {
                                     add_to_visual_line(
                                         &mut current_visual_line,
                                         span_index,
                                         fitting_start,
-                                        (i, glyph_i),
+                                        (i, start),
                                         word_range_width,
                                         number_of_blanks,
                                     );
@@ -1438,9 +1940,10 @@
                                         cached_visual_lines.pop().unwrap_or_default();
 
                                     number_of_blanks = 0;
-                                    word_range_width = glyph_width;
-                                    fitting_start = (i, glyph_i);
+                                    word_range_width = piece_width;
+                                    fitting_start = (i, start);
                                 }
+                                start += count;
                             }
                         } else {
                             // Wrap::Word, Wrap::WordOrGlyph
```

## Updating or dropping it

- Drop the directory and the `[patch.crates-io]` entry once iced depends on a release with which
  `text_engine.rs` passes (without the tests that read `shape_work`).
- When iced moves to another release, re-copy it from
  `~/.cargo/registry/src/*/cosmic-text-<version>`, re-apply the diff, update the version here and
  run `cargo tree -i cosmic-text` (it must print the `vendor/cosmic-text` path). A version iced
  requires that the copy does not satisfy makes Cargo ignore the patch with a warning; the test
  `cosmic_text_patch` then fails.
- The copy is not a workspace member, so `cargo fmt --all` and `cargo clippy --workspace` skip it.

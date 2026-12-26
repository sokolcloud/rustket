# Vendored iced_graphics 0.14.0 (Rustket patch)

This is iced_graphics 0.14.0, as published on crates.io with changes in `src/damage.rs`,
`src/text.rs`, `src/text/editor.rs` and `src/text/paragraph.rs`, each marked "Rustket patch".
`Cargo.lock` is left out. The published crate carries no licence file: `LICENSE` is the one of the
iced 0.14.0 release it belongs to. The root `Cargo.toml` wires the crate in for every build and
keeps it out of the workspace:

```toml
[workspace]
exclude = ["vendor/cosmic-text", "vendor/iced_graphics", "vendor/iced_tiny_skia", "vendor/winit"]

[patch.crates-io]
iced_graphics = { path = "vendor/iced_graphics" }
iced_tiny_skia = { path = "vendor/iced_tiny_skia" }
```

## Why

- The published editor ended the client when the cursor stood in a right-to-left line at a number:
  it took the glyphs of a line for sorted by their place in the text, which they are not where both
  directions meet. The cursor now stands at the edge of the letter it belongs to, whatever the
  direction of the letter and of the line, and a selection covers the selected letters, in as many
  pieces as they make on the line.
- `damage::group` dropped changed places less than a pixel wide, so the software renderer
  (`vendor/iced_tiny_skia`) left them as they were.
- The cursor at the very start of a right-to-left line stood on the edge of the field, where it is
  not seen; it is kept one pixel inside.
- A cursor in sight stays in sight when the editor's size, font or wrapping changes; a view that the
  wheel has turned away from the cursor stays as it is. The published editor kept its scroll alone,
  so in a field that got narrower the cursor was below the last line shown until a key moved it.
- `placed_bounds` and `piled_marks` tell the software renderer how far the marks of a text stand
  from its lines.
- Two texts counted as the same when their size was the same, so the software renderer did not
  repaint two texts of one size that changed places.

## Updating or dropping

To update, copy the release that iced uses over this directory, drop `Cargo.lock`, keep
`LICENSE` and this file, apply the diff again, and run the tests
`crates/rustket-ui/tests/text_engine.rs` and `software_drawing.rs`. Drop the copy (this directory, its
line in `exclude`, its `[patch.crates-io]` entry and its test in
`crates/rustket/tests/packaging.rs`) once those tests pass with the published release.

## The diff

```diff
--- iced_graphics-0.14.0/src/damage.rs
+++ vendor/iced_graphics/src/damage.rs
@@ -54,10 +54,10 @@
     });
 
     let mut output = Vec::new();
+    // Rustket patch: a region narrower than a pixel is on the screen too.
     let mut scaled = damage
         .into_iter()
-        .filter_map(|region| region.intersection(&bounds))
-        .filter(|region| region.width >= 1.0 && region.height >= 1.0);
+        .filter_map(|region| region.intersection(&bounds));
 
     if let Some(mut current) = scaled.next() {
         for region in scaled {
--- iced_graphics-0.14.0/src/text.rs
+++ vendor/iced_graphics/src/text.rs
@@ -214,6 +214,53 @@
     (Size::new(width, height), has_rtl)
 }
 
+/// Rustket patch: where the lines of the given [`cosmic_text::Buffer`], of the
+/// given size, stand once their glyphs are moved to their places. Marks piled
+/// up on a letter leave the size of the text by any distance.
+pub fn placed_bounds(buffer: &cosmic_text::Buffer, size: Size) -> Rectangle {
+    let (mut left, mut top) = (0.0_f32, 0.0_f32);
+    let (mut right, mut bottom) = (size.width, size.height);
+
+    for run in buffer.layout_runs() {
+        for glyph in run.glyphs {
+            if glyph.x_offset == 0.0 && glyph.y_offset == 0.0 {
+                continue;
+            }
+
+            let x = glyph.x + glyph.x_offset * glyph.font_size;
+            let y = run.line_top + glyph.y - glyph.y_offset * glyph.font_size;
+
+            left = left.min(x);
+            right = right.max(x + glyph.w);
+            top = top.min(y);
+            bottom = bottom.max(y + run.line_height);
+        }
+    }
+
+    Rectangle {
+        x: left,
+        y: top,
+        width: right - left,
+        height: bottom - top,
+    }
+}
+
+/// Rustket patch: the most characters that `content` puts on one letter, for a
+/// text that is not laid out yet. One mark is nothing special.
+pub fn piled_marks(content: &str) -> usize {
+    use unicode_segmentation::UnicodeSegmentation;
+
+    if content.is_ascii() {
+        return 0;
+    }
+
+    content
+        .graphemes(true)
+        .map(|letter| letter.chars().count().saturating_sub(2))
+        .max()
+        .unwrap_or(0)
+}
+
 /// Aligns the given [`cosmic_text::Buffer`] with the given [`Alignment`]
 /// and returns its minimum [`Size`].
 pub fn align(
--- iced_graphics-0.14.0/src/text/editor.rs
+++ vendor/iced_graphics/src/text/editor.rs
@@ -174,20 +174,16 @@
                         )
                     })
                     .enumerate()
-                    .filter_map(|(visual_line, (x, width))| {
-                        if width > 0.0 {
-                            Some(Rectangle {
-                                x,
-                                width,
-                                y: (visual_line as i32 + visual_lines_offset)
-                                    as f32
-                                    * line_height
-                                    - buffer.scroll().vertical,
-                                height: line_height,
-                            })
-                        } else {
-                            None
-                        }
+                    .flat_map(|(visual_line, parts)| {
+                        parts.into_iter().map(move |(x, width)| Rectangle {
+                            x,
+                            width,
+                            y: (visual_line as i32 + visual_lines_offset)
+                                as f32
+                                * line_height
+                                - buffer.scroll().vertical,
+                            height: line_height,
+                        })
                     })
                     .collect();
 
@@ -207,57 +203,10 @@
                 let layout =
                     line.layout_opt().expect("Line layout should be cached");
 
-                let mut lines = layout.iter().enumerate();
-
-                let (visual_line, offset) = lines
-                    .find_map(|(i, line)| {
-                        let start = line
-                            .glyphs
-                            .first()
-                            .map(|glyph| glyph.start)
-                            .unwrap_or(0);
-                        let end = line
-                            .glyphs
-                            .last()
-                            .map(|glyph| glyph.end)
-                            .unwrap_or(0);
-
-                        let is_cursor_before_start = start > cursor.index;
-
-                        let is_cursor_before_end = match cursor.affinity {
-                            cosmic_text::Affinity::Before => {
-                                cursor.index <= end
-                            }
-                            cosmic_text::Affinity::After => cursor.index < end,
-                        };
-
-                        if is_cursor_before_start {
-                            // Sometimes, the glyph we are looking for is right
-                            // between lines. This can happen when a line wraps
-                            // on a space.
-                            // In that case, we can assume the cursor is at the
-                            // end of the previous line.
-                            // i is guaranteed to be > 0 because `start` is always
-                            // 0 for the first line, so there is no way for the
-                            // cursor to be before it.
-                            Some((i - 1, layout[i - 1].w))
-                        } else if is_cursor_before_end {
-                            let offset = line
-                                .glyphs
-                                .iter()
-                                .take_while(|glyph| cursor.index > glyph.start)
-                                .map(|glyph| glyph.w)
-                                .sum();
-
-                            Some((i, offset))
-                        } else {
-                            None
-                        }
-                    })
-                    .unwrap_or((
-                        layout.len().saturating_sub(1),
-                        layout.last().map(|line| line.w).unwrap_or(0.0),
-                    ));
+                let (visual_line, offset) = caret(layout, cursor);
+                // Rustket patch: the line of a right-to-left text starts at
+                // the very edge, where the cursor would not be seen.
+                let offset = offset.min(internal.bounds.width - 1.0).max(0.0);
 
                 Selection::Caret(Point::new(
                     offset,
@@ -556,6 +505,24 @@
             let mut font_system =
                 text::font_system().write().expect("Write font system");
 
+            // Rustket patch: a cursor in sight stays in sight when the text
+            // is laid out anew. One that was scrolled away stays away. In a
+            // field without a height (a minimized window) nothing is in sight.
+            let buffer = buffer_from_editor(&internal.editor);
+            let is_followed = new_bounds.height > 0.0
+                && (new_bounds != internal.bounds
+                    || new_font != internal.font
+                    || new_size.0 != buffer.metrics().font_size
+                    || new_line_height.to_absolute(new_size).0
+                        != buffer.metrics().line_height
+                    || text::to_wrap(new_wrapping) != buffer.wrap()
+                    || font_system.version() != internal.version)
+                && is_cursor_in_sight(
+                    buffer,
+                    internal.editor.cursor(),
+                    internal.bounds.height,
+                );
+
             let buffer = buffer_mut_from_editor(&mut internal.editor);
 
             if font_system.version() != internal.version {
@@ -627,6 +594,13 @@
                 new_highlighter.change_line(topmost_line_changed);
             }
 
+            if is_followed {
+                let cursor = internal.editor.cursor();
+
+                buffer_mut_from_editor(&mut internal.editor)
+                    .shape_until_cursor(font_system.raw(), cursor, false);
+            }
+
             internal.editor.shape_as_needed(font_system.raw(), false);
         });
     }
@@ -771,60 +745,156 @@
 
 impl PartialEq for Weak {
     fn eq(&self, other: &Self) -> bool {
-        match (self.raw.upgrade(), other.raw.upgrade()) {
-            (Some(p1), Some(p2)) => p1 == p2,
-            _ => false,
-        }
+        // Rustket patch: the same text, not only one of the same size.
+        self.raw.strong_count() > 0 && self.raw.ptr_eq(&other.raw)
     }
 }
 
+/// Rustket patch: the parts of each visual line that are selected. A selection
+/// over text of both directions may have several in one line.
 fn highlight_line(
     line: &cosmic_text::BufferLine,
     from: usize,
     to: usize,
-) -> impl Iterator<Item = (f32, f32)> + '_ {
+) -> impl Iterator<Item = Vec<(f32, f32)>> + '_ {
     let layout = line.layout_opt().map(Vec::as_slice).unwrap_or_default();
 
     layout.iter().map(move |visual_line| {
-        let start = visual_line
-            .glyphs
-            .first()
-            .map(|glyph| glyph.start)
-            .unwrap_or(0);
-        let end = visual_line
-            .glyphs
-            .last()
-            .map(|glyph| glyph.end)
-            .unwrap_or(0);
-
-        let range = start.max(from)..end.min(to);
-
-        if range.is_empty() {
-            (0.0, 0.0)
-        } else if range.start == start && range.end == end {
-            (0.0, visual_line.w)
-        } else {
-            let first_glyph = visual_line
-                .glyphs
-                .iter()
-                .position(|glyph| range.start <= glyph.start)
-                .unwrap_or(0);
-
-            let mut glyphs = visual_line.glyphs.iter();
-
-            let x =
-                glyphs.by_ref().take(first_glyph).map(|glyph| glyph.w).sum();
-
-            let width: f32 = glyphs
-                .take_while(|glyph| range.end > glyph.start)
-                .map(|glyph| glyph.w)
-                .sum();
+        const GAP: f32 = 0.1;
+
+        let mut parts: Vec<(f32, f32)> = Vec::new();
+
+        for glyph in &visual_line.glyphs {
+            if glyph.end <= from || glyph.start >= to || glyph.w <= 0.0 {
+                continue;
+            }
+
+            match parts.last_mut() {
+                Some((x, width)) if (*x + *width - glyph.x).abs() < GAP => {
+                    *width += glyph.w;
+                }
+                Some((x, width))
+                    if (glyph.x + glyph.w - *x).abs() < GAP =>
+                {
+                    *x = glyph.x;
+                    *width += glyph.w;
+                }
+                _ => parts.push((glyph.x, glyph.w)),
+            }
+        }
+
+        parts
+    })
+}
 
-            (x, width)
+/// Rustket patch: the visual line of the cursor and its place in it.
+///
+/// The glyphs of a line stand in the order they are drawn, so the first one is
+/// not always the one its text starts with: in a right-to-left line that
+/// begins with a number, it is the last digit.
+fn caret(
+    layout: &[cosmic_text::LayoutLine],
+    cursor: cosmic_text::Cursor,
+) -> (usize, f32) {
+    let index = cursor.index;
+    let end_of = |line: &cosmic_text::LayoutLine| {
+        line.glyphs.iter().map(|glyph| glyph.end).max().unwrap_or(0)
+    };
+
+    for (i, line) in layout.iter().enumerate() {
+        let start = line.glyphs.iter().map(|glyph| glyph.start).min();
+        let end = end_of(line);
+
+        if start.unwrap_or(0) > index {
+            // Sometimes, the glyph we are looking for is right
+            // between lines. This can happen when a line wraps
+            // on a space.
+            // In that case, we can assume the cursor is at the
+            // end of the previous line.
+            let i = i.saturating_sub(1);
+            return (i, glyph_edge(&layout[i], end_of(&layout[i]), true));
         }
+
+        match cursor.affinity {
+            cosmic_text::Affinity::Before if index <= end => {
+                return (i, glyph_edge(line, index, true));
+            }
+            cosmic_text::Affinity::After if index < end => {
+                return (i, glyph_edge(line, index, false));
+            }
+            _ => {}
+        }
+    }
+
+    layout.last().map_or((0, 0.0), |line| {
+        (layout.len() - 1, glyph_edge(line, end_of(line), true))
     })
 }
 
+/// Rustket patch: whether a part of the cursor's visual line is shown.
+fn is_cursor_in_sight(
+    buffer: &cosmic_text::Buffer,
+    cursor: cosmic_text::Cursor,
+    height: f32,
+) -> bool {
+    let Some(layout) = buffer
+        .lines
+        .get(cursor.line)
+        .and_then(cosmic_text::BufferLine::layout_opt)
+    else {
+        return false;
+    };
+
+    let (visual_line, _) = caret(layout, cursor);
+    let line_height = buffer.metrics().line_height;
+    let top = (visual_lines_offset(cursor.line, buffer) + visual_line as i32)
+        as f32
+        * line_height
+        - buffer.scroll().vertical;
+
+    top < height && top + line_height > 0.0
+}
+
+/// Rustket patch: where the text before `index` ends, or, where that is not
+/// the same place, the text after it begins.
+fn glyph_edge(
+    line: &cosmic_text::LayoutLine,
+    index: usize,
+    before: bool,
+) -> f32 {
+    let mut ends = None;
+    let mut begins = None;
+
+    for glyph in &line.glyphs {
+        let (left, right) = (glyph.x, glyph.x + glyph.w);
+        let is_rtl = glyph.level.is_rtl();
+
+        // Several glyphs may stand for the same characters.
+        if glyph.start < index && index <= glyph.end {
+            let edge = ends.get_or_insert(if is_rtl { left } else { right });
+            *edge = if is_rtl {
+                edge.min(left)
+            } else {
+                edge.max(right)
+            };
+        } else if glyph.start == index {
+            let edge = begins.get_or_insert(if is_rtl { right } else { left });
+            *edge = if is_rtl {
+                edge.max(right)
+            } else {
+                edge.min(left)
+            };
+        }
+    }
+
+    if before {
+        ends.or(begins)
+    } else {
+        begins.or(ends)
+    }
+    .unwrap_or(0.0)
+}
+
 fn visual_lines_offset(line: usize, buffer: &cosmic_text::Buffer) -> i32 {
     let scroll = buffer.scroll();
 
--- iced_graphics-0.14.0/src/text/paragraph.rs
+++ vendor/iced_graphics/src/text/paragraph.rs
@@ -24,6 +24,8 @@
     align_y: alignment::Vertical,
     bounds: Size,
     min_bounds: Size,
+    // Rustket patch: see `text::placed_bounds`.
+    placed_bounds: Rectangle,
     version: text::Version,
 }
 
@@ -49,6 +51,7 @@
         Weak {
             raw: Arc::downgrade(paragraph),
             min_bounds: paragraph.min_bounds,
+            placed_bounds: paragraph.placed_bounds,
             align_x: paragraph.align_x,
             align_y: paragraph.align_y,
         }
@@ -94,6 +97,7 @@
 
         let min_bounds =
             text::align(&mut buffer, font_system.raw(), text.align_x);
+        let placed_bounds = text::placed_bounds(&buffer, min_bounds);
 
         Self(Arc::new(Internal {
             buffer,
@@ -104,6 +108,7 @@
             wrapping: text.wrapping,
             bounds: text.bounds,
             min_bounds,
+            placed_bounds,
             version: font_system.version(),
         }))
     }
@@ -165,6 +170,7 @@
 
         let min_bounds =
             text::align(&mut buffer, font_system.raw(), text.align_x);
+        let placed_bounds = text::placed_bounds(&buffer, min_bounds);
 
         Self(Arc::new(Internal {
             buffer,
@@ -175,6 +181,7 @@
             wrapping: text.wrapping,
             bounds: text.bounds,
             min_bounds,
+            placed_bounds,
             version: font_system.version(),
         }))
     }
@@ -199,6 +206,8 @@
 
         paragraph.bounds = new_bounds;
         paragraph.min_bounds = min_bounds;
+        paragraph.placed_bounds =
+            text::placed_bounds(&paragraph.buffer, min_bounds);
     }
 
     fn compare(&self, text: Text<()>) -> core::text::Difference {
@@ -438,6 +447,7 @@
             align_y: alignment::Vertical::Top,
             bounds: Size::ZERO,
             min_bounds: Size::ZERO,
+            placed_bounds: Rectangle::default(),
             version: text::Version::default(),
         }
     }
@@ -449,6 +459,8 @@
     raw: sync::Weak<Internal>,
     /// The minimum bounds of the [`Paragraph`].
     pub min_bounds: Size,
+    /// Rustket patch: see [`text::placed_bounds`].
+    pub placed_bounds: Rectangle,
     /// The horizontal alignment of the [`Paragraph`].
     pub align_x: Alignment,
     /// The vertical alignment of the [`Paragraph`].
@@ -464,9 +476,7 @@
 
 impl PartialEq for Weak {
     fn eq(&self, other: &Self) -> bool {
-        match (self.raw.upgrade(), other.raw.upgrade()) {
-            (Some(p1), Some(p2)) => p1 == p2,
-            _ => false,
-        }
+        // Rustket patch: the same text, not only one of the same size.
+        self.raw.strong_count() > 0 && self.raw.ptr_eq(&other.raw)
     }
 }
```

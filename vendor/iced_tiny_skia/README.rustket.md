# Vendored iced_tiny_skia 0.14.1 (Rustket patch)

This is iced_tiny_skia 0.14.1, iced's software renderer, as published on crates.io with changes in
`src/engine.rs`, `src/layer.rs`, `src/lib.rs`, `src/primitive.rs`, `src/raster.rs`, `src/text.rs`,
`src/vector.rs` and `src/window/compositor.rs`, each marked "Rustket patch". `Cargo.lock` is left out. The published
crate carries no licence file: `LICENSE` is the one of the iced 0.14.0 release it belongs to. The
root `Cargo.toml` wires the crate in for every build and keeps it out of the workspace:

```toml
[workspace]
exclude = ["vendor/cosmic-text", "vendor/iced_graphics", "vendor/iced_tiny_skia", "vendor/winit"]

[patch.crates-io]
iced_graphics = { path = "vendor/iced_graphics" }
iced_tiny_skia = { path = "vendor/iced_tiny_skia" }
```

## Why

The renderer draws only the parts of a frame that changed. In the published release a frame drawn
so did not show what a whole one would. Worst was the shadow of a dialog, a menu or a toast: it was
drawn over its whole area at every repaint, also where the frame before had not been cleared, so it
got darker with each blink of a cursor or turn of a spinner, and only the small places that had
really been repainted kept their colour and stood out as light squares.

What holds now: a frame drawn in parts shows the same as one drawn whole, but for the rounding of
translucent colours (up to 4 of 255 levels in the tests).

- A shadow is drawn only in the part being repainted. It counts as part of its quad: it is drawn
  when only the shadow is in that part, and repainted when the quad moves or goes.
- A part being repainted, and a clip, cover whole pixels, so that no pixel is cleared but drawn in
  part, or drawn on twice. An edge that rounding puts a hair beside a whole pixel counts as on it.
- No glyph is drawn outside of the part being repainted or of its clip, wherever it stands: marks
  piled up on one letter leave their line by any distance and were drawn over what lies above it.
- A text is repainted with the ink that leaves its line, in its place by its alignment and by its
  own transformation, and with its piled marks where they stand (reckoned from their number for a
  cached text, which is laid out only when it is drawn). A cached text keeps to its own clip.
- A border more than twice as wide as a corner's radius is drawn in its place like the others, no
  longer as a picture put at whole logical pixels.
- A drawn line counts with its width, a turned image with the area it covers.
- An enlarged image stands at its bounds, not at the next whole pixel of its source.
- A letter or a vector image that the window's upper or left edge cuts is only cut: its last row or
  column was drawn twice.
- A change of the background colour repaints the window for each buffer the system shows in turn.

It does not repaint more of the window than before: a changed place grows by at most a pixel on
each side, a text by the ink beside its line, a quad with a shadow by its shadow.

## Updating or dropping

To update, copy the release that iced uses over this directory, drop `Cargo.lock`, keep
`LICENSE` and this file, apply the diff again, and run the tests
`crates/rustket-ui/tests/software_drawing.rs`. Drop the copy (this directory, its
line in `exclude`, its `[patch.crates-io]` entry and its test in
`crates/rustket/tests/packaging.rs`) once those tests pass with the published release.

## The diff

```diff
--- iced_tiny_skia-0.14.1/src/engine.rs
+++ vendor/iced_tiny_skia/src/engine.rs
@@ -38,7 +38,8 @@
     ) {
         let physical_bounds = quad.bounds * transformation;
 
-        if !clip_bounds.intersects(&physical_bounds) {
+        // Rustket patch: a shadow may be visible where its quad is not.
+        if !clip_bounds.intersects(&(quad_ink(quad) * transformation)) {
             return;
         }
 
@@ -67,12 +68,12 @@
         let shadow = quad.shadow;
 
         if shadow.color.a > 0.0 {
-            let shadow_bounds = Rectangle {
-                x: quad.bounds.x + shadow.offset.x - shadow.blur_radius,
-                y: quad.bounds.y + shadow.offset.y - shadow.blur_radius,
-                width: quad.bounds.width + shadow.blur_radius * 2.0,
-                height: quad.bounds.height + shadow.blur_radius * 2.0,
-            } * transformation;
+            // Rustket patch: only the pixels of the clip bounds; the others
+            // were not cleared, and a shadow drawn there again gets darker.
+            let shadow_bounds = (shadow_bounds(quad) * transformation)
+                .intersection(&snap_out(clip_bounds))
+                .map(snap_out)
+                .unwrap_or_default();
 
             let radii = fill_border_radius
                 .into_iter()
@@ -202,39 +203,26 @@
         );
 
         if border_width > 0.0 {
-            // Border path is offset by half the border width
-            let border_bounds = Rectangle {
-                x: quad.bounds.x + border_width / 2.0,
-                y: quad.bounds.y + border_width / 2.0,
-                width: quad.bounds.width - border_width,
-                height: quad.bounds.height - border_width,
+            // Rustket patch: the ring between the outline and the inner edge,
+            // at its place in one piece; a border wider than twice the radius
+            // was drawn as a picture put at whole logical pixels.
+            let inner_bounds = Rectangle {
+                x: quad.bounds.x + border_width,
+                y: quad.bounds.y + border_width,
+                width: (quad.bounds.width - border_width * 2.0).max(0.0),
+                height: (quad.bounds.height - border_width * 2.0).max(0.0),
             };
 
-            // Make sure the border radius is correct
-            let mut border_radius = <[f32; 4]>::from(quad.border.radius);
-            let mut is_simple_border = true;
-
-            for radius in &mut border_radius {
-                *radius = if *radius == 0.0 {
-                    // Path should handle this fine
-                    0.0
-                } else if *radius > border_width / 2.0 {
-                    *radius - border_width / 2.0
-                } else {
-                    is_simple_border = false;
-                    0.0
-                }
-                .min(border_bounds.width / 2.0)
-                .min(border_bounds.height / 2.0);
-            }
+            let inner_radius =
+                fill_border_radius.map(|radius| (radius - border_width).max(0.0));
 
-            // Stroking a path works well in this case
-            if is_simple_border {
-                let border_path =
-                    rounded_rectangle(border_bounds, border_radius);
+            let mut ring = tiny_skia::PathBuilder::new();
+            ring.push_path(&path);
+            ring.push_path(&rounded_rectangle(inner_bounds, inner_radius));
 
-                pixels.stroke_path(
-                    &border_path,
+            if let Some(ring) = ring.finish() {
+                pixels.fill_path(
+                    &ring,
                     &tiny_skia::Paint {
                         shader: tiny_skia::Shader::SolidColor(into_color(
                             quad.border.color,
@@ -242,74 +230,7 @@
                         anti_alias: true,
                         ..tiny_skia::Paint::default()
                     },
-                    &tiny_skia::Stroke {
-                        width: border_width,
-                        ..tiny_skia::Stroke::default()
-                    },
-                    transform,
-                    clip_mask,
-                );
-            } else {
-                // Draw corners that have too small border radii as having no border radius,
-                // but mask them with the rounded rectangle with the correct border radius.
-                let mut temp_pixmap = tiny_skia::Pixmap::new(
-                    quad.bounds.width as u32,
-                    quad.bounds.height as u32,
-                )
-                .unwrap();
-
-                let mut quad_mask = tiny_skia::Mask::new(
-                    quad.bounds.width as u32,
-                    quad.bounds.height as u32,
-                )
-                .unwrap();
-
-                let zero_bounds = Rectangle {
-                    x: 0.0,
-                    y: 0.0,
-                    width: quad.bounds.width,
-                    height: quad.bounds.height,
-                };
-                let path = rounded_rectangle(zero_bounds, fill_border_radius);
-
-                quad_mask.fill_path(
-                    &path,
                     tiny_skia::FillRule::EvenOdd,
-                    true,
-                    transform,
-                );
-                let path_bounds = Rectangle {
-                    x: border_width / 2.0,
-                    y: border_width / 2.0,
-                    width: quad.bounds.width - border_width,
-                    height: quad.bounds.height - border_width,
-                };
-
-                let border_radius_path =
-                    rounded_rectangle(path_bounds, border_radius);
-
-                temp_pixmap.stroke_path(
-                    &border_radius_path,
-                    &tiny_skia::Paint {
-                        shader: tiny_skia::Shader::SolidColor(into_color(
-                            quad.border.color,
-                        )),
-                        anti_alias: true,
-                        ..tiny_skia::Paint::default()
-                    },
-                    &tiny_skia::Stroke {
-                        width: border_width,
-                        ..tiny_skia::Stroke::default()
-                    },
-                    transform,
-                    Some(&quad_mask),
-                );
-
-                pixels.draw_pixmap(
-                    quad.bounds.x as i32,
-                    quad.bounds.y as i32,
-                    temp_pixmap.as_ref(),
-                    &tiny_skia::PixmapPaint::default(),
                     transform,
                     clip_mask,
                 );
@@ -341,27 +262,19 @@
                 };
 
                 let physical_bounds =
-                    Rectangle::new(*position, paragraph.min_bounds)
-                        * transformation;
+                    text::paragraph_ink(paragraph, *position) * transformation;
 
                 if !clip_bounds.intersects(&physical_bounds) {
                     return;
                 }
 
-                let clip_mask = match physical_bounds.is_within(&clip_bounds) {
-                    true => None,
-                    false => {
-                        adjust_clip_mask(clip_mask, clip_bounds);
-                        Some(clip_mask as &_)
-                    }
-                };
-
                 self.text_pipeline.draw_paragraph(
                     paragraph,
                     *position,
                     *color,
                     pixels,
                     clip_mask,
+                    clip_bounds,
                     transformation,
                 );
             }
@@ -379,27 +292,22 @@
                     return;
                 };
 
-                let physical_bounds =
-                    Rectangle::new(*position, editor.bounds) * transformation;
+                let physical_bounds = text::with_overhang(Rectangle::new(
+                    *position,
+                    editor.bounds,
+                )) * transformation;
 
                 if !clip_bounds.intersects(&physical_bounds) {
                     return;
                 }
 
-                let clip_mask = match physical_bounds.is_within(&clip_bounds) {
-                    true => None,
-                    false => {
-                        adjust_clip_mask(clip_mask, clip_bounds);
-                        Some(clip_mask as &_)
-                    }
-                };
-
                 self.text_pipeline.draw_editor(
                     editor,
                     *position,
                     *color,
                     pixels,
                     clip_mask,
+                    clip_bounds,
                     transformation,
                 );
             }
@@ -415,20 +323,21 @@
                 shaping,
                 clip_bounds: local_clip_bounds,
             } => {
-                let physical_bounds = *local_clip_bounds * transformation;
+                // Rustket patch: clipped to its own bounds, as other texts are.
+                let Some(clip_bounds) = clip_bounds
+                    .intersection(&(*local_clip_bounds * transformation))
+                else {
+                    return;
+                };
+
+                let physical_bounds =
+                    text::cached_ink(content, *size, *bounds, *align_x, *align_y)
+                        * transformation;
 
                 if !clip_bounds.intersects(&physical_bounds) {
                     return;
                 }
 
-                let clip_mask = match physical_bounds.is_within(&clip_bounds) {
-                    true => None,
-                    false => {
-                        adjust_clip_mask(clip_mask, clip_bounds);
-                        Some(clip_mask as &_)
-                    }
-                };
-
                 self.text_pipeline.draw_cached(
                     content,
                     *bounds,
@@ -441,6 +350,7 @@
                     *shaping,
                     pixels,
                     clip_mask,
+                    clip_bounds,
                     transformation,
                 );
             }
@@ -467,15 +377,13 @@
                     return;
                 }
 
-                let clip_mask = (!physical_bounds.is_within(&clip_bounds))
-                    .then_some(clip_mask as &_);
-
                 self.text_pipeline.draw_raw(
                     &buffer,
                     raw.position,
                     raw.color,
                     pixels,
                     clip_mask,
+                    clip_bounds,
                     transformation,
                 );
             }
@@ -492,16 +400,8 @@
     ) {
         match primitive {
             Primitive::Fill { path, paint, rule } => {
-                let physical_bounds = {
-                    let bounds = path.bounds();
-
-                    Rectangle {
-                        x: bounds.x(),
-                        y: bounds.y(),
-                        width: bounds.width(),
-                        height: bounds.height(),
-                    } * transformation
-                };
+                let physical_bounds =
+                    primitive.visible_bounds() * transformation;
 
                 if !clip_bounds.intersects(&physical_bounds) {
                     return;
@@ -523,16 +423,8 @@
                 paint,
                 stroke,
             } => {
-                let physical_bounds = {
-                    let bounds = path.bounds();
-
-                    Rectangle {
-                        x: bounds.x() - stroke.width / 2.0,
-                        y: bounds.y() - stroke.width / 2.0,
-                        width: bounds.width() + stroke.width,
-                        height: bounds.height() + stroke.width,
-                    } * transformation
-                };
+                let physical_bounds =
+                    primitive.visible_bounds() * transformation;
 
                 if !clip_bounds.intersects(&physical_bounds) {
                     return;
@@ -560,10 +452,13 @@
         _clip_mask: &mut tiny_skia::Mask,
         _clip_bounds: Rectangle,
     ) {
+        let image_bounds = image.bounds();
+
         match image {
             #[cfg(feature = "image")]
             Image::Raster { image, bounds, .. } => {
-                let physical_bounds = *bounds * _transformation;
+                // Rustket patch: as it is drawn, turned.
+                let physical_bounds = image_bounds * _transformation;
 
                 if !_clip_bounds.intersects(&physical_bounds) {
                     return;
@@ -593,7 +488,8 @@
             }
             #[cfg(feature = "svg")]
             Image::Vector { svg, bounds, .. } => {
-                let physical_bounds = *bounds * _transformation;
+                // Rustket patch: as it is drawn, turned.
+                let physical_bounds = image_bounds * _transformation;
 
                 if !_clip_bounds.intersects(&physical_bounds) {
                     return;
@@ -809,6 +705,44 @@
     }
 }
 
+/// Rustket patch: where the shadow of a quad may leave ink.
+fn shadow_bounds(quad: &Quad) -> Rectangle {
+    let shadow = quad.shadow;
+
+    Rectangle {
+        x: quad.bounds.x + shadow.offset.x - shadow.blur_radius,
+        y: quad.bounds.y + shadow.offset.y - shadow.blur_radius,
+        width: quad.bounds.width + shadow.blur_radius * 2.0,
+        height: quad.bounds.height + shadow.blur_radius * 2.0,
+    }
+}
+
+/// Rustket patch: where a quad and its shadow may leave ink.
+pub fn quad_ink(quad: &Quad) -> Rectangle {
+    if quad.shadow.color.a > 0.0 {
+        quad.bounds.union(&shadow_bounds(quad))
+    } else {
+        quad.bounds
+    }
+}
+
+/// Rustket patch: the whole pixels that the given bounds touch. One touched by
+/// less than a colour level is not counted: an edge between two pixels comes
+/// out a little to this or that side of it, by how it was reckoned.
+pub fn snap_out(bounds: Rectangle) -> Rectangle {
+    const TOUCH: f32 = 1.0 / 256.0;
+
+    let x = (bounds.x + TOUCH).floor();
+    let y = (bounds.y + TOUCH).floor();
+
+    Rectangle {
+        x,
+        y,
+        width: (bounds.x + bounds.width - TOUCH).ceil() - x,
+        height: (bounds.y + bounds.height - TOUCH).ceil() - y,
+    }
+}
+
 fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
     let x = ((x - a) / (b - a)).clamp(0.0, 1.0);
 
@@ -833,9 +767,33 @@
     (x.powf(2.0) + y.powf(2.0)).sqrt() - radius
 }
 
+/// Rustket patch: draws a picture at whole pixels. tiny-skia rounds a place
+/// left of or above the window towards it, but not the picture: what the edge
+/// cuts got its last row or column twice. A transformed one is not rounded.
+pub fn draw_pixmap(
+    pixels: &mut tiny_skia::PixmapMut<'_>,
+    x: i32,
+    y: i32,
+    pixmap: tiny_skia::PixmapRef<'_>,
+    paint: &tiny_skia::PixmapPaint,
+    clip_mask: Option<&tiny_skia::Mask>,
+) {
+    let (x, y, transform) = if x < 0 || y < 0 {
+        (0, 0, tiny_skia::Transform::from_translate(x as f32, y as f32))
+    } else {
+        (x, y, tiny_skia::Transform::identity())
+    };
+
+    pixels.draw_pixmap(x, y, pixmap, paint, transform, clip_mask);
+}
+
 pub fn adjust_clip_mask(clip_mask: &mut tiny_skia::Mask, bounds: Rectangle) {
     clip_mask.clear();
 
+    // Rustket patch: what fits in the bounds is drawn without the mask, also
+    // on the pixels at their edges.
+    let bounds = snap_out(bounds);
+
     let path = {
         let mut builder = tiny_skia::PathBuilder::new();
         builder.push_rect(
--- iced_tiny_skia-0.14.1/src/layer.rs
+++ vendor/iced_tiny_skia/src/layer.rs
@@ -3,10 +3,12 @@
 use crate::core::{
     self, Background, Color, Point, Rectangle, Svg, Transformation,
 };
+use crate::engine;
 use crate::graphics::damage;
 use crate::graphics::layer;
 use crate::graphics::text::{Editor, Paragraph, Text};
 use crate::graphics::{self, Image};
+use crate::text;
 
 use std::sync::Arc;
 
@@ -218,7 +220,8 @@
             &previous.quads,
             &current.quads,
             |(quad, _)| {
-                quad.bounds
+                // Rustket patch: with the shadow.
+                engine::quad_ink(quad)
                     .expand(1.0)
                     .intersection(&current.bounds)
                     .into_iter()
@@ -229,22 +232,33 @@
             },
         );
 
+        // Rustket patch: with the overhang of the letters, and each item in
+        // its own place.
+        let text_ink = |item: &Item<Text>| {
+            item.as_slice()
+                .iter()
+                .filter_map(text::ink)
+                .map(|bounds| bounds * item.transformation())
+                .collect::<Vec<_>>()
+        };
+
         let text = damage::diff(
             &previous.text,
             &current.text,
-            |item| {
-                item.as_slice()
-                    .iter()
-                    .filter_map(Text::visible_bounds)
-                    .map(|bounds| bounds * item.transformation())
-                    .collect()
-            },
+            text_ink,
             |text_a, text_b| {
+                if text_a.transformation() != text_b.transformation() {
+                    return text_ink(text_a)
+                        .into_iter()
+                        .chain(text_ink(text_b))
+                        .collect();
+                }
+
                 damage::list(
                     text_a.as_slice(),
                     text_b.as_slice(),
                     |text| {
-                        text.visible_bounds()
+                        text::ink(text)
                             .into_iter()
                             .map(|bounds| bounds * text_a.transformation())
                             .collect()
--- iced_tiny_skia-0.14.1/src/lib.rs
+++ vendor/iced_tiny_skia/src/lib.rs
@@ -77,7 +77,9 @@
         self.layers.flush();
 
         for &damage_bounds in damage {
-            let damage_bounds = damage_bounds * scale_factor;
+            // Rustket patch: whole pixels; at a part of one, what is drawn over
+            // the edge would stay from one repaint to the next.
+            let damage_bounds = engine::snap_out(damage_bounds * scale_factor);
 
             let path = tiny_skia::PathBuilder::from_rect(
                 tiny_skia::Rect::from_xywh(
--- iced_tiny_skia-0.14.1/src/primitive.rs
+++ vendor/iced_tiny_skia/src/primitive.rs
@@ -30,11 +30,20 @@
             Primitive::Stroke { path, .. } => path.bounds(),
         };
 
+        // Rustket patch: with the width of the stroke and its corners.
+        let stroke = match self {
+            Primitive::Fill { .. } => 0.0,
+            Primitive::Stroke { stroke, .. } => {
+                stroke.width / 2.0 * stroke.miter_limit.max(2.0)
+            }
+        };
+
         Rectangle {
             x: bounds.x(),
             y: bounds.y(),
             width: bounds.width(),
             height: bounds.height(),
         }
+        .expand(stroke)
     }
 }
--- iced_tiny_skia-0.14.1/src/raster.rs
+++ vendor/iced_tiny_skia/src/raster.rs
@@ -57,7 +57,11 @@
         let width_scale = bounds.width / image.width() as f32;
         let height_scale = bounds.height / image.height() as f32;
 
-        let transform = transform.pre_scale(width_scale, height_scale);
+        // Rustket patch: placed at its bounds; whole pixels of the image, as
+        // before, are many of the window when the image is enlarged.
+        let transform = transform
+            .pre_translate(bounds.x, bounds.y)
+            .pre_scale(width_scale, height_scale);
 
         let quality = match filter_method {
             raster::FilterMethod::Linear => tiny_skia::FilterQuality::Bilinear,
@@ -65,8 +69,8 @@
         };
 
         pixels.draw_pixmap(
-            (bounds.x / width_scale) as i32,
-            (bounds.y / height_scale) as i32,
+            0,
+            0,
             image,
             &tiny_skia::PixmapPaint {
                 quality,
--- iced_tiny_skia-0.14.1/src/text.rs
+++ vendor/iced_tiny_skia/src/text.rs
@@ -1,10 +1,13 @@
 use crate::core::alignment;
 use crate::core::text::{Alignment, Shaping};
 use crate::core::{Color, Font, Pixels, Point, Rectangle, Transformation};
+use crate::engine;
+use crate::graphics::Text;
 use crate::graphics::text::cache::{self, Cache};
 use crate::graphics::text::editor;
 use crate::graphics::text::font_system;
 use crate::graphics::text::paragraph;
+use crate::graphics::text::piled_marks;
 
 use rustc_hash::{FxHashMap, FxHashSet};
 use std::borrow::Cow;
@@ -42,7 +45,8 @@
         position: Point,
         color: Color,
         pixels: &mut tiny_skia::PixmapMut<'_>,
-        clip_mask: Option<&tiny_skia::Mask>,
+        clip_mask: &mut tiny_skia::Mask,
+        clip_bounds: Rectangle,
         transformation: Transformation,
     ) {
         let Some(paragraph) = paragraph.upgrade() else {
@@ -59,6 +63,7 @@
             color,
             pixels,
             clip_mask,
+            clip_bounds,
             transformation,
         );
     }
@@ -69,7 +74,8 @@
         position: Point,
         color: Color,
         pixels: &mut tiny_skia::PixmapMut<'_>,
-        clip_mask: Option<&tiny_skia::Mask>,
+        clip_mask: &mut tiny_skia::Mask,
+        clip_bounds: Rectangle,
         transformation: Transformation,
     ) {
         let Some(editor) = editor.upgrade() else {
@@ -86,6 +92,7 @@
             color,
             pixels,
             clip_mask,
+            clip_bounds,
             transformation,
         );
     }
@@ -102,7 +109,8 @@
         align_y: alignment::Vertical,
         shaping: Shaping,
         pixels: &mut tiny_skia::PixmapMut<'_>,
-        clip_mask: Option<&tiny_skia::Mask>,
+        clip_mask: &mut tiny_skia::Mask,
+        clip_bounds: Rectangle,
         transformation: Transformation,
     ) {
         let line_height = f32::from(line_height);
@@ -147,6 +155,7 @@
             color,
             pixels,
             clip_mask,
+            clip_bounds,
             transformation,
         );
     }
@@ -157,7 +166,8 @@
         position: Point,
         color: Color,
         pixels: &mut tiny_skia::PixmapMut<'_>,
-        clip_mask: Option<&tiny_skia::Mask>,
+        clip_mask: &mut tiny_skia::Mask,
+        clip_bounds: Rectangle,
         transformation: Transformation,
     ) {
         let mut font_system = font_system().write().expect("Write font system");
@@ -170,6 +180,7 @@
             color,
             pixels,
             clip_mask,
+            clip_bounds,
             transformation,
         );
     }
@@ -180,6 +191,86 @@
     }
 }
 
+/// Rustket patch: where a text of the given bounds may leave ink: accents,
+/// slanted letters and swashes reach over the edges of its lines.
+pub fn with_overhang(bounds: Rectangle) -> Rectangle {
+    bounds.expand((bounds.height / 3.0).clamp(2.0, 12.0))
+}
+
+/// Rustket patch: [`with_overhang`] of a paragraph and the marks on it.
+pub fn paragraph_ink(paragraph: &paragraph::Weak, position: Point) -> Rectangle {
+    with_overhang(paragraph.placed_bounds + (position - Point::ORIGIN))
+}
+
+/// Rustket patch: [`with_overhang`] of a cached text; the position of its
+/// bounds is the point it is aligned to. It may not be laid out yet, so the
+/// marks piled up on its letters count with half an em each.
+pub fn cached_ink(
+    content: &str,
+    size: Pixels,
+    bounds: Rectangle,
+    align_x: Alignment,
+    align_y: alignment::Vertical,
+) -> Rectangle {
+    let x = match align_x {
+        Alignment::Default | Alignment::Left | Alignment::Justified => 0.0,
+        Alignment::Center => bounds.width / 2.0,
+        Alignment::Right => bounds.width,
+    };
+    let y = match align_y {
+        alignment::Vertical::Top => 0.0,
+        alignment::Vertical::Center => bounds.height / 2.0,
+        alignment::Vertical::Bottom => bounds.height,
+    };
+
+    let marks = piled_marks(content) as f32 * size.0 / 2.0;
+
+    with_overhang(Rectangle {
+        x: bounds.x - x,
+        y: bounds.y - y - marks,
+        width: bounds.width,
+        height: bounds.height + marks * 2.0,
+    })
+}
+
+/// Rustket patch: where a text may leave ink, for the damage between frames.
+pub fn ink(text: &Text) -> Option<Rectangle> {
+    match text {
+        Text::Paragraph {
+            position,
+            paragraph,
+            clip_bounds,
+            transformation,
+            ..
+        } => paragraph_ink(paragraph, *position)
+            .intersection(clip_bounds)
+            .map(|bounds| bounds * *transformation),
+        Text::Editor {
+            editor,
+            position,
+            clip_bounds,
+            transformation,
+            ..
+        } => with_overhang(Rectangle::new(*position, editor.bounds))
+            .intersection(clip_bounds)
+            .map(|bounds| bounds * *transformation),
+        Text::Cached {
+            content,
+            size,
+            bounds,
+            clip_bounds,
+            align_x,
+            align_y,
+            ..
+        } => cached_ink(content, *size, *bounds, *align_x, *align_y)
+            .intersection(clip_bounds),
+        Text::Raw {
+            raw,
+            transformation,
+        } => Some(raw.clip_bounds * *transformation),
+    }
+}
+
 fn draw(
     font_system: &mut cosmic_text::FontSystem,
     glyph_cache: &mut GlyphCache,
@@ -187,11 +278,17 @@
     position: Point,
     color: Color,
     pixels: &mut tiny_skia::PixmapMut<'_>,
-    clip_mask: Option<&tiny_skia::Mask>,
+    clip_mask: &mut tiny_skia::Mask,
+    clip_bounds: Rectangle,
     transformation: Transformation,
 ) {
     let position = position * transformation;
 
+    // Rustket patch: each glyph is held to the clip bounds by its own place.
+    // A mark may stand anywhere, also outside of the bounds of its text.
+    let clip_bounds = engine::snap_out(clip_bounds);
+    let mut is_mask_set = false;
+
     let mut swash = cosmic_text::SwashCache::new();
 
     for run in buffer.layout_runs() {
@@ -214,23 +311,46 @@
                 )
                 .expect("Create glyph pixel map");
 
+                let x = physical_glyph.x + placement.left;
+                let y = physical_glyph.y - placement.top
+                    + (run.line_y * transformation.scale_factor()).round()
+                        as i32;
+
+                let bounds = Rectangle {
+                    x: x as f32,
+                    y: y as f32,
+                    width: placement.width as f32,
+                    height: placement.height as f32,
+                };
+
+                let clip_mask = if bounds.is_within(&clip_bounds) {
+                    None
+                } else if clip_bounds.intersects(&bounds) {
+                    if !is_mask_set {
+                        engine::adjust_clip_mask(clip_mask, clip_bounds);
+                        is_mask_set = true;
+                    }
+
+                    Some(&*clip_mask)
+                } else {
+                    continue;
+                };
+
                 let opacity = color.a
                     * glyph
                         .color_opt
                         .map(|c| c.a() as f32 / 255.0)
                         .unwrap_or(1.0);
 
-                pixels.draw_pixmap(
-                    physical_glyph.x + placement.left,
-                    physical_glyph.y - placement.top
-                        + (run.line_y * transformation.scale_factor()).round()
-                            as i32,
+                engine::draw_pixmap(
+                    pixels,
+                    x,
+                    y,
                     pixmap,
                     &tiny_skia::PixmapPaint {
                         opacity,
                         ..tiny_skia::PixmapPaint::default()
                     },
-                    tiny_skia::Transform::identity(),
                     clip_mask,
                 );
             }
--- iced_tiny_skia-0.14.1/src/vector.rs
+++ vendor/iced_tiny_skia/src/vector.rs
@@ -48,7 +48,9 @@
                 (bounds.height * transform.sy) as u32,
             ),
         ) {
-            pixels.draw_pixmap(
+            // Rustket patch: also where the window cuts it.
+            crate::engine::draw_pixmap(
+                pixels,
                 (bounds.x * transform.sx) as i32,
                 (bounds.y * transform.sy) as i32,
                 image,
@@ -56,7 +58,6 @@
                     opacity,
                     ..tiny_skia::PixmapPaint::default()
                 },
-                Transform::default(),
                 clip_mask,
             );
         }
--- iced_tiny_skia-0.14.1/src/window/compositor.rs
+++ vendor/iced_tiny_skia/src/window/compositor.rs
@@ -19,11 +19,52 @@
         Box<dyn compositor::Window>,
     >,
     clip_mask: tiny_skia::Mask,
-    layer_stack: VecDeque<Vec<Layer>>,
-    background_color: Color,
+    history: History,
+}
+
+/// Rustket patch: the last frames, each with its background: a buffer may be
+/// older than the frame before. Out of `present` for the tests.
+#[derive(Default)]
+pub struct History {
+    frames: VecDeque<(Color, Vec<Layer>)>,
     max_age: u8,
 }
 
+impl History {
+    /// Records a frame and returns what has to be repainted in a buffer that
+    /// was presented `age` frames ago (0: never).
+    pub fn record(
+        &mut self,
+        age: u8,
+        layers: &[Layer],
+        viewport: &Viewport,
+        background_color: Color,
+    ) -> Vec<Rectangle> {
+        self.max_age = self.max_age.max(age);
+        self.frames.truncate(self.max_age as usize);
+
+        let bounds = Rectangle::with_size(viewport.logical_size());
+
+        let damage = usize::from(age)
+            .checked_sub(1)
+            .and_then(|i| self.frames.get(i))
+            .filter(|(background, _)| *background == background_color)
+            .map(|(_, last_layers)| {
+                damage::diff(
+                    last_layers,
+                    layers,
+                    |layer| vec![layer.bounds],
+                    Layer::damage,
+                )
+            })
+            .unwrap_or_else(|| vec![bounds]);
+
+        self.frames.push_front((background_color, layers.to_vec()));
+
+        damage::group(damage, bounds)
+    }
+}
+
 impl crate::graphics::Compositor for Compositor {
     type Renderer = Renderer;
     type Surface = Surface;
@@ -70,9 +111,7 @@
         let mut surface = Surface {
             window,
             clip_mask: tiny_skia::Mask::new(1, 1).expect("Create clip mask"),
-            layer_stack: VecDeque::new(),
-            background_color: Color::BLACK,
-            max_age: 0,
+            history: History::default(),
         };
 
         if width > 0 && height > 0 {
@@ -98,7 +137,7 @@
 
         surface.clip_mask =
             tiny_skia::Mask::new(width, height).expect("Create clip mask");
-        surface.layer_stack.clear();
+        surface.history = History::default();
     }
 
     fn information(&self) -> Information {
@@ -160,45 +199,14 @@
         .buffer_mut()
         .map_err(|_| compositor::SurfaceError::Lost)?;
 
-    let last_layers = {
-        let age = buffer.age();
-
-        surface.max_age = surface.max_age.max(age);
-        surface.layer_stack.truncate(surface.max_age as usize);
-
-        if age > 0 {
-            surface.layer_stack.get(age as usize - 1)
-        } else {
-            None
-        }
-    };
-
-    let damage = last_layers
-        .and_then(|last_layers| {
-            (surface.background_color == background_color).then(|| {
-                damage::diff(
-                    last_layers,
-                    renderer.layers(),
-                    |layer| vec![layer.bounds],
-                    Layer::damage,
-                )
-            })
-        })
-        .unwrap_or_else(|| vec![Rectangle::with_size(viewport.logical_size())]);
-
-    if damage.is_empty() {
-        if let Some(last_layers) = last_layers {
-            surface.layer_stack.push_front(last_layers.clone());
-        }
-    } else {
-        surface.layer_stack.push_front(renderer.layers().to_vec());
-        surface.background_color = background_color;
-
-        let damage = damage::group(
-            damage,
-            Rectangle::with_size(viewport.logical_size()),
-        );
+    let damage = surface.history.record(
+        buffer.age(),
+        renderer.layers(),
+        viewport,
+        background_color,
+    );
 
+    if !damage.is_empty() {
         let mut pixels = tiny_skia::PixmapMut::from_bytes(
             bytemuck::cast_slice_mut(&mut buffer),
             physical_size.width,
```

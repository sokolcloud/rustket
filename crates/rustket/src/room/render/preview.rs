//! `image_preview` placeholders (tiny base64 JPEGs sent with image uploads).
//! Handles are cached so the renderer does not decode them again on every
//! rebuild (a new `Handle` means a new texture).

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};

use iced::widget::image;

/// Most cached preview handles; the oldest go first.
const CAPACITY: usize = 256;
/// Largest base64 preview accepted (the server sends ~1–3 KB).
const MAX_LEN: usize = 64 * 1024;
/// Largest preview dimension accepted (the server makes 32 px previews): a
/// built row keeps its previews, so a page of them stays small.
const MAX_DIMENSION: u32 = 64;
/// Most memory one preview decode may allocate.
const MAX_ALLOC: u64 = 256 * 1024;

#[derive(Default)]
struct Cache {
    /// Content hash → decoded handle (`None`: invalid, not decoded again).
    handles: HashMap<u64, Option<image::Handle>>,
    /// The hashes in the order they came in.
    order: VecDeque<u64>,
}

impl Cache {
    fn insert(&mut self, key: u64, handle: Option<image::Handle>) {
        if self.handles.insert(key, handle).is_none() {
            self.order.push_back(key);
        }
        while self.order.len() > CAPACITY {
            if let Some(oldest) = self.order.pop_front() {
                self.handles.remove(&oldest);
            }
        }
    }
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::default();
}

fn key(b64: &str) -> u64 {
    let mut h = DefaultHasher::new();
    b64.hash(&mut h);
    h.finish()
}

/// Whether `b64` was decoded and is still kept.
#[cfg(test)]
pub(super) fn is_cached(b64: &str) -> bool {
    CACHE.with(|c| c.borrow().handles.contains_key(&key(b64)))
}

/// Handle for a base64 preview (decoded once, with size limits: the bytes
/// come from any room member).
pub fn preview_handle(b64: &str) -> Option<image::Handle> {
    if b64.len() > MAX_LEN {
        return None;
    }
    let key = key(b64);
    CACHE.with(|c| {
        if let Some(h) = c.borrow().handles.get(&key) {
            return h.clone();
        }
        let handle = decode_base64(b64).and_then(|bytes| decode_limited(&bytes));
        c.borrow_mut().insert(key, handle.clone());
        handle
    })
}

/// Decodes a raster image no larger than [`MAX_DIMENSION`] into RGBA.
fn decode_limited(bytes: &[u8]) -> Option<image::Handle> {
    if crate::images::looks_like_svg(bytes) {
        return None;
    }
    let (mut img, turn) = crate::images::read(bytes, MAX_DIMENSION, MAX_ALLOC).ok()?;
    img.apply_orientation(turn);
    let rgba = img.into_rgba8();
    let (w, h) = rgba.dimensions();
    Some(image::Handle::from_rgba(w, h, rgba.into_raw()))
}

/// Standard or URL-safe base64, padding optional, whitespace ignored.
pub fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0;
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn base64() {
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVsbG8").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVs\nbG8h").unwrap(), b"hello!");
        assert_eq!(decode_base64("_-8=").unwrap(), [0xff, 0xef]);
        assert!(decode_base64("a*b").is_none());
        assert!(decode_base64("").is_none());
    }

    fn png(w: u32, h: u32) -> String {
        let img = ::image::GrayImage::new(w, h);
        let mut out = Vec::new();
        img.write_to(
            &mut std::io::Cursor::new(&mut out),
            ::image::ImageFormat::Png,
        )
        .unwrap();
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for c in out.chunks(3) {
            let n = c
                .iter()
                .enumerate()
                .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
            for i in 0..=c.len() {
                s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            }
        }
        s
    }

    #[test]
    fn previews_are_size_limited() {
        assert!(preview_handle(&png(32, 24)).is_some());
        assert!(preview_handle(&png(MAX_DIMENSION, MAX_DIMENSION)).is_some());
        assert!(preview_handle(&png(MAX_DIMENSION + 1, 1)).is_none());
        assert!(preview_handle(&png(512, 512)).is_none());
        // A tiny PNG that would decode to a huge bitmap is refused.
        let bomb = png(1000, 1000);
        assert!(bomb.len() < MAX_LEN);
        assert!(preview_handle(&bomb).is_none());
        assert!(preview_handle("bm90IGFuIGltYWdl").is_none());
    }

    /// One preview more than the cache holds takes the place of the oldest,
    /// not of all.
    #[test]
    fn the_oldest_preview_goes_first() {
        let all: Vec<String> = (0..=CAPACITY as u32)
            .map(|i| png(1 + i % 32, 1 + i / 32))
            .collect();
        for p in &all {
            assert!(preview_handle(p).is_some());
        }
        let kept = all.iter().filter(|p| is_cached(p)).count();
        assert_eq!(kept, CAPACITY);
        assert!(!is_cached(&all[0]));
    }

    #[test]
    fn previews_open_in_every_raster_format() {
        for (name, file) in crate::images::samples::one_of_each() {
            assert!(decode_limited(&file).is_some(), "{name}");
        }
        for (name, file) in crate::images::samples::turned() {
            let Some(image::Handle::Rgba { width, height, .. }) = decode_limited(&file) else {
                panic!("{name}");
            };
            assert_eq!((width, height), crate::images::samples::UPRIGHT, "{name}");
        }
    }
}

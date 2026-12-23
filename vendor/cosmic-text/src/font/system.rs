use crate::{Attrs, Font, FontMatchAttrs, HashMap, ShapeBuffer};
use unicode_script::Script;
use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;
use core::ops::{Deref, DerefMut};
use fontdb::Query;
use skrifa::raw::{ReadError, TableProvider as _};
use skrifa::MetadataProvider as _;

// re-export fontdb and harfrust
pub use fontdb;
pub use harfrust;

use super::fallback::{Fallback, Fallbacks, MonospaceFallbackInfo, PlatformFallback};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct FontMatchKey {
    pub(crate) font_weight_diff: u16,
    pub(crate) font_weight: u16,
    pub(crate) id: fontdb::ID,
}

struct FontCachedCodepointSupportInfo {
    supported: Vec<u32>,
    not_supported: Vec<u32>,
}

impl FontCachedCodepointSupportInfo {
    const SUPPORTED_MAX_SZ: usize = 512;
    const NOT_SUPPORTED_MAX_SZ: usize = 1024;

    fn new() -> Self {
        Self {
            supported: Vec::with_capacity(Self::SUPPORTED_MAX_SZ),
            not_supported: Vec::with_capacity(Self::NOT_SUPPORTED_MAX_SZ),
        }
    }

    #[inline(always)]
    fn unknown_has_codepoint(
        &mut self,
        font_codepoints: &[u32],
        codepoint: u32,
        supported_insert_pos: usize,
        not_supported_insert_pos: usize,
    ) -> bool {
        let ret = font_codepoints.contains(&codepoint);
        if ret {
            // don't bother inserting if we are going to truncate the entry away
            if supported_insert_pos != Self::SUPPORTED_MAX_SZ {
                self.supported.insert(supported_insert_pos, codepoint);
                self.supported.truncate(Self::SUPPORTED_MAX_SZ);
            }
        } else {
            // don't bother inserting if we are going to truncate the entry away
            if not_supported_insert_pos != Self::NOT_SUPPORTED_MAX_SZ {
                self.not_supported
                    .insert(not_supported_insert_pos, codepoint);
                self.not_supported.truncate(Self::NOT_SUPPORTED_MAX_SZ);
            }
        }
        ret
    }

    #[inline(always)]
    fn has_codepoint(&mut self, font_codepoints: &[u32], codepoint: u32) -> bool {
        match self.supported.binary_search(&codepoint) {
            Ok(_) => true,
            Err(supported_insert_pos) => match self.not_supported.binary_search(&codepoint) {
                Ok(_) => false,
                Err(not_supported_insert_pos) => self.unknown_has_codepoint(
                    font_codepoints,
                    codepoint,
                    supported_insert_pos,
                    not_supported_insert_pos,
                ),
            },
        }
    }
}

/// Rustket patch: how much work shaping took so far, counted for tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShapeWork {
    /// Embedding levels looked at, one for each byte of a line.
    pub levels: usize,
    /// Runs of text shaped, once for each font they were shaped with.
    pub shapes: usize,
    /// Clusters looked up in the character map of a fallback font, or in the index over all fonts.
    pub lookups: usize,
}

/// Rustket patch: fonts asked for the characters they have. A set of fonts is a slice of bits.
pub(crate) trait CharFonts {
    /// Adds the fonts that have `c` to `set`.
    fn add(&self, c: char, set: &mut [u64]);
    /// Adds every font.
    fn add_all(&self, set: &mut [u64]);
}

/// Rustket patch: the characters of one font. Without a map that can be read it may have any.
pub(crate) struct FontChars<'a>(Option<skrifa::charmap::Charmap<'a>>);

impl CharFonts for FontChars<'_> {
    fn add(&self, c: char, set: &mut [u64]) {
        if self.0.as_ref().map_or(true, |map| map.map(c).is_some()) {
            self.add_all(set);
        }
    }

    fn add_all(&self, set: &mut [u64]) {
        set[0] = 1;
    }
}

/// Rustket patch: which fonts have a character, for all characters and all fonts, which are numbered.
pub(crate) struct FontIndex {
    fonts: Vec<fontdb::ID>,
    numbers: HashMap<fontdb::ID, usize>,
    /// All fonts, and those that may have any character.
    all: Vec<u64>,
    any: Vec<u64>,
    pages: HashMap<u32, IndexPage>,
}

/// Rustket patch: 256 characters. Neighbours often have the same fonts, so each set is kept once.
struct IndexPage {
    set_of: [u16; 256],
    sets: Vec<u64>,
}

impl FontIndex {
    fn new(db: &fontdb::Database) -> Self {
        let fonts: Vec<_> = db.faces().map(|face| face.id).collect();
        let width = fonts.len().div_ceil(64).max(1);
        let (mut all, mut any) = (alloc::vec![0; width], alloc::vec![0; width]);
        // The characters of each font, a page after the other.
        let mut chars: Vec<(u32, usize, [u64; 4])> = Vec::new();
        for (number, id) in fonts.iter().enumerate() {
            all[number / 64] |= 1 << (number % 64);
            let first = chars.len();
            let mut add = |c: u32| {
                let (page, bit) = (c / 256, c as usize % 256);
                // A map is sorted, but for the second place of a symbol.
                let at = match chars[first..].last() {
                    Some(last) if last.0 == page => chars.len() - 1,
                    _ => chars[first..]
                        .iter()
                        .position(|entry| entry.0 == page)
                        .map_or_else(
                            || {
                                chars.push((page, number, [0; 4]));
                                chars.len() - 1
                            },
                            |at| first + at,
                        ),
                };
                chars[at].2[bit / 64] |= 1 << (bit % 64);
            };
            let read = db.with_face_data(*id, |data, face| {
                let font = skrifa::FontRef::from_index(data, face).ok()?;
                let charmap = font.charmap();
                for (c, _) in charmap.mappings() {
                    add(c);
                    // Symbol fonts have their characters at U+F000 too.
                    if charmap.is_symbol() && (0xf000..=0xf0ff).contains(&c) {
                        add(c - 0xf000);
                    }
                }
                charmap.has_map().then_some(())
            });
            if read.flatten().is_none() {
                any[number / 64] |= 1 << (number % 64);
            }
        }

        chars.sort_unstable_by_key(|(page, number, _)| (*page, *number));
        let mut pages = HashMap::default();
        for entries in chars.chunk_by(|a, b| a.0 == b.0) {
            let mut page = IndexPage {
                set_of: [0; 256],
                sets: Vec::new(),
            };
            let mut known: HashMap<Vec<u64>, u16> = HashMap::default();
            for (c, set_of) in page.set_of.iter_mut().enumerate() {
                let mut set = alloc::vec![0; width];
                for (_, number, chars) in entries {
                    if chars[c / 64] & (1 << (c % 64)) != 0 {
                        set[number / 64] |= 1 << (number % 64);
                    }
                }
                let next = known.len() as u16;
                *set_of = *known.entry(set).or_insert_with_key(|set| {
                    page.sets.extend_from_slice(set);
                    next
                });
            }
            page.sets.shrink_to_fit();
            pages.insert(entries[0].0, page);
        }

        Self {
            numbers: fonts.iter().enumerate().map(|(i, id)| (*id, i)).collect(),
            fonts,
            all,
            any,
            pages,
        }
    }

    /// The length of a set.
    pub(crate) fn width(&self) -> usize {
        self.all.len()
    }

    pub(crate) fn id(&self, number: usize) -> fontdb::ID {
        self.fonts[number]
    }
}

impl CharFonts for FontIndex {
    fn add(&self, c: char, set: &mut [u64]) {
        let c = c as usize;
        let page = self.pages.get(&((c / 256) as u32));
        let with = page.map(|page| &page.sets[usize::from(page.set_of[c % 256]) * self.width()..]);
        for (i, word) in set.iter_mut().enumerate() {
            *word |= self.any[i] | with.map_or(0, |with| with[i]);
        }
    }

    fn add_all(&self, set: &mut [u64]) {
        set.copy_from_slice(&self.all);
    }
}

/// Rustket patch: the turns of the fallback fonts, as `FontFallbackIter` gives them, by their
/// numbers in the index.
pub(crate) struct FallbackOrder {
    /// For the generic monospace family: the other monospaced fonts.
    monospaced: Vec<usize>,
    /// The first font of each family.
    families: HashMap<String, usize>,
    /// Those of the common fallback families, then all that are not forbidden.
    rest: Vec<usize>,
}

impl FallbackOrder {
    /// All fonts for a text with `scripts`; some may come twice.
    pub(crate) fn fonts(&self, fallbacks: &Fallbacks, scripts: &[Script]) -> Vec<usize> {
        let mut fonts = self.monospaced.clone();
        for script in scripts {
            let families = fallbacks.script_fallback(*script).iter();
            fonts.extend(families.filter_map(|family| self.families.get(*family)));
        }
        fonts.extend(&self.rest);
        fonts
    }
}

/// Access to the system fonts.
pub struct FontSystem {
    /// The locale of the system.
    locale: String,

    /// The underlying font database.
    db: fontdb::Database,

    /// Cache for loaded fonts from the database.
    font_cache: HashMap<(fontdb::ID, fontdb::Weight), Option<Arc<Font>>>,

    /// Sorted unique ID's of all Monospace fonts in DB
    monospace_font_ids: Vec<fontdb::ID>,

    /// Sorted unique ID's of all Monospace fonts in DB per script.
    /// A font may support multiple scripts of course, so the same ID
    /// may appear in multiple map value vecs.
    per_script_monospace_font_ids: HashMap<[u8; 4], Vec<fontdb::ID>>,

    /// Cache for font codepoint support info
    font_codepoint_support_info_cache: HashMap<fontdb::ID, FontCachedCodepointSupportInfo>,

    /// Cache for font matches.
    font_matches_cache: HashMap<FontMatchAttrs, Arc<Vec<FontMatchKey>>>,

    /// Scratch buffer for shaping and laying out.
    pub(crate) shape_buffer: ShapeBuffer,

    /// Buffer for use in `FontFallbackIter`.
    pub(crate) monospace_fallbacks_buffer: BTreeSet<MonospaceFallbackInfo>,

    /// Cache for shaped runs
    #[cfg(feature = "shape-run-cache")]
    pub shape_run_cache: crate::ShapeRunCache,

    /// List of fallbacks
    pub(crate) dyn_fallback: Box<dyn Fallback>,

    /// List of fallbacks
    pub(crate) fallbacks: Fallbacks,

    /// Rustket patch: made once searches for a fallback font took many looks, see
    /// [`Self::wants_font_index`].
    font_index: Option<Arc<FontIndex>>,

    /// Rustket patch: clusters looked up since fonts were last added.
    looks: usize,

    /// Rustket patch: see [`FallbackOrder`].
    fallback_orders: HashMap<FontMatchAttrs, Arc<FallbackOrder>>,

    /// Rustket patch: see [`ShapeWork`].
    pub(crate) work: ShapeWork,
}

impl fmt::Debug for FontSystem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontSystem")
            .field("locale", &self.locale)
            .field("db", &self.db)
            .finish_non_exhaustive()
    }
}

impl FontSystem {
    const FONT_MATCHES_CACHE_SIZE_LIMIT: usize = 256;

    /// Rustket patch: see [`Self::wants_font_index`].
    const LOOKS_BEFORE_INDEX: usize = 1 << 14;

    /// Create a new [`FontSystem`], that allows access to any installed system fonts
    ///
    /// # Timing
    ///
    /// This function takes some time to run. On the release build, it can take up to a second,
    /// while debug builds can take up to ten times longer. For this reason, it should only be
    /// called once, and the resulting [`FontSystem`] should be shared.
    pub fn new() -> Self {
        Self::new_with_fonts(core::iter::empty())
    }

    /// Create a new [`FontSystem`] with a pre-specified set of fonts.
    pub fn new_with_fonts(fonts: impl IntoIterator<Item = fontdb::Source>) -> Self {
        let locale = Self::get_locale();
        log::debug!("Locale: {locale}");

        let mut db = fontdb::Database::new();

        Self::load_fonts(&mut db, fonts.into_iter());

        //TODO: configurable default fonts
        db.set_monospace_family("Noto Sans Mono");
        db.set_sans_serif_family("Open Sans");
        db.set_serif_family("DejaVu Serif");

        Self::new_with_locale_and_db_and_fallback(locale, db, PlatformFallback)
    }

    /// Create a new [`FontSystem`] with a pre-specified locale, font database and font fallback list.
    pub fn new_with_locale_and_db_and_fallback(
        locale: String,
        db: fontdb::Database,
        impl_fallback: impl Fallback + 'static,
    ) -> Self {
        let mut monospace_font_ids = db
            .faces()
            .filter(|face_info| {
                face_info.monospaced && !face_info.post_script_name.contains("Emoji")
            })
            .map(|face_info| face_info.id)
            .collect::<Vec<_>>();
        monospace_font_ids.sort();

        let mut per_script_monospace_font_ids: HashMap<[u8; 4], BTreeSet<fontdb::ID>> =
            HashMap::default();

        if cfg!(feature = "monospace_fallback") {
            for &id in &monospace_font_ids {
                db.with_face_data(id, |font_data, face_index| {
                    let face = skrifa::FontRef::from_index(font_data, face_index)?;
                    for script in face
                        .gpos()?
                        .script_list()?
                        .script_records()
                        .iter()
                        .chain(face.gsub()?.script_list()?.script_records().iter())
                    {
                        per_script_monospace_font_ids
                            .entry(script.script_tag().into_bytes())
                            .or_default()
                            .insert(id);
                    }
                    Ok::<_, ReadError>(())
                });
            }
        }

        let per_script_monospace_font_ids = per_script_monospace_font_ids
            .into_iter()
            .map(|(k, v)| (k, Vec::from_iter(v)))
            .collect();

        let fallbacks = Fallbacks::new(&impl_fallback, &[], &locale);

        Self {
            locale,
            db,
            monospace_font_ids,
            per_script_monospace_font_ids,
            font_cache: HashMap::default(),
            font_matches_cache: HashMap::default(),
            font_codepoint_support_info_cache: HashMap::default(),
            monospace_fallbacks_buffer: BTreeSet::default(),
            #[cfg(feature = "shape-run-cache")]
            shape_run_cache: crate::ShapeRunCache::default(),
            shape_buffer: ShapeBuffer::default(),
            dyn_fallback: Box::new(impl_fallback),
            fallbacks,
            font_index: None,
            looks: 0,
            fallback_orders: HashMap::default(),
            work: ShapeWork::default(),
        }
    }

    /// Rustket patch: the characters of `font`.
    pub(crate) fn charmap<'a>(&self, font: &'a Font) -> FontChars<'a> {
        FontChars(
            self.db
                .face(font.id())
                .and_then(|face| skrifa::FontRef::from_index(font.data(), face.index).ok())
                .map(|font| font.charmap())
                .filter(|charmap| charmap.has_map()),
        )
    }

    /// Rustket patch: adds to the count of looks. A look reads the whole cluster, so `length`, the
    /// bytes of all of them, counts too.
    pub(crate) fn looked_up(&mut self, clusters: usize, length: usize) {
        self.looks += clusters + length / 16;
        self.work.lookups += clusters;
    }

    /// Rustket patch: whether searches took enough looks so far for the index to pay.
    pub(crate) const fn wants_font_index(&self) -> bool {
        // The order of the turns depends on the text with this feature.
        !cfg!(feature = "monospace_fallback") && self.looks >= Self::LOOKS_BEFORE_INDEX
    }

    /// Rustket patch: the index over all fonts.
    pub(crate) fn font_index(&mut self) -> Arc<FontIndex> {
        let db = &self.db;
        self.font_index
            .get_or_insert_with(|| Arc::new(FontIndex::new(db)))
            .clone()
    }

    /// Rustket patch: the turns of the fallback fonts for `attrs`.
    pub(crate) fn fallback_order(
        &mut self,
        attrs: &Attrs<'_>,
        index: &FontIndex,
    ) -> Arc<FallbackOrder> {
        if let Some(order) = self.fallback_orders.get(&attrs.into()) {
            return order.clone();
        }
        let keys = self.get_font_matches(attrs);
        let number = |key: &FontMatchKey| index.numbers.get(&key.id).copied();
        let families_of = |key: &FontMatchKey| {
            let face = self.db.face(key.id);
            face.map_or(&[][..], |face| &face.families)
        };

        let mut families = HashMap::default();
        for key in keys.iter().filter(|key| key.font_weight_diff == 0) {
            if let Some(number) = number(key) {
                for (name, _) in families_of(key) {
                    families.entry(name.clone()).or_insert(number);
                }
            }
        }
        let mut monospaced = Vec::new();
        if attrs.family == fontdb::Family::Monospace {
            let mut keys: Vec<_> = keys.iter().filter(|key| self.is_monospace(key.id)).collect();
            keys.sort();
            monospaced.extend(keys.into_iter().filter_map(number));
        }
        let mut rest: Vec<usize> = self
            .fallbacks
            .common_fallback()
            .iter()
            .filter_map(|family| families.get(*family).copied())
            .collect();
        let forbidden = self.fallbacks.forbidden_fallback();
        rest.extend(
            keys.iter()
                .filter(|key| {
                    let names = families_of(key);
                    !names.iter().any(|(name, _)| forbidden.contains(&name.as_str()))
                })
                .filter_map(number),
        );

        let order = Arc::new(FallbackOrder {
            monospaced,
            families,
            rest,
        });
        if self.fallback_orders.len() >= Self::FONT_MATCHES_CACHE_SIZE_LIMIT {
            self.fallback_orders.clear();
        }
        self.fallback_orders.insert(attrs.into(), order.clone());
        order
    }

    /// Rustket patch: the work done since this font system was made.
    pub const fn shape_work(&self) -> ShapeWork {
        self.work
    }

    /// Create a new [`FontSystem`] with a pre-specified locale and font database.
    pub fn new_with_locale_and_db(locale: String, db: fontdb::Database) -> Self {
        Self::new_with_locale_and_db_and_fallback(locale, db, PlatformFallback)
    }

    /// Get the locale.
    pub fn locale(&self) -> &str {
        &self.locale
    }

    /// Get the database.
    pub const fn db(&self) -> &fontdb::Database {
        &self.db
    }

    /// Get a mutable reference to the database.
    pub fn db_mut(&mut self) -> &mut fontdb::Database {
        self.font_matches_cache.clear();
        // Rustket patch: these are about the fonts so far.
        self.font_index = None;
        self.looks = 0;
        self.fallback_orders.clear();
        &mut self.db
    }

    /// Consume this [`FontSystem`] and return the locale and database.
    pub fn into_locale_and_db(self) -> (String, fontdb::Database) {
        (self.locale, self.db)
    }

    /// Get a font by its ID and weight.
    pub fn get_font(&mut self, id: fontdb::ID, weight: fontdb::Weight) -> Option<Arc<Font>> {
        self.font_cache
            .entry((id, weight))
            .or_insert_with(|| {
                #[cfg(feature = "std")]
                unsafe {
                    self.db.make_shared_face_data(id);
                }
                if let Some(font) = Font::new(&self.db, id, weight) {
                    Some(Arc::new(font))
                } else {
                    log::warn!(
                        "failed to load font '{}'",
                        self.db.face(id)?.post_script_name
                    );
                    None
                }
            })
            .clone()
    }

    pub fn is_monospace(&self, id: fontdb::ID) -> bool {
        self.monospace_font_ids.binary_search(&id).is_ok()
    }

    pub fn get_monospace_ids_for_scripts(
        &self,
        scripts: impl Iterator<Item = [u8; 4]>,
    ) -> Vec<fontdb::ID> {
        let mut ret = scripts
            .filter_map(|script| self.per_script_monospace_font_ids.get(&script))
            .flat_map(|ids| ids.iter().copied())
            .collect::<Vec<_>>();
        ret.sort();
        ret.dedup();
        ret
    }

    #[inline(always)]
    pub fn get_font_supported_codepoints_in_word(
        &mut self,
        id: fontdb::ID,
        weight: fontdb::Weight,
        word: &str,
    ) -> Option<usize> {
        self.get_font(id, weight).map(|font| {
            let code_points = font.unicode_codepoints();
            let cache = self
                .font_codepoint_support_info_cache
                .entry(id)
                .or_insert_with(FontCachedCodepointSupportInfo::new);
            word.chars()
                .filter(|ch| cache.has_codepoint(code_points, u32::from(*ch)))
                .count()
        })
    }

    pub fn get_font_matches(&mut self, attrs: &Attrs<'_>) -> Arc<Vec<FontMatchKey>> {
        // Clear the cache first if it reached the size limit
        if self.font_matches_cache.len() >= Self::FONT_MATCHES_CACHE_SIZE_LIMIT {
            log::trace!("clear font mache cache");
            self.font_matches_cache.clear();
        }

        self.font_matches_cache
            //TODO: do not create AttrsOwned unless entry does not already exist
            .entry(attrs.into())
            .or_insert_with(|| {
                #[cfg(all(feature = "std", not(target_arch = "wasm32")))]
                let now = std::time::Instant::now();

                let mut font_match_keys = self
                    .db
                    .faces()
                    .filter(|face| attrs.matches(face))
                    .map(|face| FontMatchKey {
                        font_weight_diff: attrs.weight.0.abs_diff(face.weight.0),
                        font_weight: face.weight.0,
                        id: face.id,
                    })
                    .collect::<Vec<_>>();

                // Sort so we get the keys with weight_offset=0 first
                font_match_keys.sort();

                // db.query is better than above, but returns just one font
                let query = Query {
                    families: &[attrs.family],
                    weight: attrs.weight,
                    stretch: attrs.stretch,
                    style: attrs.style,
                };

                if let Some(id) = self.db.query(&query) {
                    if let Some(i) = font_match_keys
                        .iter()
                        .enumerate()
                        .find(|(_i, key)| key.id == id)
                        .map(|(i, _)| i)
                    {
                        // if exists move to front
                        let match_key = font_match_keys.remove(i);
                        font_match_keys.insert(0, match_key);
                    } else if let Some(face) = self.db.face(id) {
                        // else insert in front
                        let match_key = FontMatchKey {
                            font_weight_diff: attrs.weight.0.abs_diff(face.weight.0),
                            font_weight: face.weight.0,
                            id,
                        };
                        font_match_keys.insert(0, match_key);
                    } else {
                        log::error!("Could not get face from db, that should've been there.");
                    }
                }

                #[cfg(all(feature = "std", not(target_arch = "wasm32")))]
                {
                    let elapsed = now.elapsed();
                    log::debug!("font matches for {attrs:?} in {elapsed:?}");
                }

                Arc::new(font_match_keys)
            })
            .clone()
    }

    #[cfg(feature = "std")]
    fn get_locale() -> String {
        sys_locale::get_locale().unwrap_or_else(|| {
            log::warn!("failed to get system locale, falling back to en-US");
            String::from("en-US")
        })
    }

    #[cfg(not(feature = "std"))]
    fn get_locale() -> String {
        String::from("en-US")
    }

    #[cfg(feature = "std")]
    fn load_fonts(db: &mut fontdb::Database, fonts: impl Iterator<Item = fontdb::Source>) {
        #[cfg(not(target_arch = "wasm32"))]
        let now = std::time::Instant::now();

        db.load_system_fonts();

        for source in fonts {
            db.load_font_source(source);
        }

        #[cfg(not(target_arch = "wasm32"))]
        log::debug!(
            "Parsed {} font faces in {}ms.",
            db.len(),
            now.elapsed().as_millis()
        );
    }

    #[cfg(not(feature = "std"))]
    fn load_fonts(db: &mut fontdb::Database, fonts: impl Iterator<Item = fontdb::Source>) {
        for source in fonts {
            db.load_font_source(source);
        }
    }
}

/// A value borrowed together with an [`FontSystem`]
#[derive(Debug)]
pub struct BorrowedWithFontSystem<'a, T> {
    pub(crate) inner: &'a mut T,
    pub(crate) font_system: &'a mut FontSystem,
}

impl<T> Deref for BorrowedWithFontSystem<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        self.inner
    }
}

impl<T> DerefMut for BorrowedWithFontSystem<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.inner
    }
}

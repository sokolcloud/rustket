//! Link previews: what a message's `urls[].meta` (the server's parse of a
//! linked page) offers to show.

use rocketchat::models::MessageUrl;

/// Title, description, image and site name of a link preview.
#[derive(Debug, Default, PartialEq)]
pub struct PreviewData {
    pub title: Option<String>,
    pub description: Option<String>,
    pub image: Option<String>,
    pub site: Option<String>,
}

/// The card of `u`: its groups are slices of the protocol's preview keys,
/// so the gate (`url_shown`) counts as shown exactly what makes a card here.
pub fn preview_data(u: &MessageUrl) -> Option<PreviewData> {
    use rocketchat::bound::{PREVIEW_CARD_KEYS, PREVIEW_META_KEYS as KEYS};
    let pick = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| u.meta_str(k).map(str::trim).filter(|s| !s.is_empty()))
            .map(str::to_owned)
    };
    let mut d = PreviewData {
        title: pick(&KEYS[..4]),
        description: pick(&KEYS[4..8]),
        image: pick(&KEYS[8..PREVIEW_CARD_KEYS]),
        site: pick(&KEYS[PREVIEW_CARD_KEYS..]),
    };
    let is_image = u
        .headers
        .as_ref()
        .and_then(|h| h.content_type.as_deref())
        .is_some_and(|c| c.starts_with("image/"));
    if d.image.is_none() && is_image {
        d.image = Some(u.url.clone());
    }
    if d.title.is_none() && d.description.is_none() && d.image.is_none() {
        return None;
    }
    if d.site.is_none() {
        d.site = url::Url::parse(&u.url)
            .ok()
            .and_then(|p| p.host_str().map(str::to_owned));
    }
    Some(d)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn preview_meta() {
        let u: MessageUrl = serde_json::from_value(serde_json::json!({
            "url": "https://rust-lang.org/learn",
            "meta": {"pageTitle": "Learn", "ogDescription": "Docs", "ogImage": "https://rust-lang.org/i.png"}
        }))
        .unwrap();
        let d = preview_data(&u).unwrap();
        assert_eq!(d.title.as_deref(), Some("Learn"));
        assert_eq!(d.description.as_deref(), Some("Docs"));
        assert_eq!(d.site.as_deref(), Some("rust-lang.org"));
        let empty: MessageUrl =
            serde_json::from_value(serde_json::json!({"url": "https://x.y", "meta": {}})).unwrap();
        assert_eq!(preview_data(&empty), None);
    }

    /// The card's groups are the protocol's preview keys: every key of the
    /// first `PREVIEW_CARD_KEYS` alone makes a card (as `url_shown` counts
    /// it), in its group; a site key alone makes none.
    #[test]
    fn preview_groups_follow_bound_keys() {
        use rocketchat::bound::{PREVIEW_CARD_KEYS, PREVIEW_META_KEYS};
        for (i, key) in PREVIEW_META_KEYS.iter().enumerate() {
            let u: MessageUrl = serde_json::from_value(serde_json::json!({
                "url": "https://example.com/a", "meta": {*key: "v"}
            }))
            .unwrap();
            let d = preview_data(&u);
            if i >= PREVIEW_CARD_KEYS {
                assert_eq!(d, None, "{key}");
                continue;
            }
            let d = d.unwrap_or_else(|| panic!("{key} makes no card"));
            let group = [&d.title, &d.description, &d.image].map(|g| g.as_deref() == Some("v"));
            let want = match i {
                0..4 => [true, false, false],
                4..8 => [false, true, false],
                _ => [false, false, true],
            };
            assert_eq!(group, want, "{key}");
        }
        let blank: MessageUrl = serde_json::from_value(serde_json::json!({
            "url": "https://example.com/a", "meta": {"ogTitle": " ", "ogSiteName": "Site"}
        }))
        .unwrap();
        assert_eq!(preview_data(&blank), None);
    }
}

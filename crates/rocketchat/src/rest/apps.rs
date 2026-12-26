//! Apps-engine endpoints under `/api/apps/` (not `/api/v1`), UIKit
//! interactions and banners (docs/uikit.md §4.1, §5.7, §6, §8).

use std::time::Duration;

use reqwest::Method;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::record::{JSON_BODY_MAX, ListCaps, ListSlot};
use super::{Query, RestClient, field, redirect_error};
use crate::error::{Error, Result};
use crate::models::{
    ActionButton, AppInfo, AppLanguages, AppLogs, AppLogsDistinct, AppLogsQuery, AppSetting,
    AppStatus, AppStatusInfo, AppsCount, Banner, LanguageMap, language_map, lenient,
};
use crate::server_url::encode_segment;
use crate::uikit::interaction::UI_INTERACTION_LIMIT;
use crate::uikit::{InteractionResponse, UserInteraction};

/// Client-side time limit of one UIKit interaction (`ActionManager` uses 5 s).
pub const UI_INTERACTION_TIMEOUT: Duration = Duration::from_secs(5);

/// Texts of all apps together ([`RestClient::apps_languages`]).
const ALL_APPS_TEXTS_MAX: usize = 64 << 20;
/// Weight of one app of a list, translations included (an app of 20
/// languages of 1,000 keys has 11 MiB).
const APP_WEIGHT_MAX: usize = 32 << 20;

/// An app id for a URL path segment. App ids in blocks are untrusted, so ids
/// with path or query characters are refused; the rest is percent-encoded.
fn app_segment(app_id: &str) -> Result<String> {
    if app_id.is_empty()
        || app_id.contains(['/', '?', '#', '\\'])
        || app_id == "."
        || app_id == ".."
    {
        return Err(Error::Url(format!("invalid app id {app_id:?}")));
    }
    Ok(encode_segment(app_id))
}

/// Rate-limit reset (Unix ms) of an error answer. The apps router uses
/// express-rate-limit 5: `Retry-After` in seconds on 429, `X-RateLimit-Reset`
/// in Unix seconds; the REST API sends `x-ratelimit-reset` in Unix ms.
pub(super) fn ratelimit_reset_ms(headers: &reqwest::header::HeaderMap, now_ms: i64) -> Option<i64> {
    let num = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<i64>().ok())
    };
    if let Some(secs) = num("retry-after") {
        return Some(now_ms.saturating_add(secs.max(0).saturating_mul(1000)));
    }
    num("x-ratelimit-reset").map(|r| {
        if r < 100_000_000_000 {
            r.saturating_mul(1000)
        } else {
            r
        }
    })
}

fn logs_query(q: &AppLogsQuery) -> Query {
    Query::new()
        .opt("count", q.count)
        .opt("offset", q.offset)
        .opt("logLevel", q.log_level)
        .opt("method", q.method.as_deref())
        .opt("instanceId", q.instance_id.as_deref())
        .opt("startDate", q.start_date.as_deref())
        .opt("endDate", q.end_date.as_deref())
        .opt("sort", q.sort.as_deref())
}

impl RestClient {
    /// `GET /api/{path}{query}` with the Rocket.Chat envelope handling.
    async fn apps_get<T: DeserializeOwned>(&self, path: &str, query: &Query) -> Result<T> {
        let url = self.inner.server.api_root(&query.apply(path));
        self.send(self.request(Method::GET, &url, None)).await
    }

    async fn apps_send<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> Result<T> {
        let url = self.inner.server.api_root(path);
        let mut rb = self.request(method, &url, None);
        if let Some(b) = body {
            rb = rb.json(b);
        }
        self.send(rb).await
    }

    /// URL of `GET /api/apps/{id}/icon` (public; image bytes, possibly SVG).
    pub fn app_icon_url(&self, app_id: &str) -> Result<String> {
        Ok(self
            .inner
            .server
            .api_root(&format!("apps/{}/icon", app_segment(app_id)?)))
    }

    /// `POST /api/apps/ui.interaction/{app_id}`. Any 2xx body is returned (an
    /// `errors` answer is `success: false` with HTTP 200): an empty body is
    /// [`InteractionResponse::Empty`], bodies without `type` are `Ack`. Non-2xx
    /// answers (`{error}` bodies, the HTML 413) map to errors; after
    /// [`UI_INTERACTION_TIMEOUT`] the call fails with [`Error::Timeout`].
    pub async fn ui_interaction(
        &self,
        app_id: &str,
        interaction: &UserInteraction,
    ) -> Result<InteractionResponse> {
        self.ui_interaction_with_timeout(app_id, interaction, UI_INTERACTION_TIMEOUT)
            .await
    }

    /// [`Self::ui_interaction`] with a custom time limit.
    pub async fn ui_interaction_with_timeout(
        &self,
        app_id: &str,
        interaction: &UserInteraction,
        timeout: Duration,
    ) -> Result<InteractionResponse> {
        let url = self
            .inner
            .server
            .api_root(&format!("apps/ui.interaction/{}", app_segment(app_id)?));
        let rb = self
            .request(Method::POST, &url, None)
            .timeout(timeout)
            .json(interaction);
        let map_timeout = |e: Error| match e {
            Error::Http(e) if e.is_timeout() => Error::Timeout("app interaction"),
            e => e,
        };
        let resp = self.ask(rb).await.map_err(map_timeout)?;
        if resp.status().is_redirection() {
            return Err(redirect_error(&resp));
        }
        let status = resp.status().as_u16();
        let reset = ratelimit_reset_ms(resp.headers(), chrono::Utc::now().timestamp_millis());
        if !(200..300).contains(&status) {
            let body = super::error_body(resp)
                .await
                .map_err(|e| map_timeout(e.into()))?;
            tracing::debug!(
                status,
                app_id,
                kind = interaction.type_name(),
                "ui.interaction failed"
            );
            return Err(Error::from_response(status, reset, &body));
        }
        let body = super::record::read_capped(resp, UI_INTERACTION_LIMIT)
            .await
            .map_err(|e| match e {
                super::record::ReadError::Http(e) => map_timeout(e.into()),
                super::record::ReadError::TooLarge => Error::BodyTooLarge,
            })?;
        InteractionResponse::from_body(&body)
    }

    /// `GET /api/apps/actionButtons`: a bare array (no envelope; no auth needed).
    /// Invalid entries are skipped.
    pub async fn action_buttons(&self) -> Result<Vec<ActionButton>> {
        let v: Value = self.apps_get("apps/actionButtons", &Query::new()).await?;
        Ok(lenient::vec_from_value(v))
    }

    /// `GET /api/apps/languages`: the apps' translations, one app at a time.
    /// Past the bound for all of them the later apps have none.
    pub async fn apps_languages(&self) -> Result<Vec<AppLanguages>> {
        let caps = ListCaps {
            body: JSON_BODY_MAX,
            kept: self.list_cap().min(ALL_APPS_TEXTS_MAX),
            element: self.element_cap().min(APP_WEIGHT_MAX),
        };
        let list = ListSlot::<AppLanguages>::new("apps", caps.element).or_cut();
        let url = self.inner.server.api_root("apps/languages");
        let rb = self.request(Method::GET, &url, None);
        let p = self.records_within(rb, (list,), caps).await?;
        Ok(p.slots.0.or_empty().items)
    }

    /// `GET /api/apps/{id}/languages`.
    pub async fn app_languages(&self, app_id: &str) -> Result<LanguageMap> {
        let v: Value = self
            .apps_get(
                &format!("apps/{}/languages", app_segment(app_id)?),
                &Query::new(),
            )
            .await?;
        Ok(v.get("languages").map(language_map).unwrap_or_default())
    }

    /// `GET /api/apps/count` (public).
    pub async fn apps_count(&self) -> Result<AppsCount> {
        self.apps_get("apps/count", &Query::new()).await
    }

    /// `GET /api/apps/installed?includeClusterStatus=true` (any logged-in user),
    /// without the apps' `languages`: [`Self::app_languages`] has them.
    pub async fn installed_apps(&self) -> Result<Vec<AppInfo>> {
        self.installed(Query::new().push("includeClusterStatus", "true"))
            .await
    }

    /// [`Self::installed_apps`] without what the server asks its other
    /// instances for.
    pub async fn known_apps(&self) -> Result<Vec<AppInfo>> {
        self.installed(Query::new()).await
    }

    async fn installed(&self, query: Query) -> Result<Vec<AppInfo>> {
        let caps = ListCaps {
            element: self.element_cap().min(APP_WEIGHT_MAX),
            ..self.list_caps()
        };
        let list = ListSlot::<AppInfo>::new("apps", caps.element);
        let url = self.inner.server.api_root(&query.apply("apps/installed"));
        let rb = self.request(Method::GET, &url, None);
        let p = self.records_within(rb, (list,), caps).await?;
        Ok(p.slots.0.or_empty().items)
    }

    /// `GET /api/apps/{id}` (`manage-apps`).
    pub async fn app_info(&self, app_id: &str) -> Result<AppInfo> {
        let v: Value = self
            .apps_get(&format!("apps/{}", app_segment(app_id)?), &Query::new())
            .await?;
        field(v, "app")
    }

    /// `GET /api/apps/{id}/status` (`manage-apps`).
    pub async fn app_status(&self, app_id: &str) -> Result<AppStatusInfo> {
        self.apps_get(
            &format!("apps/{}/status", app_segment(app_id)?),
            &Query::new(),
        )
        .await
    }

    /// `POST /api/apps/{id}/status` with `manually_enabled` / `manually_disabled`;
    /// returns the new status.
    pub async fn set_app_status(&self, app_id: &str, enabled: bool) -> Result<AppStatus> {
        let status = if enabled {
            AppStatus::ManuallyEnabled
        } else {
            AppStatus::ManuallyDisabled
        };
        let v: Value = self
            .apps_send(
                Method::POST,
                &format!("apps/{}/status", app_segment(app_id)?),
                Some(&json!({ "status": status })),
            )
            .await?;
        Ok(v.get("status")
            .cloned()
            .and_then(|s| serde_json::from_value(s).ok())
            .unwrap_or_default())
    }

    /// `GET /api/apps/{id}/settings`: an object keyed by setting id (the typings
    /// say array); returned as a list in the app's declaration order (the
    /// object's key order). Hidden settings are removed by the server.
    pub async fn app_settings(&self, app_id: &str) -> Result<Vec<AppSetting>> {
        // One setting at a time: a `Value` (sorted map) would lose the order.
        let url = self
            .inner
            .server
            .api_root(&format!("apps/{}/settings", app_segment(app_id)?));
        let caps = self.list_caps();
        let list = ListSlot::<AppSetting>::new("settings", caps.element).or_values();
        let rb = self.request(Method::GET, &url, None);
        let p = self.records_within(rb, (list,), caps).await?;
        Ok(p.slots.0.or_empty().items)
    }

    /// `POST /api/apps/{id}/settings` with an array (only entries whose value
    /// changed are applied); returns `updated`.
    pub async fn set_app_settings(
        &self,
        app_id: &str,
        settings: &[AppSetting],
    ) -> Result<Vec<AppSetting>> {
        let mut v: Value = self
            .apps_send(
                Method::POST,
                &format!("apps/{}/settings", app_segment(app_id)?),
                Some(&json!({ "settings": settings })),
            )
            .await?;
        Ok(lenient::vec_from_value(
            v.get_mut("updated").map(Value::take).unwrap_or_default(),
        ))
    }

    /// `GET /api/apps/{id}/logs` (`manage-apps`).
    pub async fn app_logs(&self, app_id: &str, query: &AppLogsQuery) -> Result<AppLogs> {
        self.apps_get(
            &format!("apps/{}/logs", app_segment(app_id)?),
            &logs_query(query),
        )
        .await
    }

    /// `GET /api/apps/logs?appId=…` (all apps when `app_id` is `None`).
    pub async fn apps_logs(&self, app_id: Option<&str>, query: &AppLogsQuery) -> Result<AppLogs> {
        self.apps_get("apps/logs", &logs_query(query).opt("appId", app_id))
            .await
    }

    /// `GET /api/apps/{id}/logs/distinctValues`.
    pub async fn app_logs_distinct(&self, app_id: &str) -> Result<AppLogsDistinct> {
        self.apps_get(
            &format!("apps/{}/logs/distinctValues", app_segment(app_id)?),
            &Query::new(),
        )
        .await
    }

    /// `DELETE /api/apps/{id}` (uninstall); returns the app with `status: disabled`.
    pub async fn uninstall_app(&self, app_id: &str) -> Result<AppInfo> {
        let v: Value = self
            .apps_send::<Value, Value>(
                Method::DELETE,
                &format!("apps/{}", app_segment(app_id)?),
                None,
            )
            .await?;
        field(v, "app")
    }

    /// `GET /api/v1/banners?platform=web` (UIKit banners for the user).
    pub async fn banners(&self) -> Result<Vec<Banner>> {
        let mut v: Value = self
            .get("banners", &Query::new().push("platform", "web"))
            .await?;
        Ok(lenient::vec_from_value(
            v.get_mut("banners").map(Value::take).unwrap_or_default(),
        ))
    }

    /// `POST /api/v1/banners.dismiss`.
    pub async fn dismiss_banner(&self, banner_id: &str) -> Result<()> {
        self.post_ok("banners.dismiss", &json!({ "bannerId": banner_id }))
            .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn ratelimit_reset_headers() {
        use reqwest::header::{HeaderMap, HeaderValue};
        let now = 1_700_000_000_000;
        let mut h = HeaderMap::new();
        assert_eq!(ratelimit_reset_ms(&h, now), None);
        h.insert("x-ratelimit-reset", HeaderValue::from_static("1700000060"));
        assert_eq!(ratelimit_reset_ms(&h, now), Some(1_700_000_060_000));
        h.insert(
            "x-ratelimit-reset",
            HeaderValue::from_static("1700000030000"),
        );
        assert_eq!(ratelimit_reset_ms(&h, now), Some(1_700_000_030_000));
        h.insert("retry-after", HeaderValue::from_static("12"));
        assert_eq!(ratelimit_reset_ms(&h, now), Some(now + 12_000));
        let e = Error::from_response(429, ratelimit_reset_ms(&h, now), b"Too many requests");
        assert!(matches!(e, Error::RateLimited { .. }));
        let e = Error::from_response(
            401,
            None,
            br#"{"status":"error","message":"You must be logged in to do this."}"#,
        );
        assert!(matches!(e, Error::Unauthorized { .. }));
    }

    #[test]
    fn app_ids_in_paths() {
        assert_eq!(app_segment("videoconf-core").unwrap(), "videoconf-core");
        assert_eq!(app_segment("a b").unwrap(), "a%20b");
        for bad in ["", "a/b", "a?b", "a#b", "..", "a\\b"] {
            assert!(app_segment(bad).is_err(), "{bad}");
        }
    }
}

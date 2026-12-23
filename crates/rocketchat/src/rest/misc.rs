//! Settings, permissions, roles, emoji, statuses, slash commands.

use serde::Deserialize;
use serde_json::{Value, json};

use super::record::{JSON_BODY_MAX, ListSlot};
use super::{Query, RestClient, field, paginated};
use crate::RcDate;
use crate::error::{Error, Result};
use crate::models::{
    CustomEmoji, CustomUserStatus, Paginated, Permission, Role, Setting, SlashCommand, UpdatedSince,
};

/// Page size used when fetching complete lists (server cap: `API_Upper_Count_Limit`, 100).
const PAGE: u64 = 100;

#[derive(Deserialize)]
struct EmojiEnvelope {
    emojis: UpdatedSince<CustomEmoji>,
}

/// Whether the pages of `settings.public` would fail as well: the server is
/// out of reach or not trusted, or its settings are past the client's bounds.
fn pages_fail_too(e: &Error) -> bool {
    match e {
        Error::Http(e) => e.is_connect(),
        Error::Certificate { .. } | Error::Tls(_) | Error::BodyTooLarge => true,
        _ => false,
    }
}

impl RestClient {
    /// One page of `settings.public` (works without login).
    pub async fn settings_public(&self, offset: u64, count: u64) -> Result<Paginated<Setting>> {
        let v: Value = self
            .get(
                "settings.public",
                &Query::new().push("offset", offset).push("count", count),
            )
            .await?;
        paginated(v, "settings")
    }

    /// All public settings: one `public-settings/get` over `method.call`
    /// (no cap of 100, not counted by the REST limiter), or the pages of
    /// `settings.public` when that brings no list: the server does not know
    /// the method or refuses it, a proxy before it blocks the request in
    /// whatever way, or no answer comes within a sixth of the API timeout
    /// (10 s by default).
    pub async fn settings_public_all(&self) -> Result<Vec<Setting>> {
        let bound = self.config().api_timeout / 6;
        let method = tokio::time::timeout(bound, self.settings_public_method()).await;
        match method.unwrap_or(Err(Error::Timeout("public-settings/get"))) {
            Ok(Some(all)) => return Ok(all),
            Ok(None) => tracing::debug!("public-settings/get: no list; reading the pages"),
            Err(e) if pages_fail_too(&e) => return Err(e),
            Err(e) => tracing::debug!(error = %e, "public-settings/get failed; reading the pages"),
        }
        self.settings_public_pages().await
    }

    /// The answer of `public-settings/get` without a date: a list of every
    /// public setting; `None` when it is not one, or is empty.
    async fn settings_public_method(&self) -> Result<Option<Vec<Setting>>> {
        let list = ListSlot::<Setting>::new("result", self.element_cap());
        let list = self
            .method_call_into("public-settings/get", json!([]), false, JSON_BODY_MAX, list)
            .await?
            .or_empty();
        Ok((!list.items.is_empty()).then_some(list.items))
    }

    /// All public settings, page by page (100 each).
    async fn settings_public_pages(&self) -> Result<Vec<Setting>> {
        let mut all = Vec::new();
        let mut offset = 0usize;
        loop {
            let page = self.settings_public(offset as u64, PAGE).await?;
            let n = page.raw_len;
            offset += n;
            all.extend(page.items);
            if n == 0 || offset as u64 >= page.total {
                return Ok(all);
            }
        }
    }

    /// Selected public settings: `settings.public?_id=a,b,c`.
    pub async fn settings_public_by_ids(&self, ids: &[&str]) -> Result<Vec<Setting>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let v: Value = self
            .get_by_status(
                "settings.public",
                &Query::new().push("_id", ids.join(",")).push("count", PAGE),
            )
            .await?;
        field(v, "settings")
    }

    /// Custom emoji (delta when `updated_since` is set).
    pub async fn emoji_custom_list(
        &self,
        updated_since: Option<RcDate>,
    ) -> Result<UpdatedSince<CustomEmoji>> {
        let e: EmojiEnvelope = self
            .get(
                "emoji-custom.list",
                &Query::new().opt("updatedSince", updated_since.map(|d| d.to_iso())),
            )
            .await?;
        Ok(e.emojis)
    }

    pub async fn custom_user_status_list(&self) -> Result<Vec<CustomUserStatus>> {
        let mut all = Vec::new();
        let mut offset = 0usize;
        loop {
            let v: Value = self
                .get(
                    "custom-user-status.list",
                    &Query::new().push("offset", offset).push("count", PAGE),
                )
                .await?;
            let page: Paginated<CustomUserStatus> = paginated(v, "statuses")?;
            let n = page.raw_len;
            offset += n;
            all.extend(page.items);
            if n == 0 || offset as u64 >= page.total {
                return Ok(all);
            }
        }
    }

    /// Permissions (delta when `updated_since` is set).
    pub async fn permissions_list_all(
        &self,
        updated_since: Option<RcDate>,
    ) -> Result<UpdatedSince<Permission>> {
        self.get(
            "permissions.listAll",
            &Query::new().opt("updatedSince", updated_since.map(|d| d.to_iso())),
        )
        .await
    }

    pub async fn roles_list(&self) -> Result<Vec<Role>> {
        let v: Value = self.get("roles.list", &Query::new()).await?;
        field(v, "roles")
    }

    /// All slash commands.
    pub async fn commands_list(&self) -> Result<Vec<SlashCommand>> {
        let mut all = Vec::new();
        let mut offset = 0usize;
        loop {
            let v: Value = self
                .get(
                    "commands.list",
                    &Query::new().push("offset", offset).push("count", PAGE),
                )
                .await?;
            let page: Paginated<SlashCommand> = paginated(v, "commands")?;
            let n = page.raw_len;
            offset += n;
            all.extend(page.items);
            if n == 0 || offset as u64 >= page.total {
                return Ok(all);
            }
        }
    }

    /// Runs a slash command (`command` without the leading `/`). What the
    /// command's executor answers is not read (nobody uses it, and an app's
    /// answer may be large): only the answer's success and error fields,
    /// the rest is skipped unbuilt.
    pub async fn commands_run(
        &self,
        command: &str,
        params: &str,
        rid: &str,
        tmid: Option<&str>,
        trigger_id: Option<&str>,
    ) -> Result<()> {
        let mut body = json!({
            "command": command.trim_start_matches('/'),
            "params": params,
            "roomId": rid,
        });
        if let Some(t) = tmid {
            body["tmid"] = Value::String(t.into());
        }
        if let Some(t) = trigger_id {
            body["triggerId"] = Value::String(t.into());
        }
        self.records(self.post_request("commands.run", &body), ())
            .await
            .map(drop)
    }
}

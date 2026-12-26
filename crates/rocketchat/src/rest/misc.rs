//! Settings, permissions, roles, emoji, statuses, slash commands.

use serde_json::{Value, json};

use super::record::{LISTED_MAX, ListSlot, NestedSlot};
use super::{Query, RestClient, field};
use crate::RcDate;
use crate::error::{Error, Result};
use crate::models::{
    CustomEmoji, CustomUserStatus, Paginated, Permission, Removed, Role, Setting, SlashCommand,
    UpdatedSince,
};

/// Whether the pages of `settings.public` would fail as well: the server is
/// out of reach or not trusted.
fn pages_fail_too(e: &Error) -> bool {
    match e {
        Error::Http(e) => e.is_connect(),
        Error::Certificate { .. } | Error::Tls(_) | Error::Proxy(_) => true,
        _ => false,
    }
}

impl RestClient {
    /// One page of `settings.public` (works without login).
    pub async fn settings_public(&self, offset: u64, count: u64) -> Result<Paginated<Setting>> {
        let number = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
        let (offset, count) = (number(offset), number(count).min(LISTED_MAX));
        let page = self.page(
            "settings.public",
            "settings",
            offset,
            count,
            self.list_caps(),
        );
        Ok(page.await?.0)
    }

    /// All public settings: one `public-settings/get` over `method.call`
    /// (no cap of 100, not counted by the REST limiter), or the pages of
    /// `settings.public` when that brings no list: the server does not know
    /// the method or refuses it, a proxy before it blocks the request in
    /// whatever way, no answer comes within a sixth of the API timeout
    /// (10 s by default), or it is past the client's bounds. A setting past
    /// [`super::LISTED_WEIGHT_MAX`] is left out. A list with more settings
    /// than the client takes is an error, not a part of it: what is missing
    /// would read as its default.
    pub async fn settings_public_all(&self) -> Result<Vec<Setting>> {
        let bound = self.config().api_timeout / 6;
        let method = tokio::time::timeout(bound, self.settings_public_method()).await;
        match method.unwrap_or(Err(Error::Timeout("public-settings/get"))) {
            Ok(Some(all)) => return Ok(all),
            Ok(None) => tracing::debug!("public-settings/get: no list; reading the pages"),
            Err(e) if pages_fail_too(&e) => return Err(e),
            Err(e) => tracing::debug!(error = %e, "public-settings/get failed; reading the pages"),
        }
        let list = self.pages("settings.public", "settings").await?;
        if list.cut {
            return Err(Error::BodyTooLarge);
        }
        Ok(list.items)
    }

    /// The answer of `public-settings/get` without a date: a list of every
    /// public setting; `None` when it is not one, or is empty.
    async fn settings_public_method(&self) -> Result<Option<Vec<Setting>>> {
        let list = ListSlot::<Setting>::new("result", self.listed_cap()).most(LISTED_MAX);
        let list = self
            .method_call_into(
                "public-settings/get",
                json!([]),
                false,
                self.whole_body_max(),
                self.list_cap(),
                list,
            )
            .await?
            .or_empty();
        Ok((!list.items.is_empty()).then_some(list.items))
    }

    /// Selected public settings: `settings.public?_id=a,b,c`.
    pub async fn settings_public_by_ids(&self, ids: &[&str]) -> Result<Vec<Setting>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let v: Value = self
            .get_by_status(
                "settings.public",
                &Query::new().push("_id", ids.join(",")).push("count", 100),
            )
            .await?;
        field(v, "settings")
    }

    /// Custom emoji (delta when `updated_since` is set): as many as the
    /// client's bound of a list has room for.
    pub async fn emoji_custom_list(
        &self,
        updated_since: Option<RcDate>,
    ) -> Result<UpdatedSince<CustomEmoji>> {
        let q = Query::new().opt("updatedSince", updated_since.map(|d| d.to_iso()));
        let caps = self.list_caps();
        let lists = (
            ListSlot::<CustomEmoji>::new("update", caps.element).or_cut(),
            ListSlot::<Removed>::new("remove", caps.element).or_cut(),
        );
        let p = self
            .records_within(
                self.get_request("emoji-custom.list", &q),
                (NestedSlot::new("emojis", lists),),
                caps,
            )
            .await?;
        let (update, remove) = p.slots.0.into_inner()?;
        Ok(UpdatedSince::from_counted(
            update.or_empty(),
            remove.or_empty(),
        ))
    }

    /// All custom user statuses ([`Self::pages`]).
    pub async fn custom_user_status_list(&self) -> Result<Vec<CustomUserStatus>> {
        let list = self.pages("custom-user-status.list", "statuses").await?;
        Ok(list.items)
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

    /// All slash commands ([`Self::pages`]).
    pub async fn commands_list(&self) -> Result<Vec<SlashCommand>> {
        Ok(self.pages("commands.list", "commands").await?.items)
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
        match self.success(self.post_request("commands.run", &body)).await {
            // Only after a 2xx: the command has run, an error would say it
            // has not.
            Err(Error::BodyTooLarge) => Ok(()),
            r => r,
        }
    }
}

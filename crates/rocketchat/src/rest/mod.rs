//! REST client (`/api/v1`) with Rocket.Chat envelope handling.
//!
//! Endpoint groups live in submodules as `impl RestClient` blocks; add new endpoints
//! next to related ones using [`RestClient::get`], [`RestClient::post`] and friends.

pub mod admin;
mod apps;
mod auth;
mod destination;
mod directory;
mod e2e;
mod files;
mod livechat;
mod messages;
mod misc;
mod push;
mod record;
mod rooms;
pub mod teams;
mod users;
pub mod videoconf;

pub use apps::UI_INTERACTION_TIMEOUT;
pub use auth::LoginRequest;
pub use auth::{LdapLogin, LoginResult};
/// Byte buffer type of `UploadSource` (re-exported so callers need no `bytes` dependency).
pub use bytes::Bytes;
pub use directory::{
    DIRECTORY_PAGE_SIZE, DirectoryItem, DirectoryItemKind, DirectoryPage, DirectoryQuery,
    DirectorySort, DirectoryType,
};
pub use e2e::{
    ENCRYPTED_UPLOAD_MIME, EncryptedMediaConfirm, MyKeys, SetKeyIdOutcome, SuggestedKey,
    SuggestedOldKey, UserPublicKeyEntry,
};
/// The gated entry of the members without a room key, for the bound tests
/// (`tests/bounded_fields.rs` records its fields).
#[doc(hidden)]
pub use e2e::{RawE2e, RawUserWithoutKey};
pub use files::{Download, ProgressFn, UploadRequest, UploadSource};
pub use livechat::{
    AgentQuery, CannedResponseQuery, DepartmentQuery, LivechatPage, LivechatRoomsQuery,
};
pub use messages::{HistoryCursor, HistoryOptions};
pub use push::{PushInfo, PushTokenKind, PushTokenRemoved};
use record::Caps;
pub(crate) use record::{LISTED_WEIGHT_MAX, body_within, error_fields, value_within};
#[doc(hidden)]
pub use record::{built_depth, streamed_parses, text_within};
pub use rooms::{
    CreateRoom, IM_BLOCK_USER_SINCE, RoomMembersOptions, block_user_method, im_block_user_body,
};
pub use teams::{ChildKind, CreateTeam, MemberFilter, Page, TeamRef};
pub use users::{STATUS_EXPIRY_SINCE, UserLookup, delete_own_account_body, set_status_body};

use std::fmt;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};
use std::time::Duration;

use reqwest::{Method, RequestBuilder};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::auth::TwoFactorCode;
use crate::error::{Error, Result};
use crate::server_url::ServerUrl;
use crate::tls::TlsContext;

/// `X-User-Id` / `X-Auth-Token` pair (login token or personal access token).
#[derive(Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Credentials {
    pub user_id: String,
    pub auth_token: String,
}

impl Credentials {
    pub fn new(user_id: impl Into<String>, auth_token: impl Into<String>) -> Self {
        Self {
            user_id: user_id.into(),
            auth_token: auth_token.into(),
        }
    }
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("user_id", &self.user_id)
            .field("auth_token", &"<redacted>")
            .finish()
    }
}

/// Cheap-to-clone REST client for one server. Clones share credentials.
#[derive(Clone)]
pub struct RestClient {
    inner: Arc<Inner>,
}

/// The HTTP clients, each with its own pool of connections;
/// [`RestClient::renew`] replaces them together.
struct Clients {
    /// API calls: same-origin redirects only, total timeout per request.
    api: reqwest::Client,
    /// Credentialed downloads from the server's asset routes: redirects only to
    /// those routes, read timeout.
    download: reqwest::Client,
    /// Uploads: same-origin redirects only, no read timeout (the response only
    /// starts after the whole body is sent).
    upload: reqwest::Client,
    anonymous: Anonymous,
}

/// The clients of anonymous downloads and what they know of the network.
/// None sees credentials or follows redirects itself.
#[derive(Clone)]
struct Anonymous {
    /// URLs from message content.
    content: Guarded,
    /// The storage that the server's own file routes redirect to: apart, so
    /// that a URL of a message finds none of its connections.
    storage: Guarded,
    /// The workspace's own host and port, whose name is not filtered.
    own: reqwest::Client,
    place: Arc<destination::Place>,
}

/// A client that resolves host names through its guard.
#[derive(Clone)]
struct Guarded {
    http: reqwest::Client,
    guard: Arc<destination::DestinationGuard>,
}

impl Anonymous {
    fn build(
        server: &ServerUrl,
        tls: &TlsContext,
        config: &RestConfig,
        net: &destination::Net,
    ) -> Result<Self> {
        let place = Arc::new(destination::Place::new(server, net.clone()));
        // Redirects are followed by `download`, which checks every hop.
        let builder = || {
            net.applied(tls.foreign_reqwest_builder())
                .redirect(reqwest::redirect::Policy::none())
                .read_timeout(config.read_timeout)
        };
        let guarded = |rule| -> Result<Guarded> {
            let guard = Arc::new(destination::DestinationGuard::new(Arc::clone(&place), rule));
            let http = builder()
                .dns_resolver(destination::FilteringResolver(Arc::clone(&guard)))
                .build()?;
            Ok(Guarded { http, guard })
        };
        Ok(Self {
            content: guarded(destination::Rule::Content)?,
            storage: guarded(destination::Rule::Storage)?,
            own: builder()
                .dns_resolver(destination::WorkspaceResolver(net.clone()))
                .build()?,
            place,
        })
    }
}

impl Clients {
    fn build(
        server: &ServerUrl,
        tls: &TlsContext,
        config: &RestConfig,
        net: &destination::Net,
    ) -> Result<Self> {
        // API calls: only the per-request total timeout (a read timeout would also
        // cap the time to the first byte below `api_timeout`).
        let api = net
            .applied(tls.reqwest_builder())
            .redirect(same_origin_policy())
            .build()?;
        let download = net
            .applied(tls.reqwest_builder())
            .redirect(asset_redirect_policy(server.clone()))
            .read_timeout(config.read_timeout)
            .build()?;
        // Its pings wait behind the body's bytes in the socket, on a slow line
        // for longer than an answer may take elsewhere; `send_upload` watches
        // the progress itself.
        let upload = net
            .applied(tls.reqwest_builder())
            .redirect(same_origin_policy())
            .http2_keep_alive_interval(Duration::from_secs(30))
            .http2_keep_alive_timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self {
            api,
            download,
            upload,
            anonymous: Anonymous::build(server, tls, config, net)?,
        })
    }
}

struct Inner {
    clients: RwLock<Clients>,
    /// What [`RestClient::renew`] builds the next clients from.
    tls: TlsContext,
    net: destination::Net,
    server: ServerUrl,
    config: RestConfig,
    credentials: RwLock<Option<Credentials>>,
}

/// Timeouts of the REST client.
#[derive(Debug, Clone, Copy)]
pub struct RestConfig {
    /// Total time limit of one API call (not applied to uploads/downloads).
    pub api_timeout: Duration,
    /// Downloads: maximum wait for the response and between body reads (no total
    /// limit). Not used for API calls (they have `api_timeout`) or uploads.
    pub read_timeout: Duration,
    /// Uploads: abort when no body bytes could be sent for this long.
    pub upload_stall_timeout: Duration,
    /// Uploads: maximum wait for the response after the whole body was sent.
    pub upload_response_timeout: Duration,
    /// Maximum redirect hops followed for downloads from foreign storage.
    pub max_foreign_redirects: usize,
    /// Weight past which one element of a record response is refused while
    /// it is read ([`crate::bound::ELEMENT_HARD_CAP`]; on the phones
    /// [`crate::bound::PHONE_ELEMENT_CAP`]).
    pub element_weight_cap: usize,
    /// Bytes past which the lists of one record response keep too much: each
    /// kept element is charged twice its size and its cost, a list of rooms
    /// or subscriptions then loses parts of its records, and the answer is
    /// [`Error::BodyTooLarge`] when it is still past it ([`crate::bound::ANSWER_KEPT_CAP`];
    /// on the phones [`crate::bound::PHONE_ANSWER_KEPT_CAP`]).
    pub answer_kept_cap: usize,
}

impl Default for RestConfig {
    fn default() -> Self {
        Self {
            api_timeout: Duration::from_secs(60),
            read_timeout: Duration::from_secs(30),
            upload_stall_timeout: Duration::from_secs(60),
            upload_response_timeout: Duration::from_secs(120),
            max_foreign_redirects: 5,
            element_weight_cap: crate::bound::ELEMENT_HARD_CAP,
            answer_kept_cap: crate::bound::ANSWER_KEPT_CAP,
        }
    }
}

/// The most of a non-2xx body that is read ([`Error::from_response`] keeps
/// 512 characters of it).
pub(crate) const ERROR_BODY_MAX: usize = 64 * 1024;

/// The first [`ERROR_BODY_MAX`] bytes of a non-2xx body; the rest is never
/// read (dropping the response closes an HTTP/1 connection or resets an
/// HTTP/2 stream).
pub(crate) async fn error_body(mut resp: reqwest::Response) -> reqwest::Result<Vec<u8>> {
    let mut out = Vec::new();
    while out.len() < ERROR_BODY_MAX {
        let Some(chunk) = resp.chunk().await? else {
            break;
        };
        let take = chunk.len().min(ERROR_BODY_MAX - out.len());
        out.extend_from_slice(&chunk[..take]);
    }
    Ok(out)
}

/// The error of a non-2xx answer, without its text when the body cannot be
/// read to its end.
async fn status_error(resp: reqwest::Response, status: u16, reset: Option<i64>) -> Error {
    let body = error_body(resp).await.unwrap_or_default();
    Error::from_response(status, reset, &body)
}

/// Same scheme, host and effective port.
pub(crate) fn same_origin(a: &url::Url, b: &url::Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str().map(|h| h.trim_end_matches('.'))
            == b.host_str().map(|h| h.trim_end_matches('.'))
        && a.port_or_known_default() == b.port_or_known_default()
}

/// Follows redirects only within the origin of the original request.
fn same_origin_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let Some(first) = attempt.previous().first() else {
            return attempt.stop();
        };
        if attempt.previous().len() > 10 || !same_origin(first, attempt.url()) {
            attempt.stop()
        } else {
            attempt.follow()
        }
    })
}

/// Follows redirects only to the server's credentialed asset routes
/// ([`ServerUrl::is_credentialed_asset`]): the request carries the user's
/// credentials, which must not reach any other path.
fn asset_redirect_policy(server: ServerUrl) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() > 10 || !server.is_credentialed_asset(attempt.url().as_str()) {
            attempt.stop()
        } else {
            attempt.follow()
        }
    })
}

impl fmt::Debug for RestClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RestClient")
            .field("server", &self.inner.server)
            .field("credentials", &self.credentials())
            .finish()
    }
}

/// Query string builder: `Query::new().push("roomId", rid).opt("count", count)`.
#[derive(Debug, Clone, Default)]
pub struct Query(Vec<(String, String)>);

impl Query {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(mut self, key: &str, value: impl ToString) -> Self {
        self.0.push((key.to_owned(), value.to_string()));
        self
    }

    pub fn opt<V: ToString>(self, key: &str, value: Option<V>) -> Self {
        match value {
            Some(v) => self.push(key, v),
            None => self,
        }
    }

    /// Appends the query to `path` (which may already contain `?`).
    pub fn apply(&self, path: &str) -> String {
        if self.0.is_empty() {
            return path.to_owned();
        }
        let mut ser = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in &self.0 {
            ser.append_pair(k, v);
        }
        let sep = if path.contains('?') { '&' } else { '?' };
        format!("{path}{sep}{}", ser.finish())
    }
}

impl RestClient {
    /// Creates a client using the shared TLS context and default timeouts.
    pub fn new(server: ServerUrl, tls: &TlsContext) -> Result<Self> {
        Self::with_config(server, tls, RestConfig::default())
    }

    pub fn with_config(server: ServerUrl, tls: &TlsContext, config: RestConfig) -> Result<Self> {
        Self::with_net(server, tls, config, destination::Net::system())
    }

    fn with_net(
        server: ServerUrl,
        tls: &TlsContext,
        config: RestConfig,
        net: destination::Net,
    ) -> Result<Self> {
        let clients = Clients::build(&server, tls, &config, &net)?;
        Ok(Self {
            inner: Arc::new(Inner {
                clients: RwLock::new(clients),
                tls: tls.clone(),
                net,
                server,
                config,
                credentials: RwLock::new(None),
            }),
        })
    }

    pub fn config(&self) -> &RestConfig {
        &self.inner.config
    }

    /// Gives this client and its clones new connections, to the server and to
    /// the storage its files are redirected to: the
    /// next request opens one instead of waiting on an old one that may be
    /// dead (the machine slept, the network changed). Requests under way keep
    /// theirs and end by themselves. The TLS context stays. Where the
    /// workspace is (on a public, a private or this machine's address) is asked
    /// again for the next anonymous download.
    pub fn renew(&self) {
        let inner = &self.inner;
        match Clients::build(&inner.server, &inner.tls, &inner.config, &inner.net) {
            Ok(new) => {
                let mut clients = inner
                    .clients
                    .write()
                    .unwrap_or_else(PoisonError::into_inner);
                self.expect_answers(&new.anonymous);
                let old = std::mem::replace(&mut *clients, new);
                drop(clients);
                old.anonymous.place.expect(false);
                drop(old);
            }
            Err(e) => tracing::warn!(error = %e, "keeping the old REST connections"),
        }
    }

    /// [`Self::renew`] for anonymous downloads only, once the server is reached
    /// again: what was found out about its place while it was not (a sign-in page
    /// of the network may answer for every name) is forgotten.
    pub fn renew_place(&self) {
        let inner = &self.inner;
        match Anonymous::build(&inner.server, &inner.tls, &inner.config, &inner.net) {
            Ok(new) => {
                let mut clients = inner
                    .clients
                    .write()
                    .unwrap_or_else(PoisonError::into_inner);
                self.expect_answers(&new);
                let old = std::mem::replace(&mut clients.anonymous, new);
                drop(clients);
                old.place.expect(false);
                drop(old);
            }
            Err(e) => tracing::warn!(error = %e, "keeping the old download connections"),
        }
    }

    /// A client that is not signed in learns nothing of its server's place. With
    /// the clients held, so that a sign-in or a sign-out meanwhile is not lost.
    fn expect_answers(&self, anonymous: &Anonymous) {
        anonymous.place.expect(self.is_authenticated());
    }

    /// Anonymous downloads no longer wait for an answer of the server, and none
    /// counts until the next renewal or sign-in.
    pub fn end_waits(&self) {
        self.clients().anonymous.place.expect(false);
    }

    /// Whether some anonymous downloads wait for the server's first answer since
    /// the last renewal or sign-in.
    pub fn awaits_answer(&self) -> bool {
        self.clients().anonymous.place.awaits()
    }

    /// Whether an answer of the server would still count, for tests.
    #[doc(hidden)]
    pub fn expects_answers(&self) -> bool {
        self.clients().anonymous.place.expects()
    }

    fn clients(&self) -> RwLockReadGuard<'_, Clients> {
        self.inner
            .clients
            .read()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The client of credentialed downloads, and where to tell who answered.
    pub(crate) fn download_http(&self) -> (reqwest::Client, Arc<destination::Place>) {
        let clients = self.clients();
        (
            clients.download.clone(),
            Arc::clone(&clients.anonymous.place),
        )
    }

    pub(crate) fn upload_http(&self) -> reqwest::Client {
        self.clients().upload.clone()
    }

    /// The clients of one anonymous request.
    fn anonymous(&self) -> Anonymous {
        self.clients().anonymous.clone()
    }

    /// Sends a request to the server: any answer. A 2xx one shows where the
    /// server is.
    pub(crate) async fn ask(&self, rb: RequestBuilder) -> reqwest::Result<reqwest::Response> {
        let place = Arc::clone(&self.clients().anonymous.place);
        let resp = rb.send().await?;
        if resp.status().is_success() {
            place.heard(resp.remote_addr());
        }
        Ok(resp)
    }

    pub fn server(&self) -> &ServerUrl {
        &self.inner.server
    }

    /// The client used for API calls (same-origin redirects only), for one
    /// request: kept longer it misses [`Self::renew`].
    pub fn http(&self) -> reqwest::Client {
        self.clients().api.clone()
    }

    pub fn credentials(&self) -> Option<Credentials> {
        self.inner.credentials.read().ok().and_then(|g| g.clone())
    }

    pub fn set_credentials(&self, credentials: Option<Credentials>) {
        if let Ok(mut g) = self.inner.credentials.write() {
            *g = credentials;
        }
        self.expect_answers(&self.clients().anonymous);
    }

    pub fn is_authenticated(&self) -> bool {
        self.credentials().is_some()
    }

    pub fn user_id(&self) -> Option<String> {
        self.credentials().map(|c| c.user_id)
    }

    /// API request builder with auth headers, optional 2FA headers and the total
    /// API timeout.
    pub fn request(
        &self,
        method: Method,
        url: &str,
        two_factor: Option<&TwoFactorCode>,
    ) -> RequestBuilder {
        self.authed(&self.http(), method, url, two_factor)
            .timeout(self.inner.config.api_timeout)
    }

    /// Adds auth/2FA headers to a request on `client` (no total timeout).
    pub(crate) fn authed(
        &self,
        client: &reqwest::Client,
        method: Method,
        url: &str,
        two_factor: Option<&TwoFactorCode>,
    ) -> RequestBuilder {
        let mut rb = client.request(method, url);
        if let Some(c) = self.credentials() {
            rb = rb
                .header("X-User-Id", c.user_id)
                .header("X-Auth-Token", c.auth_token);
        }
        if let Some(tf) = two_factor {
            rb = rb
                .header("x-2fa-code", tf.code.as_str())
                .header("x-2fa-method", tf.method.as_str());
        }
        rb
    }

    /// Sends a request and unwraps the Rocket.Chat envelope into `T`.
    pub async fn send<T: DeserializeOwned>(&self, rb: RequestBuilder) -> Result<T> {
        let weight = self.value_cap();
        let body = self.whole_body_max();
        self.send_within(rb, Caps { body, weight }).await
    }

    /// [`Self::send`] for an answer of at most `caps`
    /// ([`Error::BodyTooLarge`] past them).
    pub(crate) async fn send_within<T: DeserializeOwned>(
        &self,
        rb: RequestBuilder,
        caps: Caps,
    ) -> Result<T> {
        let (resp, status, reset) = self.respond(rb).await?;
        let value = Self::json_value(resp, status, reset, caps).await?;
        Ok(serde_json::from_value(value)?)
    }

    /// Sends `rb`: the 2xx response with its status and rate-limit reset,
    /// or the error of a redirect or of a non-2xx answer (its body read to
    /// [`ERROR_BODY_MAX`]).
    pub(crate) async fn respond(
        &self,
        rb: RequestBuilder,
    ) -> Result<(reqwest::Response, u16, Option<i64>)> {
        let (resp, status, reset) = self.answer(rb).await?;
        if !(200..300).contains(&status) {
            tracing::debug!(status, "REST error response");
            let body = error_body(resp).await?;
            return Err(Error::from_response(status, reset, &body));
        }
        Ok((resp, status, reset))
    }

    /// Sends `rb`: the answer of any status but a redirect (an error), with
    /// its status and rate-limit reset.
    async fn answer(&self, rb: RequestBuilder) -> Result<(reqwest::Response, u16, Option<i64>)> {
        let resp = self.ask(rb).await?;
        let status = resp.status().as_u16();
        let now = chrono::Utc::now().timestamp_millis();
        let reset = apps::ratelimit_reset_ms(resp.headers(), now);
        if resp.status().is_redirection() {
            return Err(redirect_error(&resp));
        }
        Ok((resp, status, reset))
    }

    /// The body of a 2xx answer as one `Value` within `caps`
    /// ([`Error::BodyTooLarge`] past them). Answers that hold records go
    /// through `record` instead.
    async fn json_value(
        resp: reqwest::Response,
        status: u16,
        reset: Option<i64>,
        caps: Caps,
    ) -> Result<Value> {
        let body = record::read_capped(resp, caps.body).await?;
        if body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Value::Object(Default::default()));
        }
        // Not the body: it may hold messages, and error texts reach logs.
        let (value, body) = record::weighed(body, caps.weight).await?;
        let failed = value.get("success").and_then(Value::as_bool) == Some(false)
            || value.get("status").and_then(Value::as_str) == Some("error");
        if failed {
            return Err(Error::from_response(status, reset, &body));
        }
        Ok(value)
    }

    /// `GET /api/v1/{path}{query}`.
    pub async fn get<T: DeserializeOwned>(&self, path: &str, query: &Query) -> Result<T> {
        let url = self.inner.server.api(&query.apply(path));
        self.send(self.request(Method::GET, &url, None)).await
    }

    /// [`Self::get`] for a public endpoint asked before the sign-in
    /// ([`record::SIGN_IN_CAPS`]) whose caller tells the server's
    /// refusal from the network's failure: a non-2xx answer whose body breaks
    /// off or stalls is still the error of its status. Elsewhere that is a
    /// network error, as the lost body may hold the code that matters
    /// (`totp-required` comes with a 401).
    pub(crate) async fn get_by_status<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &Query,
    ) -> Result<T> {
        let url = self.inner.server.api(&query.apply(path));
        let (resp, status, reset) = self.answer(self.request(Method::GET, &url, None)).await?;
        if !(200..300).contains(&status) {
            tracing::debug!(status, "REST error response");
            return Err(status_error(resp, status, reset).await);
        }
        let value = Self::json_value(resp, status, reset, record::SIGN_IN_CAPS).await?;
        Ok(serde_json::from_value(value)?)
    }

    /// `POST /api/v1/{path}` with a JSON body.
    pub async fn post<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &B,
    ) -> Result<T> {
        self.post_with(path, body, None).await
    }

    /// `POST` with optional 2FA headers (for endpoints that demand re-authentication).
    pub async fn post_with<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &B,
        two_factor: Option<&TwoFactorCode>,
    ) -> Result<T> {
        let url = self.inner.server.api(path);
        self.send(self.request(Method::POST, &url, two_factor).json(body))
            .await
    }

    /// `DELETE /api/v1/{path}{query}`.
    pub async fn delete<T: DeserializeOwned>(&self, path: &str, query: &Query) -> Result<T> {
        self.delete_with(path, query, None).await
    }

    /// `GET` with optional 2FA headers.
    pub async fn get_with<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &Query,
        two_factor: Option<&TwoFactorCode>,
    ) -> Result<T> {
        let url = self.inner.server.api(&query.apply(path));
        self.send(self.request(Method::GET, &url, two_factor)).await
    }

    /// `PUT /api/v1/{path}` with a JSON body and optional 2FA headers.
    pub async fn put_with<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        path: &str,
        body: &B,
        two_factor: Option<&TwoFactorCode>,
    ) -> Result<T> {
        let url = self.inner.server.api(path);
        self.send(self.request(Method::PUT, &url, two_factor).json(body))
            .await
    }

    /// `DELETE` with optional 2FA headers.
    pub async fn delete_with<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &Query,
        two_factor: Option<&TwoFactorCode>,
    ) -> Result<T> {
        let url = self.inner.server.api(&query.apply(path));
        self.send(self.request(Method::DELETE, &url, two_factor))
            .await
    }

    /// `POST` of which only the success counts: what else the answer holds
    /// is skipped unbuilt.
    pub async fn post_ok<B: Serialize + ?Sized>(&self, path: &str, body: &B) -> Result<()> {
        self.success(self.post_request(path, body)).await
    }

    /// Calls a Meteor method over REST (`POST /api/v1/method.call/{name}`), the same
    /// as a DDP `method` frame. Use `anonymous` for `method.callAnon`. The body
    /// is read to 64 MiB (16 MiB on the phones) and the result within the weight of any answer
    /// ([`Error::BodyTooLarge`] past them).
    pub async fn method_call_raw(
        &self,
        name: &str,
        params: Value,
        anonymous: bool,
    ) -> Result<Value> {
        self.method_call_into(
            name,
            params,
            anonymous,
            self.whole_body_max(),
            0,
            record::ValueSlot::new("result", self.value_cap()),
        )
        .await?
        .into_value()
    }

    /// Typed [`Self::method_call_raw`] (authenticated).
    pub async fn method_call<T: DeserializeOwned>(&self, name: &str, params: Value) -> Result<T> {
        let v = self.method_call_raw(name, params, false).await?;
        Ok(serde_json::from_value(v)?)
    }

    /// Typed `method.callAnon`.
    pub async fn method_call_anon<T: DeserializeOwned>(
        &self,
        name: &str,
        params: Value,
    ) -> Result<T> {
        let v = self.method_call_raw(name, params, true).await?;
        Ok(serde_json::from_value(v)?)
    }
}

/// Extracts `value[key]` as `T` (for responses like `{"message": {...}}`).
pub(crate) fn field<T: DeserializeOwned>(mut value: Value, key: &str) -> Result<T> {
    let v = value
        .get_mut(key)
        .map(Value::take)
        .ok_or_else(|| Error::Protocol(format!("missing `{key}` in response")))?;
    Ok(serde_json::from_value(v)?)
}

/// Extracts a paginated list stored under `key`.
pub(crate) fn paginated<T: DeserializeOwned>(
    mut value: Value,
    key: &str,
) -> Result<crate::models::Paginated<T>> {
    let num = |k: &str| value.get(k).and_then(Value::as_u64).unwrap_or(0);
    let (count, offset, total) = (num("count"), num("offset"), num("total"));
    let items = value
        .get_mut(key)
        .map(Value::take)
        .ok_or_else(|| Error::Protocol(format!("missing `{key}` in response")))?;
    let c = crate::models::lenient::counted(items);
    Ok(crate::models::Paginated::from_counted(
        c, count, offset, total,
    ))
}

/// Error for a 3xx the client did not follow: cross-origin (refused on purpose), or
/// same-origin but a loop / too many hops / a non-replayable body.
pub(crate) fn redirect_error(resp: &reqwest::Response) -> Error {
    let raw = resp
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let resolved = resp.url().join(raw).ok();
    let cross_origin = resolved
        .as_ref()
        .is_none_or(|u| !same_origin(u, resp.url()));
    let mut location = resolved.map_or_else(|| raw.to_owned(), |u| u.to_string());
    if let Some(at) = crate::bound::text::text_cut(&location, crate::bound::MAX_URL) {
        crate::bound::text::cut_owned(&mut location, at, None);
    }
    if cross_origin {
        tracing::warn!(%location, "refusing cross-origin redirect");
    }
    Error::Redirect {
        location,
        cross_origin,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn query_building() {
        let q = Query::new()
            .push("roomId", "a b&c")
            .opt("count", Some(5))
            .opt::<u32>("offset", None);
        assert_eq!(q.apply("x"), "x?roomId=a+b%26c&count=5");
        assert_eq!(Query::new().apply("x"), "x");
        assert_eq!(Query::new().push("a", 1).apply("x?b=2"), "x?b=2&a=1");
    }

    #[test]
    fn credentials_debug_redacts() {
        let c = Credentials::new("u", "secret-token");
        assert!(!format!("{c:?}").contains("secret-token"));
    }

    /// The status stands when the body stalls: the request's time limit
    /// passes in virtual time, once the head is there.
    #[tokio::test]
    async fn a_stalled_error_body_leaves_the_status() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let _ = s.read(&mut [0; 4096]).await.unwrap();
            let head = b"HTTP/1.1 500 Oops\r\ncontent-length: 500\r\n\r\noops";
            s.write_all(head).await.unwrap();
            std::future::pending::<()>().await;
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let resp = client
            .get(format!("http://127.0.0.1:{port}/"))
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .unwrap();
        tokio::time::pause();
        let e = status_error(resp, 500, None).await;
        assert!(matches!(e, Error::Status { status: 500, .. }), "{e:?}");
    }
}

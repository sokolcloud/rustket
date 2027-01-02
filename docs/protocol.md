# Rocket.Chat protocol notes

Verified against the dev server (Rocket.Chat 8.9.1) with curl and the live tests in
`crates/rocketchat/tests/live.rs`. Captured responses: `crates/rocketchat/tests/fixtures/`.

## Envelopes and errors

- Success: the payload plus `"success": true` at the top level (`{"message": {...}, "success": true}`).
  The login response is different: `{"status": "success", "data": {...}}`.
- Errors come in these shapes:
  - `{"success": false, "error": "...", "errorType": "error-room-not-found"}`, HTTP 400.
    `error` is a sentence that ends with `[errorType]`.
  - `{"success": false, "errorType": "invalid-params", "error": "must have required property 'roomId'..."}` (schema validation)
  - `{"success": false, "error": "Unauthorized", "status": "error", "message": "Unauthorized"}`, HTTP 401
    (wrong password, bad resume token)
  - `{"success": false, "error": "You must be logged in to do this.", "status": "error", "message": "..."}`, HTTP 401
    (missing or revoked token)
  - `{"success": false, "error": "unauthorized"}` for a permission error (`rooms.hide` on a foreign room). It is
    not mapped to `Error::Unauthorized`.
  - Some endpoints answer HTTP 200 with `success: false`, so the client checks the body as well as the status.
- `POST /api/v1/logout` answers HTTP 200 with an **empty body** (`Content-Length: 0`).
  The token is invalidated anyway (`me` → 401 afterwards).
- Rate limiting is disabled on the dev server (12 fast logins and 30 fast `sendEmailCode` calls all
  succeeded), so the 429 mapping (`x-ratelimit-reset` = epoch ms, body `... [error-too-many-requests]`)
  is only unit-tested.

## Login (`POST /api/v1/login`)

- Password: `{"user": "alice" | "alice@rustket.local", "password": "..."}`. A Meteor digest
  `{"digest": sha256_hex, "algorithm": "sha-256"}` is accepted in place of the plain password.
  The client sends the digest. `{"hashed": ...}` from rest-typings returns HTTP 500.
- Success: `data = {userId, authToken, me}`. `me` is the full `IUser` with
  `settings.preferences`, `services.password.exists`, `services.email2fa.enabled`, `email`,
  `avatarUrl`, `isOAuthUser`.
- Email 2FA (carol), first attempt: HTTP 401
  `{"error":"totp-required","details":{"method":"email","emailOrUsername":"carol","codeGenerated":true,"availableMethods":["email"]},"message":"TOTP Required"}`.
  If an earlier code is still valid, `codeGenerated` is `false` and `codeExpires` is set. No new
  e-mail is sent in that case; the code from the previous e-mail still works.
- Retry with `"code": "435478"` in the same body. The e-mail shows the code as `435-478`, and
  `TwoFactorCode` removes the dash. A wrong code returns HTTP 401 `totp-invalid` with the same
  `details`. Each code works once.
- `POST users.2fa.sendEmailCode {"emailOrUsername"}` is public. It answers `{"success":true}` even for
  unknown users.
- Resume: `{"resume": "<token>"}`. 8.9 returns the **same** token. An invalid token returns 401 `Unauthorized`.
- LDAP: `{"ldap": true, "username", "ldapPass", "ldapOptions": {}}` is accepted. With LDAP disabled
  the server falls back to a password login.
- OAuth (legacy): `{"oauth": {"credentialToken", "credentialSecret"}}`. SAML: `{"saml": true, "credentialToken"}`.
  CAS: `{"cas": {"credentialToken"}}`.
- 2FA with non-password logins: a top-level `code` is **ignored** for LDAP/OAuth/SAML/CAS. The
  server only honours `{"totp": {"login": <original login body>, "code": "123456"}}`. Verified live
  for LDAP and for OAuth. With email 2FA enabled for the Keycloak user, the first
  `{"oauth": {credentialToken, credentialSecret}}` answers `totp-required`, and repeating the
  wrapped request with the **same** credentialToken/credentialSecret succeeds, because the pending
  credential is not consumed by the failed attempt. `LoginRequest::body_with_code` builds this
  form. Password logins keep the top-level `code`, which works.
- Disabling email 2FA (`users.2fa.disableEmail`) answers `errorType: totp-required` and needs the
  `x-2fa-*` headers with an e-mailed code.
- 2FA on protected endpoints: send the headers `x-2fa-code` / `x-2fa-method` (`totp`, `email`, or
  `password` with the SHA-256 hex of the password). On 8.9, `users.generatePersonalAccessToken` did
  not ask alice (no 2FA) for a code shortly after login. A personal access token is used exactly
  like a login token (`X-User-Id` + `X-Auth-Token`).

## Login services (`GET /api/v1/settings.oauth`, public)

- Built-in OAuth providers (google, github, gitlab, …) carry **`name`**, not `service`, and only
  `clientId` plus button fields. Custom OAuth, SAML and CAS carry `service`.
- Custom OAuth (`keycloak`): `serverURL`, `authorizePath` (relative), `tokenPath`, `identityPath`,
  `scope`, `loginStyle`, `showButton`, `custom: true`, button colours.
- SAML: `service: "saml"`, `clientConfig.provider`, `entryPoint`, `buttonLabelText`. It only
  appears once the provider config is valid (a certificate is set).
- CAS: `service: "cas"`, `login_url`, `base_url`, `width`, `height`, `autoclose`. The public settings
  `CAS_enabled` and `CAS_login_url` hold the same information.
- The legacy authorize URL `…/auth?client_id&redirect_uri={server}/_oauth/keycloak&response_type=code&state&scope`
  works with an unpadded base64url `state` (the decoder is Node's `Buffer`). The `/_oauth/keycloak`
  page does not issue an HTTP redirect. It renders
  `<div id="config">{"credentialToken":…,"credentialSecret":…,"redirectUrl":"rocketchat:&#x2F;&#x2F;auth?host=http:&#x2F;&#x2F;localhost:3000&#x2F;&type=oauth&credentialToken=…&credentialSecret=…"}</div>`
  and JS navigates there. `/` is HTML-escaped, and `host` has a **trailing slash**.
- The public setting `Accounts_OAuth_Use_Modern_Flow` defaults to `false`.
- Rocket.Chat 9.0 removed the legacy Meteor OAuth flow and that setting (PR #42369): Apple,
  GitHub, GitLab, Google, Nextcloud and custom OAuth always go through Passport
  (`/oauth/{service}?loginClient=desktop`, state/PKCE in the server session). A legacy authorize
  URL ends on the server's `/login` → `/home`, never on `rocketchat://`. With 2FA the server
  redirects to `/2fa/{method}/{challengeId}?loginClient=desktop`; the web app asks for the code
  and then deep-links a Token link (`?host&token&userId`). The client uses the modern flow for
  every server ≥ 9.0.
- Login style in the modern flow (source of 8.9.1; the button, the callback and the message
  listener work the same in 9.0.0). `settings.oauth` sends `loginStyle` of a custom service as
  stored: `popup` (the default of a new one, `addOAuthService.ts:97`), `redirect` or `""`
  (`apps/meteor/server/api/v1/settings.ts:205-210`). Only `popup` ends on a page that does
  `window.opener.postMessage` (`passportOAuthCallback.ts:22-35, 73-76`); `""`, a missing or an
  unknown value end in the redirect (`addPassportCustomOAuth.ts:60`). `loginClient` changes only
  what is posted, not where. Built-in services pass no style to the callback, so they always
  redirect: Apple's record says `popup` (`appleOauthRegisterService.ts:102`) and its callback
  ignores it (`applePassportOAuth.ts:149`).
- The web app's button of a `popup` service opens `/oauth/{service}?loginClient=…` with
  `window.open`, keeping the page's own `loginClient`
  (`packages/web-ui-registration/src/LoginServicesButton.tsx:42-49`). The page posted to goes to
  `home?resumeToken&userId&loginClient` (`useOAuthPopupCommands.ts:21-36`), or to `/2fa/…` first,
  and `useLoginOtherClients` opens the Token link. The client therefore starts such a service at
  `/home?loginClient=desktop`. The legacy flow is not affected: the client puts its own
  `loginStyle: "redirect"` into `state`.

## Settings

- `settings.public` is paginated, and `count` is capped at 100 (`API_Upper_Count_Limit`). `count=0`
  returned everything on the dev server, but that depends on `API_Allow_Infinite_Count`, so the client
  fetches pages of 100. 393 public settings on the dev server.
- All of them come in one request: `POST /api/v1/method.call/public-settings:get` without params
  answers a method result with the array of the same entries; 46 KB for the 393 of the dev server.
  The method's name counts only in the body; in the path its slash goes as a colon, as the web
  client sends it (`ddpOverREST.ts`): a plain slash is not found, and reverse proxies refuse or
  decode a `%2F`. The route has no REST rate limit, only the DDP limiter's per token and method.
  `settings_public_all` asks this, for at most 10 s (a sixth of the API timeout) and 64 MiB (16 MiB
  in the phone apps), and then the pages whenever it brought no list: the method unknown or refused, a proxy's block page
  with whatever status, no answer, an answer too large. Only a server out of reach or not trusted
  is an error at once.
- A setting that weighs more than 4 MiB is left out of the list and ignored as a change (a
  1 MB custom script passes); the others stay. More settings than the client takes (10,000, or
  their bytes or weight) are an error and the client keeps those it had: a missing one would read
  as its default.
- Filtering by ids: `settings.public?_id=Site_Name,CAS_login_url` (comma separated).
- Entries: `{_id, value, enterprise, invalidValue?, modules?}`. `type` is not included.

## Sync

- A start asks `/me` beside the WebSocket's connect and login (`Session::start_with_rest`), so that
  it costs no round trip of its own. Its answer is looked at only after the login succeeded; then
  only Rocket.Chat's own 401 ("You must be logged in…") ends the session, any other 401 (a proxy's,
  a captive portal's) is a failure to retry. One that failed in passing is asked once more, but for
  a rate limit: the login was accepted, so the session starts without the user
  (`SessionEvent::ReadyWithoutUser`) and asks `/me` again after the server's wait, as after a hint.
  Whose token it is the live login has said by then (its `id` is compared with the credentials').
  Only the first try of a start asks beside the connect; the tries after a failed one ask after the
  login. Through a proxy with a sign-in `/me` waits for the login: two connections at once
  would send a refused sign-in twice. Before the login brings the user online `/me` says `offline`:
  `statusDefault`, the status they chose, stands for it. Then come the subscriptions, with the few
  settings the session goes by beside them, and then the full load: about 7 round trips from
  nothing to the room list on a new TLS connection (TCP, TLS, the upgrade, `connect`, `login`, the
  subscriptions, the load).
- The full load asks `/me` itself, beside its other requests: a change made after the start asked
  and before the subscriptions is told by no event. Where the user is known (saved, or from the
  sign-in), a rate limit of that `/me` fails no load: it is owed (`InitialData::me`), and a load
  that began before the saved user was read and failed on it runs again at once when they are known,
  once (`SyncDriver::user_came`). That user is taken from the saved data also when an event told of a
  room before it was read; the saved rooms are not. While the session has had no `/me` since its start
  (from the moment it is there, before its "connected"; the answer of a profile save is none) the desktop
  changes no status by itself and writes nothing into the service rooms (`Workspace::me_unconfirmed`). A session that started without the user shows the `statusDefault`
  known instead of "offline", or `online` once its `statusExpiresAt` has passed. It asks `users.presence` without `ids`, beside
  the rest: everyone who is not offline (`full: true`).
- The session asks `/me` again after a `userData` hint, after a reconnect (once the subscriptions
  are renewed) and after a change of the user's own roles (`roles-change`; the server sends no
  `userData` for it) or name. What it tells since a sync asked its own `/me` is not replaced by
  that sync's (`Workspace::snapshot_me`); an owed `/me` whose answer is dropped for it stays owed.
- A sync (`rustket-core`, `sync.rs`) has essential parts: subscriptions, rooms, at the full load
  the user, and the open rooms' `chat.syncMessages`. Everything else is optional: settings,
  permissions, roles, custom emoji and statuses, the server's version, presence, and `/me` in a
  catch-up. All are asked at the same time; the rooms' times are read before, and the rooms'
  messages are applied after the rooms.
- A new connection gives a running sync up: it may hang on the old one. The next starts from the
  same `lastUpdate`, and a late result of the old one is dropped (`sync::driver::Run`). After
  three in a row the running one is left to end, so that a flapping socket does not keep a slow
  sync from ever finishing. The second `Reconnected` of one connection (`complete: true` after a
  `complete: false`) and every other `Resync` give nothing up; they ask for one more sync.
- A send the server has not answered is not repeated blindly. The desktop gives up the sends that
  began on an earlier connection once the sync of the new one has arrived, not at the loss: until
  then REST may still bring the answer. Each given up is looked up (`chat.getMessage`) when its
  turn comes, and sent again with the same `_id` only if it is not there (`crate::cache`,
  `give_up_sends`). One whose room is encrypted now and has no usable key waits for the key or the
  user's word first, and is looked up then; the resync, the stream or the room's first page can
  bring it before. A message that reaches the server twice is stored once: for a known `_id` the
  server inserts nothing, and `chat.sendMessage` then answers an error, not the message (8.9.1:
  `sendMessage` returns nothing and `normalizeMessagesForUser` fails on that), so a resend that
  failed is looked up again.
- A sync that failed is tried again after 2 s, doubling to 60 s; one refused for asking too often
  not before the server's `retry_after` (at most 2 min of it: it is reckoned from two clocks, and a
  wrong one must not leave the app empty for long). The tries of a session's start wait by
  the same rule. Every wait of a start, a sync, its owed parts and a repeated `/me` is spread so that
  clients refused together do not return together (`rocketchat::spread`): up to 3 s more after a
  rate limit, else up to half of the wait and at most 3 s; never less.
- Once the essential parts are in, the optional ones get 5 s more (`sync::OPTIONAL_WAIT`). One that
  failed or is late is owed: what was known stays, and it is asked again by itself, not the whole
  sync, after the server's `retry_after` or 30 s, doubling to 10 min (`sync::OwedDriver`). Where
  everyone's presence did not come (a long list on a slow link), that of the partners of direct
  chats alone is asked then. One the
  server refused (a 4xx other than 408 and 429, an endpoint it does not have; a gateway's 401 page is
  no answer of the server and is asked again) is owed to the
  next sync only. The one exception to "what was known stays": the E2E settings are forgotten when
  they do not arrive with a full load, or with a catch-up while E2E is known as off, so that
  encrypted rooms fail closed (`docs/e2e.md`).
- `permissions.listAll` and `emoji-custom.list` take `updatedSince`. Each has a time of its own,
  the `since` computed by the last sync in which it succeeded (the newest server time of its rooms
  and subscriptions minus 30 s, or the one before); without one it is asked in full and the answer
  replaces the table, but for what events said meanwhile. Subscriptions and rooms go by the last
  sync.

## History

- The client uses `loadHistory` through `POST /api/v1/method.call/loadHistory` with params
  `[rid, end|null, limit, ls|null, showThreadMessages]` (`showThreadMessages` defaults to `false`
  like the web client's main timeline, user preference `showThreadsInMainChannel`; thread replies
  sent with `tshow` are still included). Reasons:
  - it works for every room type; `channels.history`, `groups.history` and `im.history` are
    type-specific;
  - it returns `firstUnread` / `unreadNotLoaded` when `ls` is given;
  - it returns the same messages with `md` as `channels.history`.
  Dates in the result are EJSON `{"$date": ms}`, so `RcDate` accepts both forms. Messages come
  newest first. On the server `end` is exclusive, so messages that share the boundary millisecond
  would be skipped. The client sends `end = before + 1 ms`, which makes `before` inclusive, and
  callers drop `_id`s they already have. Use `HistoryCursor`, which dedups and decides the end on
  the raw page length. When a whole page shares one millisecond it doubles the limit (up to 400)
  and, as a last resort, steps past that millisecond, skipping the rest of that millisecond.
- `loadHistory` returns `result: false` (not an error) for a missing room or a room the user cannot
  access. The client maps it to `Error::Api{error_type: "error-not-allowed"}`.
- `chat.getThreadMessages?tmid&offset&count&sort` (20 requests per 10 s) has no cursor, and its
  offsets move with every reply that comes or goes. The pages of a thread
  (`rustket-core`, `timeline/thread.rs`; newest first) therefore repeat up to three loaded
  replies, and one that brings none of them again is dropped: it is asked for once more where the
  `total` puts the end of the loaded part (new replies stand at the newest end, but for the
  10 s a client's clock may be off, so that part reaches down at least as far as the total grew), then at offset 0, from where the pages walk
  down again and fill the gap. Only where nothing can be repeated (pages of one reply, refused
  entries) does the `total` alone prove that a page adjoins.
- `chat.syncMessages?roomId&lastUpdate=ISO` → `{result: {updated: [...], deleted: [{_id, _deletedAt}]}}`.
  The server returns every message of the room (thread replies included, `_hidden` not) with
  `_updatedAt > lastUpdate` and every trashed one with `_deletedAt > lastUpdate`, without a limit
  or paging. The stamps come from the app server's clock at write time, so a write can become
  visible after a later one; the client asks from 30 s (`sync::SAFETY_MARGIN`) before the room's
  catch-up time.
- The catch-up time of an open room (`Timeline::last_updated_at`, `rustket-core`) is a server time
  up to which the client holds every change of the room's loaded window; it may lag, it must
  never lead. Only evidence moves it: the newest `_updatedAt` of the first page (the newest
  window), of a resync's room sync (asked from it), and of a stream message while no event can
  have been missed; the one fallback, after an empty or failed first page, sets it from the
  room's own times, else from the clock less a margin, if still unset
  (`Timeline::set_sync_watermark_if_missing`). A REST result (an own send, an edit, an upload, a
  fetched message, an older page) leaves it alone: the socket may be dead without the client
  knowing yet (after sleep the heartbeat notices it only later). From every sign of missed
  events (a connection that is not connected, a `Degraded` naming the stream of every room's
  messages, every `Resync`, a new session's `Ready`; the core's dispatcher sees them all) every
  open room is held: stream messages no longer move its time. A `Degraded` naming a room's own
  timeline stream (`deleteMessage`, `deleteMessageBulk`, `messagesImported`, `messagesRead`)
  holds that room alone, until a resync that starts once they are back. The streams count as
  whole again only after a new session's `Ready` or a `Resync` sent while nothing is missing: the
  session's `Resync` with `complete: true` after a loss (the one sent at `resync_wait` while
  subscriptions are still down or pending has `complete: false`), and no
  `stream-room-messages` stream down in the last `Degraded`
  (other streams, such as typing or user notifications, do not hold the rooms). A pump's
  `Lagged`, `Overflow` or `TokenRefused` `Resync` says nothing about the subscriptions and does not
  end a loss.
  The hold ends for a room when a resync whose room times were read after the last sign, while
  the streams were whole, applies its room sync, or when its first page, asked under the same
  condition, arrives. A room whose room sync failed keeps its time for the next resync; the
  desktop resets and reloads it when no further resync is coming
  (`sync::driver::reset_left_behind`), and a first page asked before a new session and still in
  flight at its full load is dropped and asked again. A room loaded before the
  session's `Ready` is loaded again after the full load. The rows of a room that is loaded again
  stay on screen, not trusted (nothing is read from them), until the newest page replaces them all
  (`Timeline::reset`). A room left while its watch is rate limited is forgotten with it; opened
  again it is held until the `Resync` that follows its streams. The value is not stored in the
  offline cache.
- `method.call` body: `{"message": "<stringified {msg:'method', id, method, params}>"}`. The response
  is `{"message": "<stringified {msg:'result', id, result|error}>", "success": bool}`. Errors look like
  `{"isClientSafe":true,"error":404,"reason":"Method 'x' not found","errorType":"Meteor.Error"}`.
  `error` can be a number.

## Messages

- `chat.sendMessage {message: {_id, rid, msg, tmid?, tshow?}}` keeps the client `_id`. A second
  one with an `_id` that is stored already changes nothing and answers a 400 without an
  `errorType` (`Cannot read properties of undefined (reading 'starred')` on 8.9.1, `'u'` on 8.9.3).
- An edit removes mentions that are no longer in the text (`chat.getMentionedMessages` drops the message).
- Reactions: `{":thumbsup:": {"usernames": [...]}}`, without `names` unless real-name display is on.
- A quote is a message whose text starts with `[ ](<permalink>)`. The server adds an attachment
  `{text, md, message_link, author_name, author_icon, ts, attachments: []}`, and the URL entry gets
  `ignoreParse: true`.
- Pinning a message sets `pinned`, `pinnedAt` and `pinnedBy` on it and creates a `message_pinned`
  system message that carries the pinned text as an attachment.
- `md` output on 8.9 includes `SPOILER`, `SPOILER_BLOCK`, `TIMESTAMP` (with `fallback: [start,end]`),
  `TABLE` / `TABLE_ROW` / `TABLE_CELL` (with `align`), `HORIZONTAL_RULE`, `KATEX` / `INLINE_KATEX`
  (`\[ \]` and `\( \)`; `$$` stays plain text), and `LINE_BREAK` (`value: null`).
  `color:#ff0000` stays plain text (the colors option is off). Emoji nodes are either
  `{value: {PLAIN_TEXT}, shortCode}` or `{value: null, unicode}`. A message of up to 3 emoji is
  sent as `BIG_EMOJI`. `IMAGE.label` is a single node, while `LINK.label` is an array.

## Uploads and downloads

- Step 1: `POST /api/v1/rooms.media/{rid}`, multipart field `file`. It returns
  `{file: {_id, url: "/file-upload/<id>/<name>"}}`, and the file is not yet visible in the room.
- Step 2: `POST /api/v1/rooms.mediaConfirm/{rid}/{fileId}` with JSON `{msg?, description?, tmid?}`.
  It returns `{message}` with `file`, `files[]` and `attachments[]`:
  - images get `image_url`, `image_type`, `image_size`, `image_dimensions`, `image_preview`
    (a base64 JPEG thumbnail) and `image_alt` (= description);
  - other files get `type: "file"`, `format` and `descriptionMd`;
  - `title_link_download: true`.

  Step 2 has no id of the client's, and a second one for the same file posts a second message. When
  its answer is lost, the message is found by the file's id among the room's changes
  (`GET chat.syncMessages?roomId=&lastUpdate=`, replies of threads included): `file._id` and
  `files[]._id`, on a message of `t: "e2e"` too, outside its encrypted `content`. There is no
  request that asks for a message by its file. (`rustket_core::posted_file`)

  A file without step 2 is never posted: the server keeps it with `expiresAt` 24 h ahead and a
  job deletes it after that. So the client asks before step 1 and again before step 2 of a file
  sent as it is whether the room still takes it so, by `GET rooms.info?roomId=`
  (`room.encrypted`) when no live session keeps the room current. The server limits each of the
  three endpoints by default to 10 requests a minute for one address. So an answer also serves
  the question before step 1 of the room's next files, for 10 s from its request (before step 2
  the room is always read anew; an answer that arrives after a newer one goes by the stricter of
  the two), and a limited read
  is repeated after the time the server names (10 s without one, at most 60 s at once and 120 s in
  all), unless a live session answers the question before.
- `/file-upload/...` without auth → 403. It works with the `X-User-Id` / `X-Auth-Token` headers,
  with `rc_uid` / `rc_token` cookies, or with `?rc_uid=&rc_token=` query params. The client sends the
  headers, and only to its own server.
- `/avatar/{username}` and `/avatar/room/{rid}` are public. Default avatars are SVG even with `format=png`.

## Misc

- `GET /api/info` returns `version: "8.9"` (without the patch number) even when authenticated.
- `rooms.membersOrderedByRole` works for any room type and includes `roles` per member.
- `spotlight?query=dev` returned no rooms for alice, who is a member of `dev-public`. Users come
  back with `outside: true`.
- `emoji-custom.list` → `{emojis: {update, remove}}`. `custom-user-status.list` is paginated
  (`statuses`). `permissions.listAll` → `{update, remove}`.

## Client safety rules (enforced in `crates/rocketchat`)

- **Redirects**
  - API calls follow only same-origin redirects (same scheme, host and port). A cross-origin
    redirect becomes `Error::Redirect`, so the auth headers and login bodies are never re-sent.
    reqwest strips only `Authorization`/`Cookie` across origins, not `X-Auth-Token`.
  - `download()` follows a cross-origin 3xx (S3/GCS file storage) with a separate client: no
    auth headers, no cookies, no `Referer`, at most 5 hops, and never from https to http.
- **Timeouts**
  - Every request has a 20 s connect timeout. HTTP/2 connections are pinged after 10 s of
    silence and given up 10 s later, only while a request is open; uploads after 30 s and 20 s
    later, since their pings wait behind the body's bytes.
  - API calls have only a 60 s total limit. A read timeout would also cap the time to the first
    byte, so API calls don't use one.
  - Downloads have a 30 s read timeout (time to first byte and between reads) and no total limit.
  - A non-2xx body (API calls, method calls, app calls, the server's translation files and
    downloads) is read to at most 64 KiB; the rest is not read. A download's error body is read
    for at most one read timeout after the response head.
  - Uploads are guarded by a watchdog: they abort after 60 s without sending progress, or 120 s
    without a response once the whole body is sent (`Error::Timeout`).
  - All values are configurable in `RestConfig`.
- **Size of an answer** (`rest/record.rs`)
  - An answer that holds records (history, `chat.syncMessages`, message lists, a single message)
    is never refused for its size and never held as one `Value`: its envelope keeps only the
    small scalars and reads one element at a time. Up to 8 MiB the body is parsed from the
    collected bytes; past that the parse runs on a blocking thread fed by the response stream
    (a dropped caller closes it, and the parse ends). The 60 s total limit still holds.
  - One element whose weight (string and key bytes plus 256 per JSON value, and 384 more for
    every object with an entry: the map's first node) passes the element cap
    (`RestConfig::element_weight_cap`: 512 MiB; 64 MiB in the phone apps) stops being built, the rest of it is skipped, and it is counted as `refused`, never as
    `dropped`: a refused message resets nothing. A single record past it is `Error::Refused`.
    The gates' own weight (`bound::value_weight`: records, budgets, ceilings) does not count
    the 384; what a kept record is charged (`bound::from_value_apart`, `bound::from_ref_held` for an
    event) counts it for the values the model keeps raw (`customFields`, `blocks`, ...). It also
    counts 48 for every field an entry of an identifier list of objects (`mentions`, `channels`,
    `starred`) can have, which the gates' weight, 48 and the strings' bytes an entry, leaves out.
    Figures below are for the 512 MiB cap.
  - Weighed apart (a room, an inquiry, a message, in a list, a single record or a DDP frame):
    at any depth the value of a `lastMessage` key and of an `md` key; and inside an
    `attachments` value, the value of every key that is an array or an object, whatever its
    name (but nothing inside an `md`, which is kept or dropped as a whole). An `md` also has a
    limit of its own, 16 MiB (`bound::MAX_MD_WEIGHT`), which no tree the models take reaches:
    past it the value is replaced by a small one outside the models' limits, so the message
    says `md_dropped` as for any such tree. A quote (`createQuoteAttachment`) copies the quoted message's `md`, `attachments` and
    `translations`, a pin notice (`pinMessage`) its `content` and attachments, and a later server
    may copy more: naming the keys failed twice. Each is built against what is left of the
    element's 512 MiB minus a reserve `R`, the element's cap / 32 (16 MiB at 512 MiB; one number
    per element, the same at every level), and an inner one against what is left of the one
    around it minus the same `R`: past that, or with no more than `R` left, nothing of it is
    kept and it reads as `null` (charged as one value; the gates read it as absent). The reserve
    keeps `R` of room for the rest of the level after a kept value, so a copied part sized to
    what is left does not by itself leave the record around it a few bytes short. So a message
    whose `md` passes the cap is kept without it, a message quoting or pinning a heavy message
    keeps the quote or notice without the heavy copied part, an attachment keeps its caption
    without a heavy container beside it, and a room is kept without a last message heavy in its
    own keys. The rule as it is: a record is refused only when its own part (what is not weighed
    apart, one value per dropped part) passes the cap, or passes `R` after a kept part. What that
    leaves open: a member who sizes a message and then, after another user quoted or pinned it,
    grows the own part of the quoting message or of the pin notice past `R` (16 MiB of weight at
    the 512 MiB cap: about 60,000 small values) makes that one message refused for Rustket (on
    the stream and in history) while those values stay. The routes the server allows are
    reactions (one username per emoji per account, and an account that renamed itself reacts
    again: about 55,000 reactions over about ten renames, or about eleven accounts) and thread
    followers (one reply that mentions about 61,500 users of a server that has them). Closed: a
    room (the keys after its `lastMessage` are KB), a copied part of any size on its own, a
    quote's or notice's strings, link previews (a message with attachments gets none) and
    dropped parts. Accepted because the route is loud (the sized part is about 10 MB, sent to
    every client of the room with the message and again with every reaction) and the exact rule
    needs a second read of the element, which the streamed REST lists do not keep. At the
    phones' 64 MiB `R` is 2 MiB and the rule is the same: what can be lost is the one message,
    and only when its copied parts weigh more than 60 MiB. An element is
    read exactly as `serde_json` reads it when every value weighed apart ends with `R` to spare
    at its level (always up to cap × (1 − depth/32), depth counting the levels weighed apart; the
    56-quote message, 384 MiB, is far inside). A quote inside a quote adds a level. Never weighed apart: a scalar inside
    `attachments` (it is charged to the element: an attachment with millions of scalar members
    refuses it, none of them reads as `null`; the first attachment's `description` is what an
    edit starts from and what the server writes the edit's text into), the entries of a list, and
    a message's own keys (`attachments`, `content` (the E2E payload), `translations`, unknown
    ones): a message heavy there is refused whole. A value that fits is kept and charged to the
    element as before.
  - While a streamed answer is parsed, the parser holds at most a few bytes more than 512 MiB
    minus 256 of one string or key (a longer string puts its element past 512 MiB on its own):
    the rest is dropped at a character boundary, and the element that holds it is refused as if
    it were whole. (Text that is not UTF-8 has no such boundary: it
    is cut at any byte. Where it is read (a kept string, any key) the answer fails as invalid
    JSON, as it did before; in a value the reader skips it is skipped unchecked, in place as
    streamed.) A streamed answer nested deeper than 127 containers fails as invalid JSON, as
    the whole-body parse did.
  - Every element's `ts` and `_updatedAt` (an ISO string or `{"$date": ms}` of at most 255
    bytes, wherever it stands) are kept as raw times: `History::raw_oldest_ts`,
    `raw_newest_updated` of `History`, `SyncMessages` and `UpdatedSince`. `HistoryCursor` takes
    its next page from the raw oldest `ts`, so a page of refused messages still moves it;
    it halves its `count` when an answer is too large (down to 1, then the error). So do the
    lists of messages that carry a `total` (a thread's replies, threads, pinned, starred,
    mentions): their page may be shorter than asked, `Paginated::has_more` tells (in the phones'
    facade the `next_offset` of `Room.message_list`, which counts what the server sent). The searches
    have no `total` and do not: past the bound they end in the error.
  - Every answer has a bound of kept bytes (`RestConfig::answer_kept_cap`, 1 GiB, 128 MiB in
    the phone apps, the same for every endpoint): each kept element is charged twice its model's size plus its gate weight,
    the maps of its raw values and the fields of its mentions and channels
    (refused and dropped elements cost nothing), and past the bound the read stops with
    `Error::BodyTooLarge`, in place, streamed and in a `method.call` frame alike. A list of rooms
    or subscriptions, which has no smaller page to ask for, loses parts of its records first:
    the `customFields` of one answer may cost an eighth of the bound (128 MiB, 16 MiB on a
    phone), past it the heaviest are left out until half of that is left (the record says
    `custom_fields_dropped`, so a service room reads as unreadable, never as gone); past the
    whole bound the heaviest last messages go, then the fields, until half of the bound is
    left. A part gives back exactly what it was charged (`bound::from_value_apart`: its share of
    the room's own cost), so a list without its parts costs what it would have cost sent without
    them. Only a list whose bare records pass the bound fails. A page of 50
    legitimate 48-quote messages is charged about 314 MB (on a phone `HistoryCursor` asks for
    fewer); a room with an ordinary last message is charged 7 to 13 KB, so a phone lists
    some 10,000 such rooms whole, and more without the heaviest last messages.
  - An answer that is one record as a whole (`/me`, `rooms.adminRooms.getRoom`,
    `video-conference.info`) is read the same way, the whole top-level value as its one element:
    `Error::Refused` past the element cap (which a body of many small values,
    e.g. a custom field of `[0,0,…]`, reaches at about 2 million values, a few MiB; a refused
    `/me` fails the initial load), and kept past 64 MiB of body when its weight fits (streamed
    past 8 MiB, no whole-body limit). A login answer is read in place to 8 MiB (`authToken` and
    `userId` whole, `me` as an element; `Error::BodyTooLarge` past it); a real one is about 2 KB.
  - Every other JSON body is read to 64 MiB, 16 MiB in the phone apps (a long string is held up
    to three times: body, scratch buffer, value), and, read as one value, weighed while it is
    built with everything in it (128 MiB, 64 MiB in the phone apps; parsed on a blocking thread
    past 8 MiB). An answer of which only the success counts is skipped unbuilt, to 64 MiB. A
    `method.call`
    body that holds messages is read to 256 MiB, 64 MiB in the phone apps; its DDP frame is
    parsed once. An app's answer to an interaction is read to 4 MiB, as on the stream. What is
    asked before the sign-in (`/api/info`, `settings.oauth`, settings by id) is read to 1 MiB
    and weighs at most 4 MiB. Past any of these, or when the decoded length is known to be
    larger, `Error::BodyTooLarge`.
  - Lists that are not members' records are read one element at a time, streamed past 8 MiB, so
    their bytes are not held. What a list may take (phone apps in brackets), all pages together:

    | List | Bytes | One element | Kept | Elements | Past it |
    | --- | --- | --- | --- | --- | --- |
    | `public-settings/get`, `private-settings/get` (methods, held whole) | 64 MiB (16) | 4 MiB | 128 MiB (64) | 10,000 public, any private | error |
    | `settings.public` by pages | 64 MiB | 4 MiB | 128 MiB (64) | 10,000 | error |
    | `custom-user-status.list`, `commands.list` by pages | 64 MiB | 4 MiB | 128 MiB (64) | 10,000 | what came before |
    | `emoji-custom.list` | 64 MiB | 4 MiB | 128 MiB (64) | any | the first that fit; past the bytes an error |
    | `apps/languages` (desktop) | 64 MiB | 32 MiB, 8 MiB of texts | 64 MiB | any | the first apps that fit; past the bytes an error |
    | `apps/installed` (desktop) | 64 MiB | 32 MiB | 128 MiB | any | error |
    | `apps/{id}/settings` (desktop) | 64 MiB | 4 MiB | 128 MiB | any | error |

    Kept is what the elements weigh; an emoji or an app's translations cost their strings only
    (50,000 emoji of two aliases have 10 MB and pass on a phone), a private setting also the
    filters parsed from its `enableQuery`. An element past its bound is left out. A server may
    give shorter pages than the 100 asked for (`API_Upper_Count_Limit`); a longer one is refused.
    The pages also have one time limit (five API timeouts), whose end is an error, as is a first
    page past a bound. A list that was cut writes a warn line.
    No such error carries anything the server sent. A 2xx `method.call` frame that is not a JSON
    object is an invalid-JSON error without content. An error answer keeps `error`,
    `errorType`, `message` and `reason` to 512 characters and `details` only under 64 KiB.
  - A list writes a warn line for each of its first five skipped elements, then one line with
    the counts.
- **The message gate** (`bound`, `MESSAGE`): every `Message` built from JSON (REST elements,
  the DDP streams, nested and generic contexts through its `Deserialize`, the cache through
  `bound::from_cache`) is walked first. A message whose `_id`, `rid` or `tmid` is over 255 bytes
  or not a string is refused: it is not in the model (`refused` in a list, `Error::Refused` for
  a single record, no event on a stream, `None` where it is nested). Otherwise unknown keys are
  removed, `msg` is cut to 1 MiB at a character boundary (its `md` dropped), `content` over
  1 MiB is removed, membership lists keep their tails, `mentions` that lose an entry set
  `mentions_cut`, and the parts are weighed against 8 MiB in a fixed order (a capped part
  such as `content` apart); what was cut is noted in `Message::bounded` (stored in the cache under
  `_rustketBounded` only when not empty; never read from the network) and the weight in
  `Message::weight`. A room's and an inquiry's `lastMessage` is the light `LAST_MESSAGE` (what
  previews and notifications read: `msg` to 4 KiB, a one-paragraph `md` of 512 characters,
  `content` to 64 KiB). A decrypted E2E payload passes `PLAINTEXT` (`payload_pruned` when
  anything was cut). Ordinary messages come out as before, with empty marks. The
  `{uid}/notification` event is dropped when a payload id is over 255 bytes; its title, room
  name and an action's title are cut to 300 characters, its text and message to 4 KiB, a
  message type over 255 bytes to 64 characters, an `icon` over 8 KiB and a `content` over
  64 KiB are `None`, the first 8 actions whose `action` is at most 255 bytes are kept; its
  sender's id over 255 bytes drops the sender, a username over 255 bytes is `None`, the name is
  cut to 300 characters.
- **Record gates** (`bound`, `ROOM`, `SUBSCRIPTION`, `USER`, `INQUIRY`): every `Room`,
  `Subscription`, `User` and `Inquiry` built from JSON (REST, the DDP streams, login, the cache
  through `bound::from_cache`) is walked like a message. A record whose `_id` (or a
  subscription's `rid`) is over 255 bytes or not a string is refused (`refused` in a list,
  `Error::Refused` for a single record, no event on a stream, a skipped cache row); so is a
  `remove` entry of a sync answer. Texts are cut (names and labels to 300 characters, a topic,
  announcement or description to 64 KiB, a bio to 4 KiB, a status text to 512 bytes), a room's
  `name`, `e2eKeyId` or `livechatData` and a user's `username` over its bound are dropped (a
  subscription's `name` becomes `""`), `muted` and `unmuted` keep their tails with the total, a
  livechat room keeps at most 256 tags of at most 1 KiB, `customFields` past 256 KiB (a user's:
  64 KiB), depth 16 or the 4 MiB weight is removed (`custom_fields_dropped`). A record's budget
  (room 1 MiB, subscription 512 KiB, user 128 KiB, inquiry 256 KiB) governs the parts the walk
  may shorten; the parts it keeps whole, those capped on their own (`customFields`, a room's
  `lastMessage`) and the fields of a must-keep order are bounded by their own rules, not by the
  budget. The most weight a walked record can keep is pinned per kind in `CEILINGS`
  (`crates/rocketchat/tests/bounded_inflate.rs`): a room 7,453,064, a subscription 4,718,855, a
  user 143,378 (its `settings` apart), an inquiry 2,339,929, a message 9,441,547. What was cut
  is noted in the record's `bounded` (stored in the cache under `_rustketBounded` only when not
  empty; never read from the network; a stored mark that the walked record contradicts is
  dropped). A mark makes an editor field read-only and keeps the cut text from being sent back.
  A service room whose marker was dropped reads `Unreadable`; only a room the account bound is
  then taken for its service room (hidden, its reads fail with `Error::ServiceDataUnreadable`
  instead of creating a second room), never a room by its shape alone. Its data is then the
  room's last readable fields (`Workspace::service_copies`, kept in the cache's `meta` row
  `service_copies`, at most 1 MiB, read with `bound::read_stored` and `ServiceFields::parse`):
  shown, never a seed of a write; a copy goes when the binding drops its room, its marker names
  someone else or the server no longer lists the room. A push given up on such a room resumes
  once the workspace reads the room again.
  Recovery (desktop, `workspace::service_sync::take_recovery`): while the account's own bound
  service room reads `Unreadable` on a live, connected workspace and no push is in flight, the
  desktop plans one recovery per session and room (state in the server's `Shared`, keyed by
  the server's generation, the session and the user, and ended by a sign-out; a reconnect
  keeps it, a new session, another account or a restart starts over; a transient failure is
  tried again, four attempts in all). No push of the session starts while it runs, and all of
  it runs under the server's push lock (`recover_locked`); a sign-out ends its state but not
  its task, so a push or recovery of the next session waits for it at that lock. A retry time
  sets one wake-up while it is ahead; once it has passed, the first update that finds the
  recovery possible starts it.
  `RestClient::read_service_fields_for_recovery` reads `subscriptions.getOne` through the record
  transport with its own bound: the `customFields` object at most `RECOVERY_FIELDS_MAX` (4 MiB)
  by `bound::json_size` and depth 16, ids at most `MAX_ID` (a longer one refuses the
  record); past it the read fails with `ServiceDataUnreadable` and nothing is written. The
  room must be the one the binding names, a private group the user owns that is no
  discussion or team, with a marker naming the user in a known format (`ServiceFields::
  has_known_format`); a key is rewritten only when every copy holds it in a format this build
  knows (`SyncBlob::FORMAT`). `service_sync::compact` writes what the next ordinary write would
  write with nothing pending (`Part::next` over the read room and the extra rooms read from
  the server, never a copy kept from earlier reads), and only the keys that get smaller: in
  practice the removals past their time to live (30 days for flags, Later and reminders, 90
  for mention groups), which every device already treats as gone. `groups.setCustomFields`
  replaces the whole `customFields` object (checked on 8.9.1), so the write sends every key
  read, unknown ones included. The server then sends the room and the subscription changed,
  with the new fields (seen on 8.9.1: `rooms-changed` and `subscriptions-changed`, both
  readable), and the workspace reads the room again. A room still past 4 MiB costs one read
  per session and no write.
- **A field added later**: three test binaries of `crates/rocketchat` stop a change that would
  read server data around the bounds. `tests/bounded_fields.rs` stops a `Deserialize` type, a
  REST function or a whole-body read that no gate covers and `tests/bounded_exempt.txt` does not
  list with a class and a reason (out of scope is only what an administrator sets; the `GAP`
  lines are counted), a model field without a rule and a rule without a field.
  `tests/bounded_inflate.rs` stops a rule the walk does not honour: every string and value is
  inflated past its bound, every list past its count, every slot given every foreign JSON
  shape, and each kind's most weight is pinned in `CEILINGS` (a moved ceiling fails until it is
  pinned again). A rule's own bound (a label's length, a list's count) is not pinned: the guard
  tests the bound the table gives, and a change that the record's budget absorbs moves no
  ceiling, so the diff of `bound/rules.rs` is the visible decision. `tests/stack.rs` stops a gate
  that lets a document through deeper than the typed models can read on a small stack, and a
  moved depth limit until the stacks are measured again.
- **Stored rows** (`bound::read_stored`): the cache reads a row of a gated kind with the record
  transport's builder before `bound::from_cache`; a stored row whose raw weight passes
  `bound::MAX_STORED_WEIGHT` (128 MiB) while it is read is skipped without being held, like a
  refused one (an older build stored records whole). A skipped Later message leaves its room's
  scan without a time, and a cache without the own user restores no Later scan, so those rooms
  are scanned again.
- **Event values** (`session/events.rs`, design §3.2.6): every stream event is decoded from the
  borrowed DDP frame, and each value is weighed before it is copied. The `{uid}/notification`
  payload is built field by field from the frame (the derived `DesktopNotification` keys,
  defaults and types; an ordinary one decodes equal to it), each string cut before it is
  copied, `content` copied only within 64 KiB.
  - An event name over `MAX_EVENT_NAME` (255 + 64 bytes) gives no event before anything of it
    is read or copied (a debug line with its length only): on every stream, `stream-apps`,
    the omnichannel decode and `Unknown` included; the event queue charges it nothing. The
    longest name the server passes is an id and a suffix of 21 bytes
    (`subscriptions-changed`); its bare names reach 28 bytes (`omnichannel.priority-changed`).
  - Rooms and subscriptions of `{uid}/rooms-changed` and `{uid}/subscriptions-changed` go
    through their gates (`ROOM`, `SUBSCRIPTION`): a refused one (an id over 255 bytes) gives no
    event, a cut one carries its marks.
  - The omnichannel streams (inquiry queue, canned responses, `stream-room-data`,
    `{uid}/departmentAgentData`, `omnichannel.priority-changed`) are decoded once into
    `SessionEvent::Omnichannel`, rooms and inquiries through `ROOM` and `INQUIRY`, before the
    `Unknown` cap: a livechat room whose raw last message is megabytes still arrives.
    `SessionEvent::omnichannel()` returns that event.
  - An identifier over its bound gives no event (never `Unknown` with a copy of the frame):
    ids and room ids over 255 bytes in `deleteMessage`, `messagesRead`, `videoconf`,
    `user-activity`, `e2ekeyRequest` (its key id over 16 KiB), `user-status`, `Users:NameChanged`,
    `Users:Deleted` (also `replaceByUser._id`), `updateAvatar`, `roles-change`, the omnichannel
    ids; a `force_logout` session id over 255 bytes (no session id would mean every session).
  - The typing identity of `user-activity` and `typing` is kept exact up to 300 characters (a
    real name under `UI_Use_Real_Name` may be long in bytes) and the event is ignored past it;
    at most the first 8 activities of at most 64 bytes are read.
  - A `deleteMessageBulk` whose `users` or `ids` hold an entry over 255 bytes or not a string,
    or more than 10,000 entries, is not applied: it becomes `MessagesImported { rid }` (the
    room's timelines reset and reload). A list is never shortened (an empty `users` means every
    user). `replaceFileAttachmentsWith` over 16 KiB is `None`.
  - `Users:NameChanged`: a username over 255 bytes clears the username (`username_over`, never
    the old one kept), a name is cut to 300 characters (`name_cut`); the session applies both
    to its own `me`, and `set_user_activity` sends nothing while the identity it would send was
    cut. A presence status text is cut to 512 bytes, a username over 255 bytes is `""`.
  - `userData`, `banners`, `calendar`, `webdav` over 64 KiB carry `Null` (the event stays:
    `userData` is the hint to re-read `/me`); `Unknown` arguments over 1 MiB are `Null`;
    `stream-apps` arguments over 1 MiB keep only `[[key]]` (the refetch still happens); a
    `uiInteraction` over 4 MiB is `ServerInteraction::Unknown(Null)` (ignored, an open view
    stays). Each drop or `Null` writes a debug line with sizes only.
  - The event queue has a weight gauge besides its 10,000 events
    (`SessionOptions::event_weight_capacity`, 256 MiB, 64 MiB in the phone apps): a stream event is charged its record's
    gate weight and the maps of its raw values, or 1 KiB plus the cost of the raw value it keeps (a notification: its
    strings and `content` as kept), when it is queued, and
    given back when it is read, sent back by a full queue or dropped with the consumer. Past
    the limit a stream event is dropped like one past the count (one `Resync { Overflow }` covers
    every drop until it is read); one event alone passes whatever its weight, and control events
    (connection, `Degraded`, resyncs) are never dropped. The gauge bounds the session's own
    queue only: the core runner hands the events it read on through a channel of 16
    (`runner::EVENT_BUFFER`), and on the desktop up to 64 (`session::LOT_MAX`) wait after it for
    the app while it applies up to 64 more; all count events, not weight.
  - Before it, the DDP feed (the frames read and not yet decoded by the session, e.g. while a
    start waits for its subscriptions) holds `feed_capacity` frames that together weigh at most
    as much as one frame may (`DdpConfig::broadcast_weight` = `max_frame_weight`); a frame
    counts until every reader has received it, so the one being decoded is held beside the
    limit. Past the weight frames are dropped as past the
    count: the reader gets one `Lagged` in their place, after what was kept and before what
    came later, and the session asks for a resync. One frame alone always passes.
- **TLS pins**
  - A pin is bound to a host: `TlsConfig::trust(host, sha256)`. The pinned leaf is accepted only
    when the connection's server name equals that host, regardless of SAN or expiry. This is the
    usual "trust this certificate" behaviour for a self-signed server the user approved.
  - Rejected chains are recorded per host: `TlsContext::take_rejected_chain(host)`, where `host`
    comes from `Error::Certificate { host, .. }`; the last 8 hosts, at most 8 certificates each.
    Downloads from foreign hosts (pictures that messages name) follow the same trust and record
    nothing: their chain is never offered for pinning, nor in place of the server's own.
  - An `https://` proxy proves its name like a server. Its chain is never offered as the server's,
    also when both have one name: requests then keep no rejected chain for it, and
    `probe_certificate` skips the first of the two.
  - Certificate errors are never treated as transient.
- **Where an anonymous download may go** (`rest/destination.rs`): pictures that messages name, and
  file storage the server redirects to. Every hop is checked.
  - The workspace has a position: public, private network, or this machine; a destination may be no
    more local. Of the addresses of its name only those count that this machine has a route to (a
    connected UDP socket, nothing is sent); without a route to any, all.
  - **A URL of a message**, and what it redirects to: the **least** local address of the workspace
    counts, and never more than the peer of its last 2xx answer to a client with credentials
    (`Response::remote_addr`; behind a proxy the proxy, which only narrows). Before the first
    answer since a renewal only public addresses pass; a destination that the answer may allow
    waits for it, at most 20 s: not without a sign-in, and no longer than the place lasts (a renewal
    judges it once more, a sign-out or the session's end refuses it). A workspace given as an
    address or `localhost` needs no peer.
  - **A redirect that begins at the server's own file route** (`/file-upload/`, `/avatar/`, `/ufs/`,
    …): the **most** local address counts, as the storage may stand beside the server, but nothing
    past private networks unless the workspace is on this machine: its URL says so (`localhost`, a
    loopback address), or all its addresses do and its last answer came from here. It waits for no
    answer. These downloads have a
    client of their own, so a URL of a message finds none of their connections.
  - Only the workspace's own host **and port** are exempt, through a client of their own.
  - The position is asked again after a lost connection, a changed network or a wake-up
    (`RestClient::renew`) and when the session is back (`renew_place`: a sign-in page of the network
    may have answered for every name meanwhile). Other rules for the proxy ask for it again only when
    they change the way to the workspace. Downloads under way keep their connection.
  - Every other name is filtered by the addresses it resolves to, also when the answer comes after
    its request has ended. The exception are the names of the proxies the client was built
    with; a direct request to one of them is judged before it is sent.
  - One lookup per name serves all requests; its answer or failure is kept 30 s and never past a
    renewal. A download waits at most 5 s for the workspace's name (then: public only).
  - Behind a proxy the name is looked up here first, at most 2 s, and refused when **one** of its
    addresses is more local than allowed. A name that is not found here is left to the proxy. The
    proxy looks the name up again and may get another address: it has to refuse inner addresses
    itself. Which names go through a proxy is `rocketchat::proxy`'s answer for the address, the same
    that the request is sent by; a name that goes direct is refused only when **all** its addresses
    are more local. While the proxy's address cannot be used nothing goes out.
  - `Error::Destination` is a refusal by position. It counts as transient, as another network may
    allow the host: it is asked for again after a reconnect. It names no host.
  - Open: behind a proxy on this machine every peer is loopback, so the peer narrows nothing there
    and only the addresses of the workspace's name count.
- **Deep links**
  - `DeepLink::matches(&ServerUrl)` compares the full origin (scheme, host, port; a missing
    scheme means https) and requires the **same** path prefix (`host` is `Meteor.absoluteUrl()`). `http://chat.corp.com:80` does **not** match
    `https://chat.corp.com`.
  - After a match the app keeps using its stored `ServerUrl`. `untrusted_server_url()` is only for
    an "add this server?" prompt.
  - `Token` links (`?host&userId&token`, from the modern OAuth flow or browser login) carry no nonce
    the app could check, so they are a login-CSRF vector. The app must show which account would be
    added and ask for explicit confirmation. OAuth/SAML links are matched against the pending
    `credentialToken`.
- **Redirect errors**: `Error::Redirect { cross_origin }` tells a refused cross-origin redirect
  apart from a same-origin loop, too many hops, or a 307 that would have to replay a streamed body.
- **Tolerance**: an invalid nested value (attachment, reaction, URL, date, `lastMessage`) is dropped
  and logged at debug level instead of failing the message. Invalid items in `rooms.get`,
  `subscriptions.get`, history and paginated lists are skipped, logged at warn level with the `_id`
  only, and counted (`dropped`, `refused`, `raw_len`). Decide pagination on `raw_len`, not on the number of
  parsed items. `RcDate` also accepts numeric strings
  and bare numbers: values below 10^11 are seconds, larger values are milliseconds.

## Proxy

`rocketchat::proxy` alone decides which way an address goes, for REST, the live connection, the
certificate probe and the desktop's updater. An HTTP request goes out only through `proxy::Client`,
over the rules its client was built with; the live connection asks at every attempt
(`tests/one_way.rs` scans the sources for others). The push gateway has rules of its own (none:
always direct), and so has the browser that a sign-in or a call opens.

**Which way**
- The choice is `System`, `None` (everything direct) or `Manual` (one proxy for everything but its
  exceptions). `System` is the environment when `HTTP_PROXY`, `HTTPS_PROXY` or `ALL_PROXY` names a
  proxy (upper case before lower case; `NO_PROXY` has the exceptions), else the settings of Windows,
  macOS, KDE or GNOME and its kin; a `NO_PROXY` alone is added to their exceptions. Until
  `proxy::set` is called, and always in the phone apps, it is the environment alone.
- `wss` goes the way of `https` and `ws` that of `http`, so both connections to a server take the
  same one.
- Never through a proxy: `localhost` and names below it, loopback, link-local and unspecified
  addresses. The word `<-loopback>` among the exceptions lifts that. Private addresses follow the
  exceptions only.
- An exception that cannot be read, or can fit no server (`192.168.1`, `10.0.0.0-10.0.0.255`, a name
  in quotation marks), counts for nothing. `parse_address` refuses what nobody means as a host:
  `8080`, `192.168.1:3128`, `proxy.test,8080`.
- A proxy that is down is not gone round. An address of the environment or of `Manual` that cannot
  be used refuses every connection it is for. One of the system's settings, and a script (PAC), are
  left out: these connections are direct, and `Rules::unsupported` says so.

**The connection**
- REST: an `https` address through a tunnel (CONNECT), an `http` one as a request with the whole
  address; with SOCKS5 both through it.
- The live connection always has a tunnel, for `ws` too. A proxy that allows CONNECT to port 443 only
  so refuses the live connection to an `http` server while its REST calls work. By the proxy's scheme:
  - `http`: `CONNECT host:port` with `Host`, the client's `User-Agent` and, when it is due, the
    sign-in; nothing else.
  - `https`: the same inside a TLS connection to the proxy, whose certificate is checked as any other.
  - `socks5`: one method is offered, "name and password" when the sign-in is due, else "none".
- Of the answer to CONNECT at most 8 KiB are read, to the empty line; bytes after it are an error, as
  the server speaks only after the client. Then come TLS with the server and the upgrade, as without
  a proxy. All before that has 15 s, within the 20 s of a connect.

**What is looked up where**
- Here: the proxy's own name, and the names of servers that are reached directly.
- By the proxy: the name of every server behind it. Two are looked up here as well, only to judge
  where an anonymous download may go: the host of a picture or a storage, and the workspace's name.

**When the sign-in goes out** (the tables are in `src/proxy/gate.rs`)
- User name and password go only to the proxy they are set for. An `http` or `https` proxy is first
  asked without them, on a connection of its own; one that lets that pass, or offers no Basic, does not
  get them. SOCKS5 has no such question and gets them at once.
- After a 407 one connection tries them while the others wait, for a silent proxy at most 5 s. Once
  accepted they go with every request for 5 minutes, but to a server whose way was found to need none;
  then, or when one server was refused, the next request asks again first.
- A refusal (a 407, SOCKS5's refusal, no Basic any more) holds the sign-in back for that server. It
  does so for all servers when SOCKS5 itself refused it, or when a second `https` server is refused
  since it was last accepted; a picture's server never counts for that. The pauses are 1, 5, then 30
  minutes; for a sign-in that was never accepted in this run 5, then 30. After a pause for all, a
  server that was not refused yet asks first (the others wait a minute more), and over HTTP its
  refusal repeats the shortest pause.
- The limit of this rule: a server that the proxy always answers with a 407, whatever the password, counts
  as any other. Beside two of them (a workspace and the update address are enough) one that is asked only
  now and then can be held back for up to 30 minutes, although the sign-in is right; `retry_sign_in` ends
  it. A rule that told such servers apart sent a changed password out more often, and was not taken: that
  locks accounts. A proxy that denies an address answers 403, which is no refusal of the sign-in.
- A question or tunnel that is closed or answered without HTTP after the sign-in holds it back for
  that server only, 1, 5, then 30 minutes; silence 1, then 5 minutes each time, and at most a minute
  more once the sign-in is accepted elsewhere. What a SOCKS5 proxy does before it got the sign-in
  holds nothing back, but for "no acceptable method", which is a refusal; and reqwest does not tell
  before from after when a request itself is closed.
- All these times also go on while the device sleeps. `retry_sign_in` and a new choice end the pauses.
- While it is held back for all, an HTTP proxy is still asked without it for a server nothing is known
  of, so one that needs no sign-in stays in reach.
- An address from elsewhere (a picture in a message) is never the first to send it. Before it was
  accepted, while it is held back, and after two servers refused it, the request goes without, and a
  407 fails that request alone; it is not sent at all where the proxy is known to ask on the way to
  that server. An `http` address gets the sign-in only in the 5 minutes after it was accepted, and what
  is said to it counts for its server alone.
- After a redirect to the server's name with a final dot reqwest leaves the sign-in out. The 407 to
  that fails the request (`BadAnswer`) and says nothing of the sign-in. What a tunnel is refused after a redirect to
  another server counts for that one.
- A redirect to another server takes the sign-in along only through a tunnel, in the 5 minutes after
  it was accepted, and not to a server that it is held back for. When a tunnel without it gets a 407
  there, the proxy is asked about that server at once, so that the next one goes with it when
  it comes within 5 minutes; this one fails with `BadAnswer`, or with what the proxy said to the sign-in.

**When the setting changes**
- The next request of each client goes the new way, over new connections; requests under way end on the
  old one. What was known about the sign-in is forgotten when a choice is set.
- The system's settings are read again when somebody asks for the rules and the last reading is older
  than 5 s, on a thread of their own that nobody waits for (`set` waits at most 1 s). A reading that
  fails leaves the rules as they are. A proxy that stays the same keeps what is known about it.
- The session's watcher compares, every 5 s, the way a new connection would take with the one in use,
  and reconnects when it is another: once for each change, at most every 10 s, also while a start
  waits for its next try.

**What an error means.** `Error::Proxy` says that the request did not reach the server. It counts as
transient and never as `Unauthorized`: a proxy's 407 signs nobody out. What the server says inside a
tunnel is the server's, a 407 too. For an `http` address through an `http` or `https` proxy only the
407 can be told: any other answer of the proxy, such as its 502 page, reads as the server's.

| `ProxyFailure` | Meaning |
|---|---|
| `Unusable` | The address that is set cannot be used; nothing was sent |
| `Unreachable` | No connection to the proxy: its name, TCP, or TLS with an `https` one |
| `NoAnswer` | Connected, and the proxy stayed silent (live connection, sign-in question) |
| `Timeout` | Nothing in time; the proxy or the server (a request while connecting) |
| `SignIn { refused: false }` | The proxy asks for a sign-in and none is set |
| `SignIn { refused: true }` | One is set and was not accepted, is held back, or was left out for a picture |
| `NoBasic` | The proxy takes only other kinds of sign-in (NTLM, Negotiate, Digest) |
| `Refused` | The proxy did not connect to the server; the server may be down |
| `BadAnswer` | The proxy's answer is no HTTP or SOCKS5, is too long or ended early (REST sees one that is no HTTP as `Refused`); or it asked for the sign-in after a redirect, where it was left out |

`Unusable`, `SignIn` and `NoBasic` do not pass by themselves (`ConnectFailure::is_standing`).

## Realtime (DDP session)

Implemented in `crates/rocketchat/src/session` on top of `meteor-ddp`; verified by
`crates/rocketchat/tests/session_live.rs`. Captured stream messages:
`crates/rocketchat/tests/fixtures/ddp/` (`synthetic_*` files follow `streams.ts` for events a
test cannot trigger without changing global server state).

- Endpoint `ws(s)://host[/prefix]/websocket`, same rustls config as REST (no ALPN), header
  `User-Agent: Rustket/<version>`.
- Login after every (re)connect: method `login` with `[{"resume": token}]` →
  `{id, token, tokenExpires, type: "resume"}`. The session checks `id` against its user id.
- Since 8.9.2 the server answers every such login with `error-invalid-login-attempt` when it cannot
  tell the caller's address: `HTTP_FORWARDED_COUNT` is not the number of proxies that write
  `X-Forwarded-For` (REST still works). The token stays valid, so the session keeps trying, the
  state says that the administrator has to act, and a warning in the log names the setting.
  A rejected token answers `error: 401` (`User not found`) or `403`.
- Stream subscriptions: `sub` name `stream-<name>`, params `[eventName, {"useCollection": false, "args": []}]`
  (what the web client sends). Events arrive as `changed` with
  `fields: {eventName, args: [...]}`.
- Subscriptions accepted for a normal user on 8.9: `stream-room-messages` `__my_messages__`;
  every `stream-notify-user` `{uid}/…` event in `streams.ts`; every `stream-notify-logged`
  event except **`private-settings-changed` → `nosub` `not-allowed`**; every `stream-notify-all`
  event; `stream-roles` `roles`; every `stream-notify-room` `{rid}/…` event (including the
  legacy `typing`).
- `__my_messages__`: args `[IMessage, {roomParticipant, roomType, roomName}]` for new and edited
  messages (and system messages such as `ul`) of every room the user **can access**: joined rooms
  and also public channels the user never joined (`roomParticipant: false`; private groups the
  user is not in are not delivered). `streams.ts` types it as `[IMessage]` only. The session
  exposes the flag as `SessionEvent::Message { room_participant }`; the state layer must ignore
  non-participant messages unless that room is open (previewed) or watched. Edits carry
  `editedAt`/`editedBy`.
- `{uid}/subscriptions-changed`: `[action, ISubscription]`, action `inserted|updated|removed`.
  On 8.9 `removed` carried the full subscription (leaving a channel, deleting a DM partner);
  `streams.ts` allows `{_id, u?, rid?, t?}` only, which also decodes. Leaving a room sends, in
  this order, `rooms-changed` `updated` (the line counted in `msgs`, `usersCount` still the old
  one), the line (`ul`, `ult` in a team), for a discussion the parent's `discussion-created`
  message with its new `dcount`, and `subscriptions-changed` `removed`; no `rooms-changed` after it.
- `{uid}/rooms-changed`: `[action, IRoom]`. A new DM carries `uids`, `usernames` and
  `_USERNAMES`. Every new message also sends `updated` with `lastMessage`.
- `{uid}/notification`: `[{title, text, payload: {_id, rid, sender, type, name, message: {msg}}}]`
  (sent with the default preferences for every message in a channel, not only mentions).
- `{uid}/userData`: `[{id, type: "updated", diff: {...}, unset: {...}}]` on changes of the
  user's own document (e.g. status).
- `user-status` (notify-logged): args `[[uid, username, statusCode, statusText, name, roles,
  statusSource, statusExpiresAt]]`, codes 0 offline, 1 online, 2 away, 3 busy. `statusText`
  is `null` when unset and `""` after clearing. A user without any DDP connection is reported as
  0 even right after `users.setStatus busy`. Initial statuses: `users.presence`.
  `statusExpiresAt` is `{"$date": ms}` or `null`.
- Status expiry (8.6+ presence engine): `users.setStatus {status?, message?, expiresAt: ISO}`
  stores `statusExpiresAt`, returned as an ISO string by `me`, `users.info`, `users.presence`
  and the login `data.me`. `statusExpiresAt` in the body is refused ("must NOT have additional
  properties"), so is a past `expiresAt` (`error-invalid-date`). Every `users.setStatus`
  without `expiresAt` drops the expiry, also a status-only or text-only one (the text stays
  when `message` is absent, unless the status is online). Online with `message` absent or `""`
  clears everything: text, `statusSource` and expiry, also an `expiresAt` of the same request
  (seen on 8.9.1; a message of blanks alone keeps the expiry and `statusSource` `manual`). The
  text is cut at 120 UTF-16 units; half a character at the cut becomes U+FFFD. `userData` names an
  empty text in `unset`, never in `diff`. When it expires the server resets a manual status to online
  without text and broadcasts it (`user-status`, `{uid}/userData` with
  `unset.statusExpiresAt`).
- `updateAvatar`: `[{username}]` after `users.resetAvatar` (no `etag`), or `{rid, etag}` for rooms.
- `roles-change`: `[{_id: roleId, type: "added"|"removed", u: {_id, username}, scope?}]`.
- `updateCustomUserStatus`: `[{userStatusData: {_id, name, statusType}}]`;
  `deleteCustomUserStatus` additionally has `_updatedAt`.
- `Users:Deleted`: `[{userId, messageErasureType: "Delete"}]`. `Users:NameChanged` was not sent
  when a user changed only their real name with `users.updateOwnBasicInfo`.
- `{rid}/deleteMessage`: `[{_id}]`. `{rid}/deleteMessageBulk` (e.g. `rooms.cleanHistory`):
  `[{rid, excludePinned, ignoreDiscussion, ts: {"$gt": date, "$lt": date}, users: []}]`
  (`ids` takes priority when present; `$gt`/`$lt` are exclusive). REST `rooms.cleanHistory`
  defaults to `inclusive: false`; the retention cron uses `inclusive` (`$gte`/`$lte`) and may
  send `filesOnly: true` with `replaceFileAttachmentsWith` (the messages stay, only their files
  are replaced). Shapes from `cleanRoomHistory.ts`, not captured.
- `{rid}/messagesImported`: args `[null]` after an import into the room; the web client clears
  and reloads the room history (imported messages never go through `__my_messages__`).
- `userData` diffs can contain `services.*` (hashed login tokens, 2FA data); the session strips
  them.
- **`userData` is untrusted**: `stream-notify-room-users` relays `{rid}/userData` from any member
  of `rid` verbatim to every other member's `{uid}/userData` (`notifications.module.ts`
  `streamRoomUsers.allowWrite`; verified live, docs/teams-videoconf.md §7.5), so a co-member can
  send `{"type":"updated","id":<victim>,"diff":{"name":"SPOOF"}}`. The session never delivers
  `SessionEvent::UserData` nor copies its fields: each one is a hint that schedules a
  `GET /api/v1/me` (debounced 250 ms, at most one per 2 s, bursts coalesced), sent as
  `SessionEvent::MeChanged` with the moment it was asked, also when nothing differs: the workspace
  keeps a status, a role or a user told since (`Workspace::apply_me_read`), so a slow answer
  never takes a newer one back.
  `stream-notify-logged`
  (`Users:NameChanged`) is server-only (`allowWrite('none')`). `roles-change` `u.name` is the acting user's name, not the target's.
- `{rid}/messagesRead` was not sent by `subscriptions.read` on the dev server (read receipts off).
- **Read receipts** (licensed module `message-read-receipt`; the dev server has no licence, so
  `Message_Read_Receipt_Enabled` and `Message_Read_Receipt_Store_Users` read `false` there and
  `chat.getMessageReadReceipts` answers 400 `error-action-not-allowed`; shapes from the server
  sources, fixtures `synthetic_*`):
  - A message carries `unread: true` until every member has read it; the server then unsets
    it and sends `stream-notify-room` `{rid}/messagesRead` with `[{until}]` (room) or
    `[{tmid, until}]` (thread). `until` is strict: messages with `ts < until` are read, one at
    `until` is not. Without `until` the event changes nothing.
  - A room event clears the room's messages before `until`, and in an open thread's timeline
    the parent and the `tshow` copies; a thread event clears the thread's replies and their
    `tshow` copies in the room (the parent stays). The timeline an event is about (the
    room's, or the thread's) keeps the highest `until` as a read floor: a page, sync, cache
    seed or copy that arrives later with `unread: true` and `ts` below it is stored as read.
    The copies cleared in the other timeline raise no floor there, and the thread parent
    (stored outside the pages) gets none.
  - Events exist only once the room watch has settled: with receipts on, the first history
    page of an opened room waits for the watch (at most 3 s) instead of racing it; a reopened
    room ignores the watch answers and timers of an earlier opening.
  - The server marks messages read only from what each member's client reports (`ls`,
    thread reads). With receipts on Rustket reports like the web client: the automatic
    `subscriptions.read` (without `readThreads`) also runs when the alert is held by unread
    threads and a newer message from someone else arrived, still only after the first unread
    message was on screen; an open thread at the bottom is read (`chat.readThread`) once per
    newer reply from someone else, followed or not. With receipts off nothing of this applies.
  - `chat.getMessageReadReceipts` takes only `messageId`, returns `receipts` unsorted and
    unpaged, possibly with several rows per user and without `user`; Rustket keeps the
    earliest row per user and leaves out the author. The "Not yet" list comes from the
    room's first 100 members (`rooms.membersOrderedByRole`, `im.members` for DMs), which
    carry `subscription.ts` (when they joined): a member who joined after the message counts
    once they open the room.
- **Read marks**: DDP `readMessages` `[rid, readThreads]` and `readThreads` `[tmid]` do what REST
  `subscriptions.read` / `chat.readThread` do, answer `{"msg":"result","id":…}` without `result`,
  and fall under the DDP method limits (10 / 10 s per connection, 20 / 10 s per user) instead of
  the REST default (10 / 60 s per IP and route). A bad room id is `error-room-does-not-exist`; a
  server without the method answers error `404`. `readMessages(rid, false)` clears the room's
  unread and mentions but leaves `alert: true` while an unread thread remains (verified live).
  Rustket sends every bulk read mark through one paced queue (`rustket_core::reads`,
  `crates/rustket/src/reads.rs`), REST only as the fallback.
- **Typing**: the web client calls the DDP method `stream-notify-room` with params
  `["{rid}/user-activity", username, ["user-typing"], {}]` (extras `{tmid}` in a thread). The
  server (`notifications.module.ts` `canType`) relays it only if the identity equals the user's
  current `name` when the public setting `UI_Use_Real_Name` is on, else the current `username`;
  otherwise it drops the publish silently. The result is `null` either way. The session reads
  `UI_Use_Real_Name` at start, tracks `public-settings-changed`, and keeps its user current from
  `/me` re-reads (Sync, above) and from `Users:NameChanged`.
  Stop: same call with `[]`. Receivers get args `[username, activities, extras]`. The web client
  debounces by 500 ms, renews every 5 s and expires remote activities after 15 s. Other
  activities: `user-recording`, `user-uploading`, `user-playing`. The legacy
  `["{rid}/typing", username, true]` publish returns `null` but nothing is relayed, so the
  session does not subscribe `{rid}/typing` by default.
- Token revocation: after `POST /logout` from another client with the same token, the server
  closes the socket; the resume login on reconnect fails with `401`, and the session emits
  `LoggedOut` and stops.
- Rate limiting: Rocket.Chat's DDP rate limiter (on by default in production, off on the dev
  server) also counts `sub` messages: per stream *name* (e.g. all `stream-notify-user`
  subscriptions together) 80 per 40 s per user and 40 per 40 s per connection. A refused or
  later stopped sub gets `nosub` `{error: "too-many-requests", details: {timeToReset: ms}}`, and
  meteor-ddp never renews a stopped sub. The session therefore supervises every subscription:
  a stopped one is re-subscribed with per-stream jittered backoff (never before `timeToReset`, of
  which at most 5 min are waited for, plus up to 2 s; at once on a new connection: its own count
  starts anew, the user's 80 does not), reported through `SessionEvent::Degraded { streams }`
  while down, and followed by `Resync { StreamsRestored }` once back. A `watch_room` whose
  streams are all refused fails, unless every one is refused for the rate limit: that room keeps its
  watch, and `RoomWatch::missing()` names the streams until they are there. Streams that wait only
  for the limiter do not keep a `Resync { Reconnected }` or `{ StreamsRestored }` from being
  `complete`. Closing the room ends the waiting. A required stream (`__my_messages__`,
  `{uid}/message`, `notification`, `rooms-changed`, `subscriptions-changed`, `force_logout`,
  `user-status`) that fails at start fails `Session::start`. Misspelled stream names are *not*
  refused (the server answers `ready` and never delivers), so the subscribed names are pinned by a
  golden test.
- A room is watched by five `stream-notify-room` subscriptions, by `{rid}/messagesRead` too while
  `Message_Read_Receipt_Enabled` is on and by `{rid}/e2e.keyRequest` while `E2E_Enable` is (both
  settings are public, and one not known counts as on; after a lag of the feed they are read again,
  30 s or more after a read that worked). Without receipts the server sends no `messagesRead`. It
  sends `e2e.keyRequest` without looking at `E2E_Enable`; one missed so does no harm, as the waiting
  users are asked for every 10 s once encryption is on. Within 40 s the limiter lets in eight rooms
  with both settings off, six with one of them on and five with both. Turned on, the open rooms ask
  for the stream at once, and a `Resync` brings the read marks made before it was there; turned off,
  a subscription that is there stays until its room is closed.
- Ordering: all stream subscriptions are keep-alive handles and one task decodes the
  client-wide data feed, so events keep the server's order. Control events (connection state,
  `Resync`, `Degraded`) are never dropped and keep their order; when the event channel is full,
  stream events are dropped and a `Resync { Overflow }` is queued. `Resync { Reconnected }` is
  emitted only while connected, once every subscription (global and watched rooms) is renewed;
  if that takes longer than `resync_wait` (15 s) it is emitted anyway (`complete: false`) and
  again once they are (`complete: true`). `Resync { TokenRefused }` follows Rocket.Chat's own 401
  ("You must be logged in…") to the `/me` re-read after a `userData` hint, also while reconnecting
  (the re-read goes over REST): the server closes a user's sockets when it removes login tokens or
  forces a logout, but not when it deletes the user (it only broadcasts `userData` `removed`), so
  the token can be dead while the socket lives. Nothing was missed; the same answer to the sync
  signs the account out (no other 401 does). At most one per 60 s: a 401 before that is asked again at the end of the interval, or
  at the next hint. Any other 401 (a proxy's page) says nothing of the token: the re-read
  is tried again like after any failure (at most 6 times), without a `Resync`, since the same proxy
  would answer the sync alike.
  The terminal event (`Connection(Closed)` or `LoggedOut`) is always the last one.
- Limits: DDP frames are capped at 16 MiB. A frame is parsed once, into a `Value` (`meteor-ddp`
  `ServerMessage::from_value`): each message moves its fields out of it, so the payload
  (`result`, `fields`) is neither copied nor held a second time as serde's buffer of an internally
  tagged enum. The session builds that `Value` within a raw weight
  (`SessionOptions::max_frame_weight`, 512 MiB by default, 64 MiB in the phone apps, the record
  transport's element cap,
  through `DdpConfig::frame_reader`), with the transport's builder and its rule for values weighed apart;
  past it nothing of the frame is kept and the rest is only scanned. A refused `result` ends its
  call at once with `Error::Refused` (`CallError::TooLarge`); any other refused frame is dropped
  with a warn line (length and `msg` only) and the connection goes on. Since a map is
  charged its first node, a built value takes about the memory it weighs, whatever its shape.
  Measured (`probe_frame_memory`, debug build, a 15 MiB frame past the
  cap, memory over the idle session): one-entry objects (`{"":0}`) 417 MB at 512 MiB and 65 MB at
  64 MiB, eight-deep chains of them 553 and 83 MB; six unread frames sent at once that each fit
  the cap about 209 MB at 128 MiB and 104 MB at 64 MiB. The phone apps, which may have 256 MB for
  everything, therefore take 64 MiB: a message of 5,000 emoji weighs 7 MB, and of the 56-quote
  message the gate keeps at most 9.4 MB at either cap. The process keeps that memory after the
  frame and reuses it for the next. A frame is one
  element: its reserve `R` (see "Size of an answer") is 16 MiB, and it is refused only when its
  own part passes the cap, or passes `R` after a kept part weighed apart. What a refused frame loses is a member's own
  message heavy in the scalar members of its attachments or in its own keys outside `md` (REST
  history refuses it too; one heavy only in its `md` or in a container of its attachments
  arrives without it, and a message quoting or pinning it arrives without the copied part,
  however the part is sized, unless its own part is later grown past `R`: tens of thousands of
  reactions or thread followers, see "Size of an answer"), the member's own typing, user-data and call signals; the changes
  of a room whose `customFields` were made heavy (anyone with the `edit-room` permission in it:
  by default its owners, which includes its creator, its moderators and administrators; the
  server copies them into every member's subscription, so every `rooms-changed` and
  `subscriptions-changed` of that room is refused for its members, also for people added to it,
  who then do not see the room appear; they lose its renames, topic and state changes, its
  unread and mention counts and its alerts until the fields shrink; REST refuses such rooms and
  subscriptions on a full load too; `customFields` is not weighed apart as a whole nor by its
  own containers, because the service sync relies on the gate's `custom_fields_dropped` mark and
  a silently dropped `customFields` could make it write over the server's keys; inside it the
  by-name rule still applies, so an `md` or `lastMessage` key in it, or a container under an
  `attachments` key in it, reads as `null` when it does not fit, harmless for the service room,
  whose fields have no such keys), a bulk
  delete of more than about 2.1 million entries (a room owner or an administrator; it shows after
  the next reload), an apps event (an administrator or an app) and results and control frames
  only a server can make that heavy. The largest legitimate
  message measured (56 quotes, transport weight 384 MiB) is a 13.7 MB frame and fits (the server's JSON is compact and
  keeps non-ASCII as UTF-8; the 17.08 MB once counted for it had `\u` escapes and spaces). A connection lost to a frame over that limit resets
  the reconnect backoff only when it was ready for 10 minutes
  (`BackoffConfig::oversized_stable_after`), other losses after 30 s (`stable_after`). Any user
  can submit a message with an empty `msg` and an arbitrary `md`, which the server relays
  verbatim (also through REST history). The models drop any `md` / `descriptionMd` tree over 32
  JSON levels, 20,000 values or 1 MiB of text before decoding it (decoding cost grows with depth
  times size); `msg` stays.
- Offline: streams are only (re)subscribed on a live connection; a subscribe that times out
  because the connection dropped is retried as soon as it is back (no backoff, not reported as
  degraded). `watch_room` called offline returns at once and `RoomWatch::missing()` lists the
  streams until they are subscribed. After every reconnect the session re-reads `me` and
  the settings it follows (`UI_Use_Real_Name` and the two of the room streams): changes while
  offline are not streamed.
- Dead connections: the heartbeat finds one after 25 s of silence and 15 s without an answer, on
  a clock that stands still while a laptop sleeps (Linux, macOS). A server that closed meanwhile
  answers the next write with a reset. What ends the WebSocket has mostly ended the pooled REST
  connections too, so the session gives its REST client new ones, also to the file
  storage behind a redirect, when the connection is lost and at `Session::reconnect_now`
  (`RestClient::renew`; requests under way keep theirs).
- A desktop that sleeps or roams (`rustket_core::session::watch`, asked for by
  `runner::run_watched`; the phones' systems tell the apps instead): every 5 s the runner asks
  whether the machine slept (Linux `CLOCK_BOOTTIME` against `CLOCK_MONOTONIC`, macOS
  `CLOCK_MONOTONIC` against `Instant`, Windows a tick 15 s late; never the wall clock) and, with a
  connected UDP socket that sends nothing and is not bound (the Mac App Store sandbox allows a
  client no bind; not yet tried there), from which local address the system would reach the
  WebSocket's peer now. Another address on two ticks running is another network. On either the
  session reconnects at once, or a start in progress or waiting starts anew, at most once in 10 s
  (a signal inside that time at its end, unless a new connection was made meanwhile). When the
  reconnects for a changed address leave from the old one again, the next such change waits
  longer while the connection is up, up to 5 minutes. Before the first connection there is no
  peer: the default route's address stands for it, so a VPN that carries only the server's network
  is not noticed then. A window that gets the focus ends a wait of more than 3 s for the next try, at
  most once in 10 s per account.
- Connecting: the WebSocket tries the addresses of the server's name in turn, IPv6 and IPv4
  alternating, the next one 300 ms after the last or as soon as one fails; the first that connects
  is used and the others are dropped. The 20 s limit covers them all.
- Logging: tungstenite logs every WebSocket frame at TRACE, including the `login` frame with the
  resume token and its result. **Never enable `tungstenite=trace` in production**; the app appends
  `rocketchat::LOG_FILTER_PINS` to any user filter (default: `rocketchat::RECOMMENDED_LOG_FILTER`).

## Session device info

- The server fills `rocketchat_sessions.device` from the `User-Agent` of the **DDP** login (REST
  logins leave it out) with `ua-parser-js` 1.0.x plus two custom parsers: `RC Mobile; …` (mobile
  app) and any UA containing ` Electron/` (name is always `Rocket.Chat`). Any other app gets an
  empty `name`/`version`; only the OS is kept, e.g. `Rustket/0.2.0 (X11; Linux x86_64)` →
  `os.name: "Linux"`, `(Windows NT 10.0; Win64; x64)` → `Windows 10`, `(Macintosh; Mac OS X)` →
  `Mac OS`. The security screen therefore names its own session itself.

## SAML hand-off to the app (8.9.1+)

- Since the 8.9.1 security hotfix the ACS (`/_saml/validate/{provider}`) stores the login under a
  **new** `Random.id()` credential token and redirects the browser to
  `/saml/{token}?saml_idp_credentialToken={token}`; the token the app passed to
  `/_saml/authorize/{provider}/{token}` is never usable, so polling `{saml: true, credentialToken}`
  only works on older servers.
- The web app hands the new token to the app (`rocketchat://auth?type=saml&host&credentialToken`)
  only when `loginClient=desktop` survives: always on 9.0, on 8.9.x only with
  `Accounts_OAuth_Use_Modern_Flow`. Otherwise the web app signs itself in with the token
  (`/saml/{token}` → `/home`); the browser session can then be passed on through
  `/home?loginClient=desktop` (Token link).
- The app accepts one such server-token SAML link per pending SAML login, logs in with it and asks
  for confirmation of the account like a Token link (login CSRF); a 2FA challenge goes through the
  normal login flow.

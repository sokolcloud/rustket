# Push gateway (`rustket-push-gateway`)

A Rocket.Chat server sends every push notification to one gateway: the first
line of its setting `Push_gateway`. Rocket.Chat's hosted gateway
(`https://gateway.rocket.chat`) serves only the official store apps. Rustket's
own gateway is a relay that the server is pointed at instead: what belongs to
Rustket's Android app goes out through Firebase Cloud Messaging (FCM) from
Rustket's own Firebase project, what belongs to Rustket's iPhone app goes to
Apple (APNs); everything else (the official apps on Android and iOS) is
forwarded byte for byte, with the server's own `Authorization` header, to
Rocket.Chat's gateway. Colleagues who use the official apps on the same server
keep getting their pushes.

Setting it up on a server, step by step, for administrators:
[push-setup.md](push-setup.md); its first section is the short way for a server
whose official apps already get pushes. This file is the reference.

It is a small service for one or a few workspaces, run beside the Rocket.Chat
server. It is not a public service: its port must be reachable by the Rocket.Chat
server only (loopback, a private network with a firewall, or `allow_from`). The
secret in its path is a second line, not the only one (see "Where the secret
travels").

The crate is `crates/rustket-push-gateway`: a library (everything, tested) and a
binary of the same name. It depends on no other crate of the workspace.

## The request it accepts

Recorded from Rocket.Chat 8.9.1 (`crates/rustket-push-gateway/tests/fixtures/`):

```
POST <Push_gateway>/push/gcm/send   or   POST <Push_gateway>/push/apn/send   HTTP/1.1
Authorization: Bearer <workspace access token>   (empty on an unregistered server: "Bearer ")
Content-Type: application/json
Connection: close

{"token": "<push token>", "options": {"title": …, "text": …, "payload": {…}, "badge": …,
 "sound": …, "notId": …, "gcm": {"image": …, "style": …}, "apn": {…}, "uniqueId": …, …}}
```

`apn` requests also carry `options.topic`, the name the app registered its token
with: its bundle id. Rustket's development builds register with `.sandbox` behind it,
and for a token for calls Rocket.Chat puts `.voip` behind the name. A `gcm` request
says nothing about the app. Each token is a separate request.

What the server does with the answer:

| Answer | The server |
|---|---|
| 2xx | done |
| 406 | deletes the token everywhere at once |
| 401, 422 | logs it, no retry |
| any other HTTP status | retries after 1, 2, 4, 8 and 16 minutes, then gives up; **a push for an incoming call is never retried** |
| a refused connection, a reset, no answer within 20 s | never retries: the push is lost |

So the gateway answers within 15 s (see Bounds), and a gateway that is down loses
every push sent meanwhile (see Running it).

The push that makes a phone ring for an incoming call (sent only with the server's
setting `VoIP_TeamCollab_Mobile_Ringing_Enabled`) goes out once: any answer but a
2xx loses it. The body does not say so itself; the gateway knows such a push, of
either service, by `options.payload`: `notificationType` `voip` with `type`
`incoming_call`. The later states of a call (ended, answered elsewhere) are retried
like any push. "Retries" below always means: all but an incoming call.

Of a refusal Rocket.Chat writes only the answer's **body** to its log, not the
status. So each refusal of the gateway's own but a 406 carries a short constant
text that begins with `rustket push gateway: ` (nothing of the request is in it).

Each Rocket.Chat process has 50 requests to its gateway under way at a time and
holds the rest back in its queue; its retries come on top, outside that number. The
environment variable `PUSH_GATEWAY_MAX_CONCURRENT_REQUESTS` of the Rocket.Chat
server raises it, per process; it is worth it only for a large server whose bursts
of pushes to the official apps take too long (at about a second per relayed push, 50
places are some 50 pushes a second). All instances together, with room for retries,
should stay well under the gateway's own 256.

With the default settings and no enterprise licence the body carries the
message text (up to 240 characters), the sender's names and the room's name
and id: the gateway sees message content.

Rocket.Chat cuts a title or a text by UTF-16 units, so a body can hold half of a
surrogate pair as a `\u` escape. A relayed request never needs its strings decoded:
the gateway reads only the token, `options.topic` of an `apn` request and
`options.uniqueId` when `workspaces` is set, and forwards the bytes it received. A
`topic` that is missing or cannot be read (half a pair in it) makes the push a foreign
one. For a send through Firebase or to Apple it decodes `options` from a copy in which
every surrogate escape that is not half of a valid pair is replaced by the escape of
U+FFFD.

## Routes

`P` is `/k/<path_secret>`; the server's setting is
`Push_gateway = http://<host>:<port>/k/<path_secret>`, **without a trailing
slash** (Rocket.Chat appends `/push/…` as it is: a trailing slash gives `//push`,
a 404 for every push).

| Request | Answer |
|---|---|
| `POST P/push/gcm/send`, `POST P/push/apn/send` | the work below |
| `GET /healthz` | 200, body `ok` |
| a known path with another method | 405 |
| anything else, a wrong secret included | 404, always with the same text |

The secret is compared by SHA-256 digests, so the time taken does not tell how
much of a guess was right.

## Bounds

Named constants in `src/limits.rs`, each tested:

| Bound | Value | Beyond it |
|---|---|---|
| Request head | 16 KiB, 64 headers, within 5 s of the connection's accept | 431; a head that does not arrive is closed without an answer |
| Body | `Content-Length` required (no chunked bodies), at most 64 KiB, within 10 s | 411; 413 before any of it is read; 408 |
| A push request, from its head to its answer | 15 s (Rocket.Chat gives up after 20 s) | 503 |
| Each outbound call (probe, send, relay) | what is left of the 15 s less 0.5 s; connect 3 s | see Relaying and The decision |
| One try at Apple | 5 s for the first, and for a second that goes ahead on a new connection; any other second has what is left of the 15 s less 0.5 s | the first: a second try over a new connection; the second: 503 |
| The token refresh (the one exception) | its own 14.5 s (the deadline less the margin), whoever started it, since other requests may wait for it too | the refresh fails; the pause below |
| Classifying a token not in the cache (the wait for an access token and the probe) | 7 s, and over 7 s before the deadline, so that a relay keeps at least 7 s | counts as "could not find out": relayed as unsure, nothing cached |
| Push requests in work at once | 256 | 503 at once, the body not read |
| A second call to Apple for one push | one, when at least 5 s of the 15 s are left (3 s when no connection was made) | the first failure stands |
| The body of an answer of Apple's other than 200 | 4 KiB, within 2 s of the status | the reason counts as unknown |
| A payload for Apple | 4096 bytes, Apple's own limit | without `sent`, then the short form, then 422 |
| A device token for Apple | 1 to 512 hex digits | 422, nothing sent |
| Device tokens Apple does not know, remembered per environment | 4096, for 6 hours | the oldest leaves first |
| Calls to one peer (the upstream, Google, Apple's two environments) without an answer, in a row | 10 | the peer is not asked for 10 s, see A peer that does not answer |
| Open connections | 1024; fewer when the process may open few files (see Connections) | up to 64 more are accepted, and for each the oldest connection that has not shown the path secret is closed (see Connections). Further ones wait in the system's listen backlog. The backlog is the system's (128, capped by `somaxconn`): past it the kernel drops new connection attempts and the client tries again after 1, 3 and 7 s; a stop resets the connections still waiting in it |
| Body shape | `{"token": <non-empty string ≤ 4096 bytes>, "options": <object>}` | 422 (not retried) |

Unknown fields anywhere are kept: a relayed request is forwarded as the exact
bytes received. The `Authorization` value is forwarded exactly as it came,
trailing white space included (`Bearer ` with an empty token stays so).

When `workspaces` is set and `options.uniqueId` is not one of them: 401, nothing
sent anywhere.

### Connections

When all connections are taken, a new one gets the place of the oldest (by its
accept) that has not shown the path secret: one whose request head is not whole yet,
or one already answered (an unknown address, `/healthz`, a head it cannot use) of
which only the unread rest is still read. So a client that opens connections and
sends nothing does not keep pushes out. A head that has arrived is looked for once
more before the connection is closed, and a request with the right path is never cut
for another one. A connection closed without a whole head is answered 503 first: were
it a Rocket.Chat server slow to write, it tries that push again. If every connection
carries a request with the right path, the new ones wait until one ends. The log has
one `warn` line a minute at most.

This needs the cap to be reached before the open files run out: each connection is a
file, and so is every outbound call. On Linux the gateway reads its limit at the start
and takes fewer connections when it is low: 416 with the 1024 files a container
usually gets, all 1024 from 1632 files on. An `info` line says so (`the limit of open
files is low`). `LimitNOFILE=4096`, or `ulimits` in Compose, gives it the whole
number.

A head has 5 s although Rocket.Chat writes it at once: its event loop may be busy
when the connection is made, a lost packet is sent again after 0.2, 0.6 and 1.4 s,
and a push whose connection was closed is never repeated. A shorter time would win
nothing, since a connection without a head goes as soon as its place is needed.

A failed accept pauses the next one (at most 50 ms) only when files or memory ran out,
and the oldest connection without the path secret is closed then too. Every other
error belongs to one connection, and its peer must not hold up the rest.

`allow_from` (Configuration) keeps other peers from taking a place at all. Behind a
reverse proxy on the same host every peer is `127.0.0.1`: the proxy has to limit its
clients itself.

Each connection carries one request and is answered with `Connection: close`
(the server sends `Connection: close` too). The server is a small HTTP/1.1 parser
on `httparse` (`src/http.rs`), not hyper's server: hyper's `server` feature needs
the crate `httpdate`, which the workspace's lock file does not have. TLS, when
wanted, is a reverse proxy's job.

## Relaying

`POST <upstream>/push/<gcm|apn>/send` with the received body, `Content-Type:
application/json` and the received `Authorization` header (none if none came).
No other inbound header is forwarded, no redirect is followed. Connect timeout
3 s; the whole call gets what is left of the request's 15 s less 0.5 s. The
upstream's status goes back as it is, with its body cut to 4 KiB (and its
`Content-Type`), except a status Rocket.Chat cannot use (below 200, 3xx, above
599), which becomes 502. A network error, a connect timeout or an answer that is
not HTTP: 502. An upstream that does not answer is given up at 14.5 s after the
request's head (the deadline less the margin) and answered 503. Both are retried.

The relay's client keeps idle connections to the upstream and reuses them for
later requests (idle ones close after 90 s). Besides the two headers above it
sends `accept: */*`, `host` and `content-length`, and no `User-Agent`.

### A peer that does not answer

Rocket.Chat has only so many places for requests to its gateway (50 per process),
for all pushes together. Were each push to wait out its 14.5 s for a peer that is silent,
the pushes for the other one would wait in the server's queue behind them. So
there are four breakers (`src/breaker.rs`): one for Rocket.Chat's gateway, one
for Google (the token endpoint and Firebase together) and one for each environment of
Apple:

- 10 calls in a row without an answer (a failed connection, a network error, no
  answer in time) open it. Any HTTP answer, a 5xx included, counts as a sign of
  life and starts the count anew; of a call made twice (A second try) an answer to
  either try is enough. An access-token refresh that hangs counts once for each
  request that gives up waiting for it, and its answer, should it still come, is a
  sign of life too. One that fails at once is no failure here: it holds nobody up
  and has its own pause.
- For 10 s the peer is not asked: a relay is answered 503 at once; a token cached
  ours is answered 503 at once, and an unknown token is relayed as unsure at once.
- Then one request at a time tries. An answer closes the breaker, a failure
  starts the next 10 s. A trial at a peer that hangs takes up to 14.5 s first, so
  trials are then up to about 25 s apart, and pushes go on that much later than the
  peer.
- An incoming call is not refused: the peer is asked for it even while the breaker
  is open, since the server would not try again. Its answer closes the breaker, its
  failure changes nothing. For Apple this is the ringing of a video conference
  (`notificationType` `videoconf`, `status` 0): the server does repeat it, but after a
  minute it is too old to be sent.

**What it costs.** A push answered 503 is tried again by the server after 1, 2, 4,
8 and 16 minutes and then dropped. So while Rocket.Chat's gateway is silent, a
push for the official apps lives through these five retries, about half an hour,
and not longer. Without the breaker the server's own queue held most of them back
(for up to two hours) and they would have come late; in an outage longer than half
an hour they are now lost. The same holds for Rustket's own pushes while Google or
Apple is silent. In return the pushes for the other peer go on during it. A short network
fault that ends ten calls in a row has its cost too: the pushes of the next 10 s
come about a minute late.

The relay and Google are asked over HTTP/1.1, Apple over HTTP/2, which it demands.

The outbound clients ignore proxy settings from the environment
(`HTTP_PROXY` and the like): a gateway must not send tokens through a proxy it
happened to inherit.

## The decision

The one place that decides is `decision::route`. An `apn` request is Rustket's by its
`topic`, see Pushes for Apple; every other `apn` request is relayed. For a `gcm`
request a token is ours exactly when our Firebase project accepts it. A cache keeps
the answer per token's SHA-256 (never the token), in memory, at most 100 000 entries
(least recently used out): `Ours` without expiry, `NotOurs` for 24 hours. A `NotOurs`
answer never replaces an `Ours` entry.

Firebase's error answers are classified by the `errorCode` of the first
`error.details[]` entry whose `@type` is exactly
`type.googleapis.com/google.firebase.fcm.v1.FcmError`. "Not ours" codes:
`UNREGISTERED`, `SENDER_ID_MISMATCH` and, for the probe only, `INVALID_ARGUMENT`
(the probe's message is constant, so only the token can be wrong).

| Case | What happens | Answer |
|---|---|---|
| 1. No `[fcm]` table | relay | upstream's, unchanged |
| 2. Cached `NotOurs` | relay | upstream's, unchanged |
| 3. Cached `Ours` | send through Firebase | success 200; `UNREGISTERED` **406** and the entry leaves the cache; `SENDER_ID_MISMATCH` 503 and the entry leaves; `INVALID_ARGUMENT` 422; anything else 503 (`QUOTA_EXCEEDED`, `UNAVAILABLE`, `INTERNAL`, `THIRD_PARTY_AUTH_ERROR`, HTTP 401 or 403 without a code, an unreadable answer, a network error, the deadline, no access token, Google not asked for now); after an HTTP 401 the access token is dropped |
| 4. Not cached | a **probe**: `validate_only` with the constant message `{"token": …, "data": {"probe": "1"}}`, within 7 s (access token included) | success: cache `Ours`, go on as in 3; a "not ours" code: cache `NotOurs`, relay, upstream's answer unchanged; anything else (an error, no answer within the 7 s, Google not asked for now): relay with the time that is left, nothing cached, and an upstream **406, 401 or 422 becomes 503** |

**The 406 rule.** 406 makes the server delete the token. The gateway answers 406 only
(a) for a token cached `Ours` that Firebase reported `UNREGISTERED` on a real send,
(b) for a push of Rustket's iPhone app that Apple answered 410 with the reason
`Unregistered` or `ExpiredToken`, or (c) by passing on an upstream 406 for a token
known not to be ours (cached `NotOurs`, just probed so, relay-only mode, or an `apn`
request of another app). Nobody may delete a token on a guess; the server's retry
meets a gateway that knows more. In the code a `Reply` carries 406 only through
`decision::send_reply`, `decision::apple_reply` and `decision::relay_reply`, which
takes the reason for the relay (`RelayBasis::Foreign` or `Unsure`) as a parameter; a
table test runs every combination of classification, upstream answer and Firebase
outcome.

A probe that has not answered within its 7 s is dropped with its request's work:
its HTTP call is cancelled, so a late answer from Google is never read and never
written to the cache. The next push of that token probes again.

A 401 and a 422 end a push without deleting the token (the server does not try
again). On a guess they are held back too: Rocket.Chat's gateway answers 422 for a
token it cannot use, and one of ours would be such a token.

**A second try.** A call to Firebase, probe or send, that fails in passing is made
once more when at least 5 s of its time are left: after an HTTP 401 without a code
at once, with a new access token; after a network error, `UNAVAILABLE` or `INTERNAL`
after 0.3 to 1 s. After a failed connection (a connect timeout included), when
nothing was sent, 3 s are enough: a probe has 7 s, of which a connect timeout takes
3 s. Not after `QUOTA_EXCEEDED`, and not after an answer that did not come in time.
Should Google have taken a message whose answer was lost, the phone gets it twice;
the server's own retry does the same.

Two requests for the same unknown token at once may both probe; no lock is held
across a network call. Should their answers differ, `Ours` stays, and a `gcm`
relay made as not ours checks the cache again before it passes a 406, 401 or 422
on: a token found ours meanwhile gets 503 instead.

## Pushes for Apple

### Which are Rustket's

The configured `[apns] topic` and the built-in one, `io.github.sokolcloud.rustket`, are
Rustket's with or without the table `[apns]`, compared letter by letter:

| `options.topic` | What happens |
|---|---|
| the configured topic | sent to Apple's production environment |
| the configured topic with `.sandbox` | sent to the sandbox environment (development builds), with the bundle id alone as `apns-topic` |
| either of them without a key for its environment, or without `[apns]` | 422 |
| the built-in topic while another one is configured | 422 |
| any of these with `.voip` | 422: a token for calls, which the app does not register |
| anything else, missing or unreadable | relayed, as a foreign app |

**A push under the built-in topic is never relayed**, whatever is configured: Rocket.Chat's
gateway cannot deliver it, would see its text, and its 406 would delete the token. For
this app a mistyped `topic` therefore costs pushes, never a token. `workspaces` is looked
at before this.

**A build of your own is known by the configured `topic` alone.** While `topic` is
mistyped, or the table `[apns]` is missing, it is a foreign app: its pushes go to
Rocket.Chat's gateway, title and text included, and a 406 from there deletes the token for
every user and app. So compare `topic` letter by letter, and run `--check-apple` and send
one test push before real use.

### What Apple's answers mean

| Apple | Answer | Besides |
|---|---|---|
| 200 | 200 | |
| 410 `Unregistered`, `ExpiredToken` | **406** | `warn` |
| 410 with another reason | 422 | `warn`; deletes nothing |
| 410 without a readable reason | 503 | `warn` |
| 400 `BadDeviceToken`, `DeviceTokenNotForTopic` | 422 | remembered by its hash for 6 hours: answered 422 without asking Apple; `warn` once a minute |
| 400 `TopicDisallowed`, `BadTopic`; any 403 but the two rows below; 429 `TooManyProviderTokenUpdates` | 503 | this environment is not asked for 60 s, then over a new connection; `error` once a minute |
| 403 `Forbidden` | 422 | `error` once a minute |
| 403 `ExpiredProviderToken` for a signed token older than 20 minutes | none yet | a new one and the second try; the same answer again is a refused key |
| 400 `IdleTimeout` | none yet | the second try over a new connection, then 503 |
| any other 400 with a reason of Apple's page; 404, 405, 413 | 422 | `warn` |
| 429 `TooManyRequests`, 5xx | 503 | `warn` |
| no answer | none yet | the second try, then 503; the breaker |
| not asked for now | 503 | |
| anything else | 503 | `warn` with the status |

The reasons are those of Apple's page "Handling notification responses from APNs". A
`BadDeviceToken` deletes nothing on purpose: Apple says it too when the two key tables
are mixed up, and then it would say it about every token.

The memory of unknown tokens protects the others: any member of a server can register
an invented token under the app's name, and Apple closes the connection of a sender
that keeps asking about such tokens. It is in memory only, so a restart empties it.

**A second try**: one in all for a push, whatever the reason: after a broken connection
or a refused stream (after 0.3 to 1 s), after the two answers above (at once), and when
no answer came within the 5 s of the first try (at once, over a new connection). It is
made when at least 5 s of the push's 15 s are left (3 s when no connection was made).

A push without an answer may have arrived all the same, and is then sent twice. The
server would send it again too, a minute after the 503, and a ringing call would be too
old by then. Every push has an `apns-collapse-id`: made from the message's or the call's
id, or for any other push from its time, user, title and text. Both tries and the
server's own repeats carry the same one, so the phone shows one notification; it may
sound twice. An Apple that answers every push, but only after more than 5 s, counts
as silent for a push that goes ahead on a new connection.

### Connection and signature

One HTTP/2 connection for each environment, kept open. Apple gives a new connection one
request until it has seen a valid signature, so on a new connection one push goes
ahead and the others wait for its answer, within their own 15 s. One that gets no answer
holds them for 5 s, or for 10 s when its second try goes ahead too. A broken connection
starts this anew. After an hour
without traffic a ping tests the connection. If a router on the way has forgotten it
sooner, or a push was lost with a connection that Apple was closing, the pushes under way
on it come 5 s late, over a new connection. However many of them hang together, they make
one new connection between them. A try that had less than its 5 s, at the end of a push's
time, makes none.

After a refused key or topic the next push goes over a new connection too. Apple settles
at the first push of a connection which apps it takes on it, so a change in the developer
account (Push Notifications switched on, for example) is seen only by a new one. The
gateway sees such a change within a minute and needs no restart.

Each request is signed with a JWT (ES256, `kid` the key's id, `iss` the team's id,
`iat` the time). It is made anew after 45 minutes, never used after 55, and never
replaced within 20 minutes on one connection, as Apple asks. If the wall clock and the
steady clock have moved apart by more than 60 s since it was made (the clock was set,
or the machine was paused), a new JWT and a new connection are made at once, at most
once a minute. This also ends the pause after a refusal: a wrong clock costs pushes
only while it is wrong.

## The message for Apple

`POST https://api.push.apple.com/3/device/<token>`, or
`https://api.sandbox.push.apple.com` for a development build, with the headers
`authorization`, `apns-topic`, `apns-push-type: alert`, `apns-priority: 10`,
`apns-expiration` and `apns-collapse-id`:

```json
{"aps": {"alert": {"title": "…", "body": "…"}, "badge": 3, "sound": "default",
         "thread-id": "123", "category": "MESSAGE", "mutable-content": 1},
 "ejson": "{\"host\":…,\"messageId\":…}", "userId": "…", "notId": "123",
 "sent": "1767268800123"}
```

| Member | From |
|---|---|
| `alert.title`, `alert.body` | `options.title`, `options.text` |
| `badge` | `options.badge`, when above 0 |
| `sound` | `default` for any `options.sound` |
| `thread-id`, `notId` | `options.notId` |
| `category` | `options.apn.category`, only `MESSAGE` and `MESSAGE_NOREPLY` |
| `userId` | `options.userId`, at most 128 bytes |
| `sent` | `options.createdAt`, when the server made the push, by the server's clock: milliseconds since 1970 in decimal, as text |
| `ejson` | from `options.payload` **only** `host`, `messageId`, `notificationType`, `rid`, `tmid`, `type`, `name`, `messageType`, `sender` (`_id`, `username`, `name`), `senderName`, `status`, `callId`; every other member stays here, the message (`msg`) and the ciphertext (`content`) among them |

**The time.** The app compares `sent` with the time its room was last read, which is by
the same clock, to take away the notification of a room read on another device. The
server sets `createdAt` once and repeats it with each new try, so a repeat has the same
payload. It is text, as `userId` and `notId` are, so that no number type on the way
rounds or rewrites it. Without a `createdAt`, or with one that is not a date between 1970
and 9999 as JavaScript writes it, there is no `sent`: the gateway never puts its own
clock there. Every kind of push carries it, a ringing and a test push too.

**No text from the server.** For an encrypted message, or a file without words, the
server gives no text, or only `<name>:`. The alert then keeps the title, takes the name
as `subtitle` and carries a `loc-key` in place of the body: `Encrypted message` or
`New message`, which the app shows in the phone's language. A room message is never
dropped for want of words.

**Nothing to show.** The end of a call, a ringing older than 60 s and a push that is no
room message and has neither title nor text are answered 200 and not sent.

**How long Apple keeps it** for a phone that is off: 24 hours, or
`options.apn.expirationSeconds` when that is shorter. A ringing ends 60 s after
`options.createdAt`. So a Rocket.Chat server whose clock is more than a minute behind
the gateway's rings on no iPhone; the log says so once an hour.

**Short form.** From a payload over 4096 bytes `sent` goes first (23 bytes with its
name): the rest may fit whole. What is still too large is sent with an `ejson` of
`host`, `messageId`, `notificationType`, `rid`, `tmid` and `type`, its title cut to 256
bytes and its text to 512, and with `sent` again where that fits. If it is still too
large: 422.

**`content = "id-only"`**: the alert is `{"loc-key": "New message"}`, without title and
sender, and `ejson` holds `host`, `messageId`, `rid`, `tmid` and `notificationType`
`message-id-only`; `sent` stays, unless the payload is too large with it. The server's
own "only the id" pushes keep their fixed sentence. A
test push is its title alone.

## The Firebase message

`POST https://fcm.googleapis.com/v1/projects/<project_id>/messages:send`,
`Authorization: Bearer <access token>`:

```json
{"message": {"token": "…", "data": {…}, "android": {"priority": "HIGH"}}}
```

**Data only, no `notification` block**: the app draws the notification itself.
`data` values are strings, with the keys Rocket.Chat's own Firebase sender uses:

| `data` key | from | when |
|---|---|---|
| `ejson` | `options.payload` as compact JSON | `payload` is an object |
| `title` | `options.title` | a non-empty string |
| `message` | `options.text` | a non-empty string |
| `userId` | `options.userId` (the user the push is for) | a non-empty string of at most 128 bytes |
| `image` | `options.gcm.image` | a non-empty string |
| `style` | `options.gcm.style` | a non-empty string |
| `msgcnt` | `options.badge` in decimal | an integer other than 0 |
| `soundname` | `options.sound` | a non-empty string |
| `notId` | `options.notId` in decimal | an integer other than 0 |

Wrong types are skipped, never an error; nulls inside `payload` stay. `options`
is parsed once, into these fields and the raw text of `payload`.

**Short form.** Firebase refuses data over 4096 bytes. When the bytes of all keys
and values pass 3072, or with `content = "id-only"`, the gateway sends
`ejson = {"host": …, "messageId": …, "notificationType": "message-id-only"}`
(`host` at most 2048 bytes and `messageId` at most 128, else left out), no
`title`, no `message`, and the other keys while they fit (`userId` first: the app
needs it to tell which of its accounts the push is for); the app then fetches
the text from its server (`push.get`). A test push (no `payload`) in the short
form carries only its `title`, cut to 256 bytes. If even `ejson` alone passed the
limit the answer would be 422. Lengths are tested before anything is copied.

**Access token.** A JWT signed with the service account's key (RS256, `kid` the
key's id, `scope` `https://www.googleapis.com/auth/firebase.messaging`, valid one
hour) is exchanged at `https://oauth2.googleapis.com/token`, whatever the key
file's `token_uri` says. It is fetched once at start, before any push needs it; if
that fails, the first push that needs it tries again without a pause.
From 5 minutes before its end (or from half its lifetime, if that is shorter) the
first push that comes starts its renewal and goes on with the token held, as do
the pushes after it; a renewal that fails is tried again and the token is used
until 30 s before its end (a quarter of a lifetime under 2 minutes). Times are
measured on the monotonic clock, so a change of the system time moves nothing.
One refresh at a time, in a task of its own: without a usable token the requests
that arrive meanwhile wait for it, each until its own deadline, and a request that
gives up does not cancel it for the others. After a failed refresh the next
attempt comes no sooner than 5 s later; in between, without a usable token, a
token cached ours gets 503 at once and an unknown token is relayed as unsure.
Connect timeout 3 s; answers read up to 64 KiB. The body of a success from
Firebase is read too, for at most 1 s and only so that its connection can be used
again.

## Configuration

One TOML file; an unknown key is an error.

```toml
listen = "127.0.0.1:8787"          # required: an IP address and a port
path_secret = "…"                  # required: at least 32 characters of A-Z a-z 0-9 _ -
# path_secret_file = "/run/secrets/path"   # instead of path_secret (trimmed)
upstream = "https://gateway.rocket.chat"   # optional, this default
# workspaces = ["<uniqueId>"]      # optional: only these Rocket.Chat workspace ids
# allow_from = ["10.0.0.5", "10.0.0.0/24", "::1"]   # optional: only these peers

[fcm]                              # optional: without it the gateway only relays
service_account = "/run/secrets/fcm.json"  # Google's service-account JSON, at most 64 KiB
# content = "full"                 # "full" (default) or "id-only"

[apns]                             # optional, from 0.2.0 on: Rustket on the iPhone
team_id = "XXXXXXXXXX"             # required: the developer team's id
# topic = "org.example.app"        # the bundle id; default: the app of Rustket's releases
# content = "full"                 # "full" (default) or "id-only"; apart from [fcm]'s

[apns.production]                  # TestFlight and the App Store
key_file = "/run/secrets/apns-production.p8"   # Apple's key, PEM, at most 64 KiB
key_id = "XXXXXXXXXX"

[apns.sandbox]                     # only for development builds
key_file = "/run/secrets/apns-sandbox.p8"
key_id = "XXXXXXXXXX"
```

A gateway older than 0.2.0 does not start with a table `[apns]`.

- `listen` should be an address only the Rocket.Chat server can reach (the
  gateway logs a warning at start when it is not a loopback address).
- `allow_from`: IP addresses and networks (`address/prefix`, IPv4 or IPv6). A
  peer that arrives as an IPv4-mapped IPv6 address is compared as its IPv4
  address, and an entry written IPv4-mapped (`::ffff:10.0.0.5`, or with a prefix
  of 96 or more, `::ffff:10.0.0.0/120`) is the IPv4 address or network; a mapped
  entry with a shorter prefix is an error. A peer outside
  them is closed right after the accept, before anything is read, and gives up
  its connection slot at once. Refused peers are counted in one `warn` line at
  most once a minute, which names only the peer at hand. An empty list is an
  error. It adds a check by address in the gateway itself; a firewall in front
  is still the better place.
- URLs: `upstream` is `https`, or `http` to a loopback host; no user name, query
  or fragment; a trailing slash is dropped. `[fcm] token_url` and `api_base`, and
  `api_base` in Apple's two tables, exist for tests and take a loopback host only, so
  that a configuration cannot send the access token or a push elsewhere.
- `[apns]` needs at least one of its two environments. `team_id` and `key_id` are 10
  characters of `A-Z 0-9`; `topic` has at most 155 characters of `A-Z a-z 0-9 . -` and
  is the bundle id itself, without `.voip` or `.sandbox`. A key that Apple made for
  both environments may be named in both tables. A key for another curve than P-256, an
  RSA key or a certificate stops the start.
- The configuration, secret and key files must be regular files (a FIFO or a
  device is refused before it is opened).
- The key file needs `client_email`, `private_key` (PEM, PKCS#8, RSA),
  `private_key_id` and `project_id` (`[a-z0-9-]{4,40}`); other fields are
  ignored. It is read and the key parsed once at start: a bad key stops the start.
- Error texts name the key and the rule, never a value of the secret, the key
  file or the key (an unknown key's name is printed only when it is shorter than
  32 characters and has nothing in it that looks like an id of Apple's, since it may be a
  misplaced secret). An error about an Apple key does not name its file either: Apple calls the
  file after the key's id. The
  configuration types print `<redacted>` for them.

## Logs and storage

`tracing` to stderr; the level from `RUSTKET_PUSH_GATEWAY_LOG` (default `info`).

- At start: the listen address, the upstream's host, whether Firebase is
  configured and its `project_id`; then `access token fetched` at `info`, or
  `access token refresh failed` at `warn` with its kind (`Status(400)`: Google
  refuses the key, revoked or deleted, or the host's clock is wrong; `Network` or
  `Timeout`: Google cannot be reached). With `[apns]` also `Apple configured` with the
  app's `topic` and the `environments`: compare the topic letter by letter. Apple is
  not asked at the start; `--check-apple` does that.
- At `info`, at most once an hour: how many tokens the probes found ours and not
  ours since the start. The line comes with the first token classified an hour or
  more after the start (or after the previous line), not on a timer. "ours=0" after Rustket phones have received pushes means
  the key belongs to another Firebase project (see Roll-out).
- At `info`, at most every ten minutes and only with a push: what became of the
  pushes since the previous such line (or the start), `seconds=` long. `sent`
  (Firebase took it), `relayed` (Rocket.Chat's gateway took it), `token_gone`
  (answered 406), `upstream_refused` (any other answer of Rocket.Chat's gateway),
  `upstream_silent` (no usable answer, or not asked for now), `firebase_failed`
  (Firebase refused it, failed or was not asked), `refused` (a body it cannot use,
  a foreign workspace, no Apple key for the app), `overdue` (the deadline, too many at
  once), `apple_sent` (Apple took it), `apple_failed` (Apple refused it, failed or was
  not asked), `nothing_to_show` (the end of a call, a ringing too old).
- Per request at `debug`: the service, the route taken (`relay`, `probe+fcm`,
  `fcm`, `probe+relay`, `probe+relay-unsure`, `refused`, `apns`, `apns-sandbox`,
  `apns-refused`), the first 8 hex digits
  of the token's SHA-256, the status answered and the time taken.
- At `warn`: failures by kind (upstream unreachable or late, a Firebase error
  code, the token refresh failed, the deadline, peers refused by `allow_from`)
  with the same short hash and no text from the other side.
- About Apple, with the environment and Apple's reason when it is one of its page
  (`other` when not, `none` without one): at `error`, once a minute, `Apple refuses
  every push` with what to do; at `warn`, once a minute, `Apple does not know this
  token in the environment …` and a push of the iPhone app without a key; at `warn`,
  once an hour, `a ringing was too old`; at `warn` per push the other failures.
- At `warn`, at most once a minute per status, with the number of the same
  status since the previous line (`skipped=`): an upstream 401 (Rocket.Chat
  Cloud does not accept the workspace's credential: every relayed push fails
  until the workspace is registered), any other upstream 4xx and an upstream 5xx.
  The status only. An upstream 406 or 422 has only the per-request `debug` line.
- At `warn`, at most once a minute, with `skipped=` likewise: a request to an
  unknown address (404), a wrong path secret or a trailing slash in
  `Push_gateway`. The peer only, never the path.
- At `warn`, at most once a minute, with the number since the previous line
  (`count=`): `every connection is taken: closing the oldest without a valid
  request`, with the address of one of them (Connections); `accept failed` with its
  kind.
- A breaker (A peer that does not answer): one `warn` line when it opens, one
  `info` line when it closes, with the number of calls it held back (`refused=`);
  nothing per push meanwhile.
- Never, at any level: a push token, the `Authorization` header, the access
  token, a JWT, a private key, Apple's ids of the key and the team, the address at Apple
  (it holds the token), the path secret or the request path, a title,
  a text or a payload, a user, room or message id, a body of a request or an
  answer. A test captures every line at `trace` over every route and checks it.

Nothing is stored on disk. The token cache is in memory, keyed by hash, and is
empty after a restart (the first push of each token probes again).

## What the gateway sees, and what leaves the machine

- The gateway receives each push as Rocket.Chat sends it: the push token, the
  workspace's access token (in `Authorization`), and in the default setting the
  message text, the sender's names, the room's name and id and the message id.
- To Rocket.Chat's gateway (`upstream`) goes every relayed request as received:
  the official apps' pushes, tokens that are not ours, and also an
  **own** token with its whole notification when a probe could not decide
  (Google slow or down, the key revoked).
- To Google go the probes (the token and a constant message) and, for our own
  tokens, the message's `data` (in `full` mode the title, the text and the
  payload: names, room, ids; in `id-only` mode only the host and the message id),
  plus the access-token exchange signed with the service account's key.
- To Apple go the pushes of Rustket's iPhone app. **The title, the sender and the text
  pass Apple's servers readable**, as they pass Google's, and so do the members of
  `ejson` listed under The message for Apple (the names and ids of the room and the
  sender), the user's id, the badge and the time at which the server made the push
  (`sent`). With `content = "id-only"`: the server's address, the ids of the message,
  the room and the user, the badge and that time. Rocket.Chat's gateway sees none of
  these pushes.
- Nothing else leaves the machine; nothing is written to disk.

## Where the secret travels

The path secret is part of the `Push_gateway` setting, so:

- It crosses the network in clear unless the gateway is behind TLS.
- Rocket.Chat writes the gateway's full URL, secret included, to its own error
  log whenever a connection to the gateway fails (refused, reset, a timeout).
  That log is as secret as the setting itself.

Hence the rule above: the port is reachable by the Rocket.Chat server only.

## Running it

Build only this package, so that the binary is the one the tests ran against
(a workspace build unifies reqwest's features with other crates):

```sh
cargo build --release -p rustket-push-gateway
```

```sh
rustket-push-gateway --check /etc/rustket-push-gateway.toml   # validates all, prints "ok"
rustket-push-gateway /etc/rustket-push-gateway.toml           # serves until SIGTERM or Ctrl-C
rustket-push-gateway --probe /etc/rustket-push-gateway.toml < token.txt
rustket-push-gateway --check-apple /etc/rustket-push-gateway.toml   # does Apple take the keys?
```

With a table `[apns]`, `--check` prints a second line, `Apple: <topic>
(<environments>)`.

`--check-apple` sends each environment with a key one request with an invented device
token and the text "test", which no phone gets. Apple looks at the key before the
token, so its complaint about the token shows that it takes the key. One line for each:
`Apple takes the key (production)`, `Apple refuses the key (production): <reason>:
<what it means>`, `Apple takes the key, but not for this app: …` or `could not find out
(production): <kind>`. Exit 0 when Apple takes every key, 1 when it refuses one, 2 when
that could not be found out.

`--probe` reads one push token from standard input (never from the command line,
where other users and the shell history would see it), asks Firebase with the
same `validate_only` probe and prints one line: `ours` (exit 0),
`not ours (<FcmError code>)` (exit 1) or `could not find out (<kind>)` (exit 2).
It prints and logs nothing of the token.

Exit codes of the server: 0 after a clean stop, 2 for a usage or configuration
error, 1 when it cannot start. On a stop it lets the requests in work end, for at
most 18 s (the request deadline and 3 s); whatever is still open then is answered
503 (retried by the server) before its connection is closed. The port stays open
until they have ended and up to 1 s longer (the last late answers are read then),
and every request that comes meanwhile, `/healthz` included, is answered 503 at
once. The port closes at most 0.2 s before the process ends. So a push is lost only
between that moment and the start of the new process, and a restart under load does
not stretch that time. In it another program on the host can take the port and would
receive the pushes with the path secret; the new gateway then logs `cannot listen`.
An incoming call that comes during the stop is lost: its 503 is not retried.

**While the gateway is down or restarting, every push is lost**: a refused
connection is never retried by Rocket.Chat. Run it under a supervisor that
restarts it at once (systemd `Restart=always`, `RestartSec=1`), and give it a file
limit well above its connection cap (`LimitNOFILE=4096`; with less it takes fewer
connections, see Connections): the unit of the packages does both (Packages and the
service). The host needs the system's CA certificates: Google, Apple (whose chain ends at
"USERTrust RSA Certification Authority") and Rocket.Chat's gateway are verified through
them. It needs a right clock too.

On the Rocket.Chat server (Administration, Push):

- `Push_gateway` = `http://<gateway host>:<port>/k/<path_secret>` (no trailing
  slash), with `Push_enable_gateway` on.
- Gateway mode needs the workspace registered with Rocket.Chat Cloud and its
  terms accepted: the server uses a gateway only with `Register_Server` and
  `Cloud_Service_Agree_PrivacyTerms` on, and only a registered workspace sends
  its access token in `Authorization` (otherwise `Bearer ` with an empty token),
  which Rocket.Chat's gateway needs for the official apps.
- Rocket.Chat reads these settings when `Push_enable` is switched off and on, or
  at a restart.

Trying it on the dev server: `dev/setup-push-gateway.sh <gateway URL>` switches
the dev server to gateway mode, `dev/setup-push-gateway.sh --off` restores it.

## Releases and images

The gateway has its own version, the `version` line of
`crates/rustket-push-gateway/Cargo.toml`, independent of the app's. CI
(`.github/workflows/push-gateway.yml`) builds and publishes it from a tag.

### Making a release

1. Raise the crate's version and refresh the lock file
   (`cargo update --offline -p rustket-push-gateway`: only the gateway's own line
   changes), and the version in the commands of
   [push-setup.md](push-setup.md#the-short-way) (`v=…`, three places); merge
   into `main`.
2. Wait until CI (`ci.yml`) is green for that commit on `main`: a tag starts no
   run of it.
3. Tag that commit `push-gateway-v<version>` and push the tag. The workflow fails
   at once when the tag and the crate's version differ.

The jobs, each with only the permissions it needs:

| Job | Permissions | What it does |
|---|---|---|
| Version | `contents: read` | checks the tag against the crate's version |
| Build x86_64, Build aarch64 | `contents: read` | on native runners (`ubuntu-24.04`, `ubuntu-24.04-arm`): `cargo build --release --locked -p rustket-push-gateway --target <arch>-unknown-linux-musl` (C code of AWS-LC with `musl-gcc`), checks the binary is static, starts it and stops it with SIGTERM; the crate's tests on x86_64; packs the archive; wraps the same binary into a deb and an rpm, installs each in clean containers (Debian 12, Ubuntu 22.04, AlmaLinux 9, the current Fedora) with `packaging/push-gateway/check-install.sh`, and runs the deb's service under the runner's systemd |
| Container image | `contents: read`, `packages: write` | runs no cargo and none of the repository's code: copies the two binaries into `gcr.io/distroless/static-debian12:nonroot` with a Dockerfile that has no `RUN` (checked; so no emulation), pushes one image for `linux/amd64` and `linux/arm64` |
| Image check (both platforms) | `packages: read` | pulls the pushed image by digest: user 65532, the CA certificates (Apple's root among them), `--check` of a configuration with a throwaway Firebase key, `/healthz`, a clean `docker stop` |
| Image tag latest | `packages: write` | moves the tag `latest` to the checked image (a failed check leaves it where it was) |
| GitHub prerelease | `contents: write` | the release for the tag with the archives, the packages and `SHA256SUMS` |

No job uses a secret other than its own `GITHUB_TOKEN`. A manual run of the
workflow (from any branch or tag) builds and tests only, the packages and their
checks included; it publishes nothing.

What a release publishes:

- `rustket-push-gateway-<version>-linux-x86_64.tar.gz` and
  `…-linux-aarch64.tar.gz`: the static binary (no shared library, no dynamic
  loader: it runs on any Linux of that architecture), `LICENSE`,
  `THIRD-PARTY-NOTICES.txt` (every crate linked into that binary, the Rust
  standard library and musl libc, with their licence texts; written by
  `packaging/notices.py --gateway <target>` from `Cargo.lock`), the unit file
  and the example configuration of the packages, and a short `README.txt`.
- `rustket-push-gateway_<version>-1_amd64.deb` and `…_arm64.deb`,
  `rustket-push-gateway-<version>-1.x86_64.rpm` and `….aarch64.rpm`: the same
  binary with a systemd unit (Packages and the service).
- `SHA256SUMS` over the six files.
- The image `ghcr.io/sokolcloud/rustket-push-gateway` with the tag `<version>`
  and, once it passed the image check, `latest` (push one tag at a time: with two
  releases running at once `latest` goes to whichever finishes last), with the OCI labels (title, description, source, revision,
  version, licence). The release notes name its digest. The licence and the
  notices are in the image under `/usr/share/doc/rustket-push-gateway/`. The base
  image is pinned by digest in the Dockerfile: look the digest up again for each
  release (the CA certificates that verify Google, Apple and Rocket.Chat's gateway
  come from it).
- The GitHub release is always a **prerelease** and never "latest": the desktop
  app's updater reads `releases/latest` and must never find a gateway there.

Nothing is replaced: a run stops when a release for the tag or an image of the
version exists already. When a later job fails after the image was pushed, rerun
only the failed jobs (`gh run rerun <run id> --failed`); when the image job
itself failed after its push, give the crate a new version.

**A new package in GHCR is private** until an owner of the `sokolcloud`
organisation changes its visibility to Public (the organisation's Packages tab,
`rustket-push-gateway`, Package settings), once. The gateway's image is public:
`docker pull` needs no login.

### Packages and the service

`packaging/push-gateway/build.sh deb|rpm <unpacked archive> <out dir>` wraps the
binary of a release archive; it compiles nothing, so a package holds the binary
the release's tests ran against. Both packages install:

| Path | What |
|---|---|
| `/usr/bin/rustket-push-gateway` | the static binary |
| `/usr/lib/systemd/system/rustket-push-gateway.service` | the unit (`packaging/push-gateway/rustket-push-gateway.service`) |
| `/etc/rustket-push-gateway/` | empty, mode 0750, group `rustket-push-gateway`: the administrator's configuration, path secret and key |
| `/usr/share/doc/rustket-push-gateway/` | `config.example.toml`, the third-party notices; the licence (rpm: `/usr/share/licenses/rustket-push-gateway/`) |

- They depend on `ca-certificates` only (the deb also on `adduser`), and create
  the system user and group `rustket-push-gateway`.
- An installation enables and starts nothing, and installs no configuration (it
  would hold a secret). The unit has `ConditionPathExists=` on
  `/etc/rustket-push-gateway/config.toml`: without the file a start is skipped,
  not failed. `systemctl enable --now rustket-push-gateway` once it exists.
- An upgrade restarts a running service (`try-restart`); a removal stops and
  disables it and leaves `/etc/rustket-push-gateway` with the administrator's
  files and the user (a purge of the deb removes the directory only when it is
  empty).
- The unit: `Restart=always` after 1 s and no start limit (a stopped gateway
  loses pushes), except after exit code 2, a configuration error, which a
  restart cannot cure; `TimeoutStopSec=25` for the 18 s the gateway gives
  requests in work; `LimitNOFILE=4096`; the service's own user, no capability,
  a read-only system (`ProtectSystem=strict`), no home directories, only IPv4
  and IPv6 sockets, a system-call filter. The log goes to the journal; the level
  through a drop-in (`systemctl edit`,
  `Environment=RUSTKET_PUSH_GATEWAY_LOG=debug`).
- Files the service reads belong to `root:rustket-push-gateway` with mode 0640.
  `--check`, `--probe` and `--check-apple` run as the service's user:
  `sudo -u rustket-push-gateway rustket-push-gateway --check /etc/rustket-push-gateway/config.toml`.
- The packages are not signed and there is no package repository: install the
  file from the release and check it against `SHA256SUMS`.

A manual install from the archive: the binary to `/usr/bin`, the archive's unit
file to `/etc/systemd/system`, a system user `rustket-push-gateway` and the
directory as above ([push-setup.md](push-setup.md), Any other Linux).

### The image

- `/usr/local/bin/rustket-push-gateway` as the entry point; the default argument
  is `/etc/rustket-push-gateway/config.toml`, so `--check <file>`, `--probe <file>`
  and `--check-apple <file>` work by giving the arguments after the image's name.
- Runs as user and group 65532 (`nonroot`); no shell, no package manager.
- Port 8787 is declared; the configuration's `listen` decides.
- No secret and no configuration inside: everything comes from mounted files (see
  Configuration). The only environment variable the gateway reads is
  `RUSTKET_PUSH_GATEWAY_LOG` (optional, default `info`).
- The CA certificates of the base image, `/etc/ssl/certs/ca-certificates.crt`,
  verify Google, Apple and Rocket.Chat's gateway: the gateway reads the system's
  certificates at start (rustls with `rustls-platform-verifier`, which on Linux
  reads that file; `SSL_CERT_FILE` points it elsewhere). The binary has no
  certificates compiled in, so on a host without them it cannot reach any of them.
- The gateway lets requests in work end for 18 s after SIGTERM: give the container
  more than that (`--stop-timeout 20`, Compose `stop_grace_period: 20s`).

The mounted files must be readable by user 65532, for example
`chown root:65532 <file>` and `chmod 0640 <file>` on the host.

### Running it beside a Rocket.Chat server

Inside a container the gateway listens on all addresses of the container
(`0.0.0.0:8787`; it logs the warning about a non-loopback address at start). Its
port is published on no host interface: the Rocket.Chat server reaches it over a
Docker network of their own, and `allow_from` names that network's subnet.

The configuration file for Firebase (FCM) only, as `config.toml`:

```toml
listen = "0.0.0.0:8787"
path_secret_file = "/run/secrets/path_secret"
allow_from = ["172.30.87.0/24"]          # the network below

[fcm]
service_account = "/run/secrets/fcm.json"
```

The path secret (at least 32 characters of `A-Z a-z 0-9 _ -`), for example
`openssl rand -hex 24 > path_secret`; `fcm.json` is the Firebase project's
service-account key (see Roll-out for how to check it belongs to the app's
project).

Apple's keys are further files of the same kind: each `.p8` as a mount of its own, for
example `./push-gateway/apns-production.p8:/run/secrets/apns-production.p8:ro`, named by
`key_file` in its table.

With Compose, beside the Rocket.Chat service (here `rocketchat`):

```yaml
services:
  rocketchat:
    # … the existing service, plus:
    networks: [default, push]

  push-gateway:
    image: ghcr.io/sokolcloud/rustket-push-gateway:<version>   # or @sha256:<digest> from the release notes
    restart: always
    stop_grace_period: 20s
    ulimits:
      nofile: 4096
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    networks: [push]
    volumes:
      - ./push-gateway/config.toml:/etc/rustket-push-gateway/config.toml:ro
      - ./push-gateway/path_secret:/run/secrets/path_secret:ro
      - ./push-gateway/fcm.json:/run/secrets/fcm.json:ro
    # no ports: only the push network reaches it

networks:
  push:
    ipam:
      config:
        - subnet: 172.30.87.0/24
```

Then on the Rocket.Chat server `Push_gateway` =
`http://push-gateway:8787/k/<path secret>` (no trailing slash) and the rest as in
Running it.

With `docker run`, on a network the Rocket.Chat container is attached to:

```sh
img=ghcr.io/sokolcloud/rustket-push-gateway:<version>
mounts="-v $PWD/push-gateway/config.toml:/etc/rustket-push-gateway/config.toml:ro
  -v $PWD/push-gateway/path_secret:/run/secrets/path_secret:ro
  -v $PWD/push-gateway/fcm.json:/run/secrets/fcm.json:ro"
docker run --rm $mounts "$img" --check /etc/rustket-push-gateway/config.toml   # prints ok
docker run --rm -i $mounts "$img" --probe /etc/rustket-push-gateway/config.toml < token.txt
docker run -d --name push-gateway --restart always --stop-timeout 20 --ulimit nofile=4096 \
  --read-only --cap-drop ALL --security-opt no-new-privileges \
  --network <the push network> $mounts "$img"
```

**Health check.** The image has no shell and no HTTP client, so a Docker
`HEALTHCHECK` inside it is not possible. `restart: always` brings the gateway back
when it exits; to watch it, ask `GET /healthz` (answer `ok`) from a container on
the same network, for example from the Rocket.Chat container:
`node -e "fetch('http://push-gateway:8787/healthz').then(r=>process.exit(r.ok?0:1),()=>process.exit(1))"`.
`/healthz` needs no path secret and is subject to `allow_from` like any request.

### Checking a downloaded archive

```sh
sha256sum --check --ignore-missing SHA256SUMS
tar -xzf rustket-push-gateway-<version>-linux-x86_64.tar.gz
```

`SHA256SUMS` comes from the same release: it shows that a download is complete
and unchanged, not who made the release. The image's digest in the release notes
is the one to pin in a deployment.

## Roll-out

1. Relay only (no `[fcm]` table): point the server at the gateway. The official
   apps' pushes must keep arriving exactly as before.
2. Before adding the key, check it belongs to the app's Firebase project:
   - `project_id` in the key file equals `project_id` in the app's
     `google-services.json`;
   - copy the push token of a phone with Rustket installed into a file and run
     `--probe` with the configuration that has the `[fcm]` table: it must say
     `ours`. `not ours (SENDER_ID_MISMATCH)`
     means another project's key: stop here, since such a gateway would relay
     Rustket's tokens as foreign ones.
3. Add the `[fcm]` table and restart the gateway. A test push to a Rustket phone
   logs `route="probe+fcm"` at `debug`, one to an official Android app
   `route="probe+relay"`; both phones show the push. The counts line, which comes
   with the first token classified an hour or more after the start, shows `ours`
   above 0.

After switching `Push_enable` back on, wait a few seconds before a test push: on
Rocket.Chat 8.9.1 a push sent right after it (seen at 5 ms) never reached the
gateway, since the server had not yet set up its sender again.

Rustket on the iPhone: **update the gateway first, then add the table `[apns]`**, then
`--check`, `--check-apple` and, only when both are right, a restart
([push-setup.md](push-setup.md#step-5-add-the-apple-key-for-rustket-on-the-iphone)).
The key of the app of Rustket's releases is only for servers that its publisher runs:
on every other server its iPhones get no pushes yet.

## Roll-back

Set `Push_gateway` back to `https://gateway.rocket.chat`, then switch
`Push_enable` off and on (or restart Rocket.Chat), and wait a few seconds before
testing (see Roll-out). The official apps get their
pushes from Rocket.Chat's gateway again; Rustket phones get none until the
gateway is back.

## Failure behaviour

A push for an incoming call is never retried, whatever the last column says.

| Situation | Answer | The server |
|---|---|---|
| Upstream unreachable, connect timeout, not HTTP, a status it cannot use | 502 | retries |
| Upstream or Firebase not done within the request's 15 s | 503 | retries |
| Firebase or the token endpoint failing for a token known ours | 503 | retries |
| Probe failed or not answered within 7 s, and the upstream answered 406, 401 or 422 | 503 | retries; the token is not deleted |
| Upstream 401 (workspace not registered), another 4xx or 5xx | passed on, a `warn` line a minute (406 and 422: none) | 401 and 422 not retried, 406 deletes the token, the others retried |
| Upstream silent 10 times in a row | 503 at once for relays but an incoming call; one trial at a time, 10 s after the last one failed (about 25 s apart when it hangs) | retries, five times in about half an hour; then the push is lost |
| Google silent 10 times in a row | 503 at once for tokens known ours; unknown ones relayed as unsure; trials and incoming calls as above | retries, five times in about half an hour; then the push is lost |
| Apple refuses the key or the topic | 503, Apple not asked for 60 s | retries, five times in about half an hour |
| Apple does not know the device token in this environment | 422 | does not retry; the token is not deleted |
| Apple says the device token is no longer valid (410 with a known reason) | 406 | deletes the token |
| Apple silent, busy or failing | 503; 10 times in a row without an answer: as for Google | retries |
| A push of Rustket's iPhone app without a key for it, or while `topic` names another app | 422 | does not retry; the token is not deleted |
| The clock wrong by an hour | 503 for Apple's pushes until it is right | retries |
| Too many requests at once | 503 | retries |
| Stopping: a new request, or one still in work after 18 s | 503 | retries |
| Bad body | 422 | does not retry |
| Foreign workspace | 401 | does not retry |
| Gateway down, restarting, or the port refused | no answer | does not retry: the push is lost |

## Not built yet

- Pushes for iPhones on servers that the publisher of Rustket does not run.
- Calls that ring like a phone call on the iPhone (`voip` tokens).
- Signed packages and a package repository; packages for Alpine and Arch Linux
  (the static archive runs there).
- Persistence of the token cache.
- Metrics.

# Push notifications for Rustket and the official apps on one server

A Rocket.Chat server sends every push notification to one gateway. Rocket.Chat's
own gateway (`https://gateway.rocket.chat`) delivers only to the official store
apps. This guide puts Rustket's gateway, `rustket-push-gateway`, between the
server and Rocket.Chat's gateway, so that both kinds of apps get their pushes
from the same server:

```
                                   ┌─ a token of Rustket for Android ──► Firebase (FCM) ──► Rustket
Rocket.Chat ──► rustket-push-gateway ─ a token of Rustket for the iPhone ──► Apple (APNs) ──► Rustket
   server                          └─ everything else, unchanged ──► gateway.rocket.chat ──► official apps
                                      (official Android and iOS apps)
```

The server needs one changed setting (`Push_gateway`). On the phones nothing is
set up: the official apps keep working as before, Rustket registers its own token
when it is next opened.

This is the step-by-step guide. The reference of every key, bound, log line and
answer is [push-gateway.md](push-gateway.md).

If the official apps already get pushes on your server and you only want to add
Rustket, [the short way](#the-short-way) is all you need: one pasted block and
one setting.

Verified with Rocket.Chat 8.9.1 and Rustket for Android 0.5.2 (build 2), the
first build that receives pushes.

**Rustket on the iPhone**: the gateway can send to it from version 0.2.0 on, with a
key from Apple (Step 5). Apple's key for the Rustket app of this project's releases
is used only on servers that the publisher of Rustket runs. **On every other server,
iPhones with Rustket get no pushes through this gateway yet.** The official app on an
iPhone is not affected: its pushes go to Rocket.Chat's gateway as before.

## The short way

For the administrator of a Rocket.Chat server on which the official mobile apps
receive push notifications today, and whose users now also want them in Rustket
for Android. It is one sitting of about ten minutes: one small service beside
the server and one changed server setting. Rocket.Chat is not restarted, nothing
is installed or changed on anybody's phone, and the way back is that one setting.

The official apps keep getting their pushes from Rocket.Chat's own gateway, as
today: the new service passes them on unchanged, with the server's own
credential.

**You need one file** from whoever publishes the Rustket build your users
install: the Firebase service-account key, called `fcm.json` below. It is a
secret (it can send notifications to every installation of that build): have it
handed over the way you would hand over a password, and keep it out of chats,
tickets and repositories. For the app of this project's releases its
`project_id` line says `rustket-push`.

Copy the file to the host as `~/fcm.json`, then follow A or B, by how
Rocket.Chat runs. Each block is meant to be pasted whole into a shell of a user
who may use `sudo` (as root, leave `sudo` out). `v` is the gateway's version: the
newest "Rustket push gateway" on the
[releases page](https://github.com/sokolcloud/rustket/releases).

### A. Rocket.Chat runs on the host itself

A snap, packages or a tarball: the gateway is a package with a systemd service
and listens on the loopback address only.

Install it. Debian and Ubuntu:

```sh
v=0.2.0
url=https://github.com/sokolcloud/rustket/releases/download/push-gateway-v$v
pkg=rustket-push-gateway_$v-1_$(dpkg --print-architecture).deb
curl -fsSL -O "$url/$pkg" -O "$url/SHA256SUMS"
sha256sum --check --ignore-missing SHA256SUMS && sudo apt install "./$pkg"
```

RHEL, AlmaLinux, Rocky Linux and Fedora:

```sh
v=0.2.0
url=https://github.com/sokolcloud/rustket/releases/download/push-gateway-v$v
pkg=rustket-push-gateway-$v-1.$(uname -m).rpm
curl -fsSL -O "$url/$pkg" -O "$url/SHA256SUMS"
sha256sum --check --ignore-missing SHA256SUMS && sudo dnf install "./$pkg"
```

Then, on either:

```sh
d=/etc/rustket-push-gateway
sudo install -m 0640 -g rustket-push-gateway ~/fcm.json $d/fcm.json
openssl rand -hex 24 | sudo tee $d/path_secret >/dev/null
sudo tee $d/config.toml >/dev/null <<'EOF'
listen = "127.0.0.1:8787"
allow_from = ["127.0.0.1"]
path_secret_file = "/etc/rustket-push-gateway/path_secret"

[fcm]
service_account = "/etc/rustket-push-gateway/fcm.json"
EOF
sudo chown root:rustket-push-gateway $d/path_secret $d/config.toml
sudo chmod 0640 $d/path_secret $d/config.toml

sudo -u rustket-push-gateway rustket-push-gateway --check $d/config.toml &&
  sudo systemctl enable --now rustket-push-gateway &&
  sleep 2 &&
  curl -fsS http://127.0.0.1:8787/healthz && echo &&
  echo "Push_gateway = http://127.0.0.1:8787/k/$(sudo cat $d/path_secret)"
sudo journalctl -u rustket-push-gateway -n 5 --no-pager -o cat
```

It prints `ok` twice (the configuration is valid, the service answers), then the
line for the server's setting, then the service's first log lines, among them
`Firebase configured project_id=…` with the project of your key. If a line is
missing, stop: nothing on the server has changed yet.

`allow_from` names who may connect: here this host only, on another layout the
Rocket.Chat server's address. Behind a proxy on the same host (nginx, for TLS)
every request comes from `127.0.0.1`, whoever sent it, so there the proxy itself
has to admit only the Rocket.Chat server.

### B. Rocket.Chat runs in Docker

The gateway is a container on a network the Rocket.Chat container is already
on, in a Compose project of its own: your server's Compose file is not touched
and no port is published. Run this in the directory where you keep such things;
it makes the directory `rustket-push-gateway` there.

```sh
v=0.2.0
rc=rocketchat     # the name of the Rocket.Chat container, as `docker ps` shows it
net=$(docker inspect "$rc" --format '{{range $name, $cfg := .NetworkSettings.Networks}}{{println $name}}{{end}}' | head -n 1)
echo "network: $net"

mkdir rustket-push-gateway && cd rustket-push-gateway
cp ~/fcm.json fcm.json
openssl rand -hex 24 > path_secret
cat > config.toml <<'EOF'
listen = "0.0.0.0:8787"
path_secret_file = "/run/secrets/path_secret"

[fcm]
service_account = "/run/secrets/fcm.json"
EOF
cat > docker-compose.yml <<EOF
services:
  rustket-push-gateway:
    image: ghcr.io/sokolcloud/rustket-push-gateway:$v
    restart: always
    stop_grace_period: 20s
    ulimits:
      nofile: 4096
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
    networks: [rocketchat]
    volumes:
      - ./config.toml:/etc/rustket-push-gateway/config.toml:ro
      - ./path_secret:/run/secrets/path_secret:ro
      - ./fcm.json:/run/secrets/fcm.json:ro
networks:
  rocketchat:
    external: true
    name: $net
EOF
sudo chown root:65532 config.toml path_secret fcm.json
sudo chmod 0640 config.toml path_secret fcm.json

docker compose run --rm rustket-push-gateway --check /etc/rustket-push-gateway/config.toml &&
  docker compose up -d &&
  sleep 2 &&
  docker exec "$rc" node -e "fetch('http://rustket-push-gateway:8787/healthz').then(r => r.text()).then(console.log)" &&
  echo "Push_gateway = http://rustket-push-gateway:8787/k/$(sudo cat path_secret)"
docker compose logs --tail 5
```

Between Compose's own lines it prints `ok` twice (the configuration is valid,
the Rocket.Chat container reaches the gateway by its name), then the line for
the server's setting, then the gateway's first log lines, among them
`Firebase configured project_id=…` with the project of your key. The warning that the listen address is not
loopback belongs to this layout. If a line is missing, stop: nothing on the
server has changed yet.

- The files belong to group 65532, the user the container runs as, and nobody
  else reads them.
- A Rocket.Chat container on several networks: any of them will do; set `net`
  yourself to choose. If the only one is Docker's default `bridge` (a container
  started without a network of its own), names do not resolve on it: put both
  containers on a network you create, and keep the Rocket.Chat container on it
  whenever you recreate it.
- Every container on that network can reach the gateway's port; the secret in
  its address still has to be known. A network for the two containers alone is
  the stricter layout
  ([push-gateway.md](push-gateway.md#running-it-beside-a-rocketchat-server)); it
  needs a change in your server's Compose file.
- A `docker compose down` of the server's own project cannot remove that network
  while the gateway is on it and says that it is still in use; the server's
  containers are removed and come back with `up` as usual, and reach the
  gateway again.

### One setting on the server

In Rocket.Chat as an administrator, under Administration, Settings, Push:

1. **Gateway** (`Push_gateway`): replace `https://gateway.rocket.chat` with the
   address the block printed after `Push_gateway = `, with no slash at its end.
   **Enable Gateway** stays on. Save.
2. **Enable** (`Push_enable`): switch it off, save, switch it on, save. The
   server reads the gateway's address only at that moment (a restart of
   Rocket.Chat does the same).

Wait ten seconds before the test. The address holds the secret: it belongs in
this setting and nowhere else.

### Test: two messages

1. To a colleague whose **official** app is in the background: the push arrives
   as before.
2. To a colleague with **Rustket for Android** 0.5.2 (build 2) or later, who has
   opened Rustket once after your change (it registers its token with the
   server then) and left it at least half a minute ago: the push arrives. Sent
   sooner, it comes two minutes late: Rocket.Chat holds a push while it still
   counts the receiver as online.

Both arrived: done. Delete your copy of the key (`rm ~/fcm.json`).

If one did not, go back first (below), then see
[When something does not work](#when-something-does-not-work); Step 3 shows how
to make the gateway log one line per push.

### The way back

Put `https://gateway.rocket.chat` back into **Gateway**, save, and switch
**Enable** off and on again. The server is where it was before; the official
apps get their pushes directly again. The gateway can then be stopped:
`sudo systemctl disable --now rustket-push-gateway`, or `docker compose down` in
its directory.

### What you now run

- **It has to stay up.** While the gateway is down, pushes are lost for every
  app, the official ones included: Rocket.Chat does not try a refused connection
  again. The service restarts within a second, forever, and so does the
  container (`restart: always`); `GET /healthz` answers `ok` for your
  monitoring.
- **Updates**: install the newer package, or raise the version in
  `docker-compose.yml` and run `docker compose up -d`, at a quiet moment: a push
  sent between the end of the old gateway and the start of the new one is lost
  ([Updating](#updating)).
- **What it sees**: every notification as the server sends it, by default with
  the message text and the names. It writes nothing to disk and none of it to
  its log. [What to know before you rely on it](#what-to-know-before-you-rely-on-it)
  has the rest.

The steps below are the same set-up one change at a time (the official apps
through the gateway first, the key for Rustket a day later if you like), with
the reason for each step.

## What you need

- Administrator access to the Rocket.Chat server, and a server where **the
  official apps already receive pushes**. That means the workspace is registered
  with Rocket.Chat Cloud (the Workspace page of Administration says so) and its
  settings `Push_enable` and `Push_enable_gateway` are on. If the official apps
  get no pushes today, fix that first: the gateway relays their pushes with the
  workspace's own credential and cannot replace it.
- A Linux host for the gateway that the Rocket.Chat server reaches over a
  private path (the same host, the same Docker network, or a private network),
  and that reaches `gateway.rocket.chat`, `oauth2.googleapis.com` and
  `fcm.googleapis.com` on port 443; with an Apple key also `api.push.apple.com` and
  `api.sandbox.push.apple.com`, on port 443 as well. Nothing connects to the gateway
  from the internet, and it stores nothing on disk.
- For Rustket's pushes: the service-account key of the Firebase project the
  Rustket Android build belongs to (see [Which Firebase key](#which-firebase-key)).
  Without it the gateway still works and only relays.
- For Rustket on the iPhone, and only on a server that the publisher of the app runs:
  Apple's key for push notifications (see
  [Step 5](#step-5-add-the-apple-key-for-rustket-on-the-iphone)).
- **A right clock** on the gateway's host and on the Rocket.Chat server
  (`timedatectl` says "System clock synchronized: yes"). Apple refuses a gateway whose
  clock is wrong by an hour, and a server whose clock is a minute behind rings on no
  iPhone.
- A moment in which a lost push does not hurt: the server rereads its push
  settings when `Push_enable` is switched off and on, and a push sent while the
  gateway is down is lost (Rocket.Chat does not retry a refused connection).

Do the steps in this order. After step 3 the official apps work through the
gateway and nothing else has changed; Rustket's pushes come with step 4 (Android) and
step 5 (iPhone).

## Step 0. Note where you start

In Administration, Settings, Push (or with `GET /api/v1/settings/<id>`), write
down the current values of `Push_gateway` (normally `https://gateway.rocket.chat`),
`Push_enable` and `Push_enable_gateway`. Send yourself a message from another
account while the official app is in the background and see that its push
arrives: that is the behaviour to get back to if anything goes wrong
([Roll-back](#roll-back)).

## Step 1. Install the gateway

Every release is on the repository's
[releases page](https://github.com/sokolcloud/rustket/releases) under the name
"Rustket push gateway `<version>`" (tag `push-gateway-v<version>`). The packages
and archives hold the same static binary; it needs no library, only the
system's CA certificates. Check a download with
`sha256sum --check --ignore-missing SHA256SUMS`.

Pick by how Rocket.Chat runs:

| Rocket.Chat runs | Use |
|---|---|
| in Docker or Compose | the container image, on a network shared with the Rocket.Chat container |
| on the host (snap, packages, a tarball) on Debian or Ubuntu | the `.deb` |
| on the host on RHEL, AlmaLinux, Rocky Linux, Fedora | the `.rpm` |
| anything else with systemd | the static archive and its unit file |

### Debian and Ubuntu

```sh
sudo apt install ./rustket-push-gateway_<version>-1_amd64.deb     # or _arm64.deb
```

### RHEL, AlmaLinux, Rocky Linux, Fedora

```sh
sudo dnf install ./rustket-push-gateway-<version>-1.x86_64.rpm    # or .aarch64.rpm
```

Both packages install `/usr/bin/rustket-push-gateway`, the systemd unit
`rustket-push-gateway.service`, the system user `rustket-push-gateway` and the
directory `/etc/rustket-push-gateway` (mode 0750, group of that user) with no
file in it. They start nothing: the service runs only once its configuration
exists. An example configuration is
`/usr/share/doc/rustket-push-gateway/config.example.toml`.

### Docker and Compose

The image is `ghcr.io/sokolcloud/rustket-push-gateway:<version>` (linux/amd64 and
linux/arm64, public; the release notes name its digest). It runs as user 65532,
has no shell and takes its configuration from three mounted files. The Compose
service, the `docker run` lines and the file permissions are in
[push-gateway.md, Running it beside a Rocket.Chat server](push-gateway.md#running-it-beside-a-rocketchat-server).
In the steps below, replace the service commands by `docker compose up -d
push-gateway` and `docker compose logs push-gateway`, and the configuration's
paths by the mounted ones (`/run/secrets/…`).

### Any other Linux

```sh
tar -xzf rustket-push-gateway-<version>-linux-x86_64.tar.gz       # or -aarch64
cd rustket-push-gateway-<version>-linux-x86_64
sudo install -m 0755 rustket-push-gateway /usr/bin/
sudo useradd --system --user-group --no-create-home --shell /usr/sbin/nologin rustket-push-gateway
sudo install -d -m 0750 -g rustket-push-gateway /etc/rustket-push-gateway
sudo install -m 0644 rustket-push-gateway.service /etc/systemd/system/
sudo systemctl daemon-reload
```

Without systemd, run `rustket-push-gateway /etc/rustket-push-gateway/config.toml`
under a supervisor that restarts it at once.

## Step 2. Configure it, relay only

Make the secret that becomes part of the gateway's address, and the
configuration (the service's group must be able to read both, nobody else):

```sh
d=/etc/rustket-push-gateway
openssl rand -hex 24 | sudo tee $d/path_secret >/dev/null
sudo tee $d/config.toml >/dev/null <<'EOF'
listen = "127.0.0.1:8787"
allow_from = ["127.0.0.1"]
path_secret_file = "/etc/rustket-push-gateway/path_secret"
EOF
sudo chown root:rustket-push-gateway $d/path_secret $d/config.toml
sudo chmod 0640 $d/path_secret $d/config.toml
```

(The directory is closed to everybody but root and the service's group, so the
commands name the files by their whole path instead of changing into it.)

`listen` is the address the Rocket.Chat server will connect to: `127.0.0.1` when
both run on one host. If the server is on another machine, use the gateway
host's private address, set `allow_from = ["<the server's address>"]` and close
the port to everything else with a firewall: the gateway is not a public
service, and the secret in its address travels in clear on that path. Behind a
proxy on the gateway's host all requests come from `127.0.0.1`: the proxy has to
do the limiting then.

Check and start:

```sh
sudo -u rustket-push-gateway rustket-push-gateway --check /etc/rustket-push-gateway/config.toml   # prints ok
sudo systemctl enable --now rustket-push-gateway
curl http://127.0.0.1:8787/healthz                                                               # prints ok
sudo journalctl -u rustket-push-gateway -n 20
```

The log says `Firebase not configured: relay only` and `listening`. A warning
about a listen address that is not loopback is expected when the server is on
another machine.

## Step 3. Point the Rocket.Chat server at the gateway

1. Set `Push_gateway` (Administration, Settings, Push, "Gateway") to

   ```
   http://127.0.0.1:8787/k/<the content of path_secret>
   ```

   with the address of `listen`, **without a trailing slash**: Rocket.Chat
   appends `/push/…` as it is, and `//push` is a 404 for every push. Only the
   first line of the setting is used. Leave `Push_enable_gateway` on.
2. Switch `Push_enable` off, save, switch it on, save (or restart Rocket.Chat).
   The server reads the gateway's address only then.
3. Wait some seconds, then test with the official app in the background: a
   message from another account, or Administration, Settings, Push, "Send a
   test push to my user". The push arrives as before.

To see what the gateway did, raise its log level for the test:

```sh
sudo systemctl edit rustket-push-gateway      # add the two lines below, save
#   [Service]
#   Environment=RUSTKET_PUSH_GATEWAY_LOG=debug
sudo systemctl restart rustket-push-gateway
sudo journalctl -u rustket-push-gateway -f
```

Each push is one line: `push service="gcm" route="relay" … status=200`
(`service="apn"` for an iPhone). The line carries the first 8 hex digits of the
token's hash, never the token, the text or the address with its secret.

Stop here for a day if you like: this state is safe to keep. The official apps
work, and nothing of Rustket is involved yet.

## Step 4. Add the Firebase key for Rustket

### Which Firebase key

Google delivers a push only when it is sent with the key of the Firebase project
the app build was made for. So the key decides which Rustket builds the gateway
can reach:

- **The Rustket Android app from this project's releases** (GitHub, Google Play)
  belongs to the Rustket project's own Firebase project. Its service-account key
  is not public and never will be: whoever holds it can send notifications to
  every installation of that build. The servers of the people who publish Rustket
  get it from them directly.
- **Your own build of Rustket.** Create a Firebase project, add an Android app
  with the package name of your build, build the app with the project's four
  values (`RUSTKET_FCM_APP_ID`, `RUSTKET_FCM_API_KEY`, `RUSTKET_FCM_PROJECT_ID`,
  `RUSTKET_FCM_SENDER_ID`; [mobile.md](mobile.md), Push notifications, Android)
  and use a service-account key of that project. A role that may send messages
  is enough (Firebase Cloud Messaging API Admin); the gateway uses only the
  scope `firebase.messaging`.

The key is Google's service-account JSON file (`client_email`, `private_key`,
`private_key_id`, `project_id`). Treat it like a password.

### Install and check the key

```sh
sudo install -m 0640 -g rustket-push-gateway <the key file>.json /etc/rustket-push-gateway/fcm.json
sudo tee -a /etc/rustket-push-gateway/config.toml >/dev/null <<'EOF'

[fcm]
service_account = "/etc/rustket-push-gateway/fcm.json"
EOF
sudo -u rustket-push-gateway rustket-push-gateway --check /etc/rustket-push-gateway/config.toml
```

Before the restart, make sure the key and the app belong together. A key of
another project fails silently: the gateway would take every Rustket token for
a foreign one and relay it.

- `project_id` in the key file equals the project id of the app's build
  (`RUSTKET_FCM_PROJECT_ID`, or `project_id` in its `google-services.json`).
- Better, with a real token of a phone that has Rustket installed and signed in
  (an administrator finds it in the database collection `_raix_push_app_tokens`,
  field `token.gcm`): put it in a file and run

  ```sh
  sudo -u rustket-push-gateway rustket-push-gateway --probe /etc/rustket-push-gateway/config.toml < token.txt
  ```

  `ours` is right. `not ours (SENDER_ID_MISMATCH)` means the key of another
  project: stop and get the right key. The token is read from standard input
  only and is never printed.

Then:

```sh
sudo systemctl restart rustket-push-gateway
```

The log now says `Firebase configured` with the project's id, and a moment later
`access token fetched`: Google accepts the key. `access token refresh failed`
instead says that it does not, or that Google cannot be reached
([When something does not work](#when-something-does-not-work)). Gateways up to 0.1.1
fetch the token only with the first push and write no line for a success.

By default the title and the text of a notification pass through Google on the
way to the phone, as they do for the official apps. With `content = "id-only"`
in the `[fcm]` table Google sees only the server's address and the message id,
and the app fetches the text from the server itself.

## Step 5. Add the Apple key for Rustket on the iPhone

**Update first, then add the table.** A gateway older than 0.2.0 does not start with a
table `[apns]` in its configuration, and a gateway that does not start loses the pushes
of every app.

### Who can use this

Apple accepts pushes for an app only from the holder of a key of that app's developer
account. So:

- **The Rustket app of this project's releases**: the key stays on the servers that the
  publisher of Rustket runs. It is not given to other administrators. If you run
  another server, leave this step out: iPhones with Rustket get no pushes from your
  server yet. The gateway answers such a push itself, does not pass it to anybody and
  deletes no token.
- **Your own build of Rustket**: a build with a bundle id of your own, from your own
  Apple developer account. Make a key in that account and set `topic` to your bundle
  id.

### What passes Apple

As with Google, the notification's title, the sender's name and the text pass through
Apple's servers in a form that Apple can read. The names and ids of the room and of the
sender go along, since the app needs them to open the right room. The text of an
encrypted room is not among it: the notification then says "Encrypted message".

With `content = "id-only"` in the table `[apns]` Apple gets no title, no sender and no
text, only the server's address, the ids of the message, its room and the user, the
number of unread messages and the time at which the server made the push. The phone then
shows "New message". The setting is separate from the one in `[fcm]`.

### The key

In Apple's developer account, under Certificates, Identifiers & Profiles:

1. **Identifiers**: the App ID of the app has the capability Push Notifications.
2. **Keys**: a key with the Apple Push Notifications service (APNs). Its environment is
   Production, or Sandbox & Production; it may be limited to this app. Apple lets you
   download the `.p8` file **once**.
3. Write down the key's id and the team's id, 10 letters and digits each. Apple's name
   for the file, `AuthKey_<key id>.p8`, holds the key's id: rename the file, below it is
   `apns-production.p8`.

Production is for the App Store and TestFlight. Sandbox is only for builds that a
developer runs from Xcode: without such builds, leave the table `[apns.sandbox]` out.
A key made for both environments may stand in both tables, as the same file.

Treat the file like a password. Whoever has it, with the two ids, can send
notifications to every installation of the app. It belongs on the gateway's host and in
your safe place for keys, not in a chat, a ticket or a repository.

### With the package's service

First see whether this gateway knows the table:

```sh
rustket-push-gateway --help 2>&1 | grep -c check-apple
```

**If this prints 0, stop here and update the gateway first.** If it prints 1, put the key
in its place (`~/apns-production.p8` is the file from Apple) and append the table. Do this
once: a second table `[apns]` is an error, and later changes are made in the editor.

```sh
sudo install -m 0640 -g rustket-push-gateway ~/apns-production.p8 /etc/rustket-push-gateway/apns-production.p8
sudo tee -a /etc/rustket-push-gateway/config.toml >/dev/null <<'EOF'

[apns]
team_id = "XXXXXXXXXX"
# topic = "org.example.app"      # only for a build of your own
# content = "id-only"            # Apple sees no title, no sender and no text

[apns.production]
key_file = "/etc/rustket-push-gateway/apns-production.p8"
key_id = "XXXXXXXXXX"
EOF
```

Put the two ids in:

```sh
sudoedit /etc/rustket-push-gateway/config.toml
```

Then check, and restart only if both checks are right. The `&&` see to that:

```sh
sudo -u rustket-push-gateway rustket-push-gateway --check /etc/rustket-push-gateway/config.toml &&
sudo -u rustket-push-gateway rustket-push-gateway --check-apple /etc/rustket-push-gateway/config.toml &&
sudo systemctl restart rustket-push-gateway
```

**If a check fails, do not restart.** The running gateway goes on with its old
configuration, and all other pushes with it. Correct the table and run the last block
again, or take the table out: with a wrong table the gateway does not start, not even
after a reboot.

### With Docker

In the directory with the gateway's `docker-compose.yml`:

1. Raise the version in the `image:` line to 0.2.0 or later and run
   `docker compose up -d`. The log must say `listening` before you go on.
2. Put the file from Apple beside `config.toml` as `apns-production.p8`.
3. Add the same table to `config.toml`, with the file's place in the container:

   ```toml
   [apns]
   team_id = "XXXXXXXXXX"

   [apns.production]
   key_file = "/run/secrets/apns-production.p8"
   key_id = "XXXXXXXXXX"
   ```

4. Add a line under `volumes:` in `docker-compose.yml`:

   ```yaml
         - ./apns-production.p8:/run/secrets/apns-production.p8:ro
   ```

5. Then:

   ```sh
   sudo chown root:65532 apns-production.p8
   sudo chmod 0640 apns-production.p8
   docker compose run --rm rustket-push-gateway --check /etc/rustket-push-gateway/config.toml &&
   docker compose run --rm rustket-push-gateway --check-apple /etc/rustket-push-gateway/config.toml &&
   docker compose up -d
   ```

   The `&&` see to it that the container is made anew only if both checks are right. **If
   a check fails, do not run `up -d` and do not restart the container**: the running
   gateway goes on with its old configuration. Correct the table or take it out.

   `up -d` and not `restart`: a restart alone does not add the new file to the
   container.

(In the layout of push-gateway.md the service is called `push-gateway`.)

### What the two checks say

`--check` prints `ok` and then the app and the environments:
`Apple: io.github.sokolcloud.rustket (production)`. Compare the app's name letter by
letter: with a mistyped `topic` no iPhone gets a push. For a build of your own a mistyped
`topic` does more harm: the gateway takes the app for a foreign one and passes its pushes,
title and text included, to Rocket.Chat's gateway, whose answer can make the server delete
the phones' tokens. So send one test push to one phone before real use.

`--check-apple` sends one request to Apple for each environment, with an invented
device token and the word "test". No phone gets it. It says one of these:

| It prints | What it means |
|---|---|
| `Apple takes the key (production)` | Done. The key, the ids, the clock, the firewall and the certificates are right. |
| `Apple refuses the key (production): InvalidProviderToken: …` | The key file, `key_id` and `team_id` do not belong together, or the key was revoked. |
| `Apple refuses the key (production): ExpiredProviderToken: …` | The clock of the gateway's host is wrong. |
| `Apple refuses the key (production): BadEnvironmentKeyIdInToken: …` | The key was made for the other environment. |
| `Apple takes the key, but not for this app: …` | Push Notifications is not switched on for the App ID, the key is limited to other apps, or `topic` is wrong. |
| `could not find out (production): …` | No usable answer from Apple: check outbound port 443 to the two hosts above. |

It ends with exit status 0 when Apple takes every key, 1 when it refuses one and 2 when
it could not find out.

The log of the running gateway says `Apple configured topic=… environments=…` at its
start. Delete your copy of the key when all works (`rm ~/apns-production.p8`).

## Step 6. On the phones

- **Rustket for Android**: version 0.5.2 (build 2) or later, from a build with
  push. Sign in, allow notifications when the system asks, and keep
  "Notifications" on in the app's settings. The app registers its token with the
  server by itself; nothing is entered by hand. After the change of the gateway
  every person opens Rustket once: while `Push_gateway` holds Rocket.Chat's own
  address the app registers no token. Google Play services must be on the device.
- **Rustket for the iPhone**: a version that can receive pushes, on a server with the
  Apple key (Step 5). Sign in and allow notifications when the system asks. As on
  Android, every person opens Rustket once after the change of the gateway.
- **Official apps**: nothing changes.

Test with the debug log level on: a message to a Rustket user whose app is in
the background logs `route="probe+fcm"` the first time and `route="fcm"` after
that; a message to an official Android app logs `route="probe+relay"`, then
`route="relay"`. For an iPhone it is `service="apn"`, with `route="apns"` for Rustket
(`apns-sandbox` for a development build, `apns-refused` without a key) and
`route="relay"` for the official app. Each phone
shows its push. Remove the debug level again afterwards (`systemctl edit`, delete
the lines, restart).

## When something does not work

The rows about texts that begin with `rustket push gateway:`, about "no answer
several times in a row", about "every connection is taken" and about the access
token at the start describe gateways after 0.1.1, the rows about Apple gateways
from 0.2.0 on.

| What you see | Why, and what to do |
|---|---|
| No push for anybody after step 3, nothing in the gateway's log | The server does not reach the gateway. `Push_enable` was not switched off and on; the address or port in `Push_gateway` is wrong; a firewall or `allow_from` refuses the server (a `warn` line counts refused peers). The Rocket.Chat log shows the failed request, with the gateway's whole address in it. |
| No push for anybody; Rocket.Chat logs "Error sending push to gateway" with `rustket push gateway: unknown address`, the gateway warns about "a request to an unknown address (404)" | A trailing slash in `Push_gateway`, or a wrong secret. Gateways up to 0.1.1 log nothing and Rocket.Chat's line is empty (`err: ""`): Rocket.Chat writes only the text of an answer, never its status. |
| The gateway warns "every connection is taken: closing the oldest without a valid request" | Something other than the Rocket.Chat server opens connections by the hundred or thousand; `peer=` is one of them. Pushes still pass. Close the port to that address: firewall, `allow_from`. If it is your own proxy's address, leave `allow_from` as it is (without the proxy no push arrives) and let the proxy admit only the Rocket.Chat server. |
| The gateway warns `accept failed kind=TooManyOpenFiles` | It ran out of open files, and pushes can be late or fail. Raise its limit to 4096: `ulimits` with `nofile: 4096` in the Compose file, as in layout B, or `LimitNOFILE=4096` in a unit of your own (the packages' unit has it). |
| Rocket.Chat logs another text that begins with `rustket push gateway:` | The gateway's own refusal, with its reason. "Error sending push to gateway" is tried again after 1, 2, 4, 8 and 16 minutes; only the push for an incoming call never is. |
| The gateway warns `access token refresh failed kind=Status(400)`, at its start or later | Google refuses the key: it was revoked or deleted, or the clock of the gateway's host is wrong by minutes. Check the clock (`timedatectl`), then get a new key. With `kind=Network` or `kind=Timeout` the host does not reach `oauth2.googleapis.com`: check outbound HTTPS. |
| The gateway warns "no answer several times in a row" | Rocket.Chat's gateway or Google (`peer=`) is silent or cannot be reached. The gateway asks it only now and then until it answers (every 10 s, or about every 25 s when it hangs) and answers the pushes for it 503 meanwhile, so that the other kind of push goes on. The server tries such a push again after 1, 2, 4, 8 and 16 minutes: **in an outage of Rocket.Chat's gateway longer than about half an hour, pushes for the official apps are lost**, they do not come late; the same holds for Rustket's pushes when Google is the silent one. The push for an incoming call is still passed on at once, since the server sends it only once; it is lost if the peer does not take it. |
| Official apps get nothing, the gateway warns about an upstream 401 | Rocket.Chat's gateway does not accept the workspace: it is not registered with Rocket.Chat Cloud, or the registration is broken. The same would happen without Rustket's gateway. |
| Official apps get nothing, upstream 5xx or 502 in the log | Rocket.Chat's gateway is failing or cannot be reached from the gateway's host (DNS, outbound HTTPS, a proxy that is required: the gateway ignores proxy variables on purpose). The server retries these after 1, 2, 4, 8 and 16 minutes. |
| A Rustket phone gets nothing, its pushes log `route="probe+relay"` | The key is of another Firebase project, or the app is a build for another project. Run `--probe` with that phone's token. The hourly `info` line "ours=0" says the same. |
| A Rustket phone gets nothing, no line at all for it | The server has no token for that user: notifications are off in the app or in the system's settings, the build has no push, or the user is signed out. Or Rustket was not opened since the gateway was changed: it registers no token while `Push_gateway` holds Rocket.Chat's own address, and asks again only when it comes back to the foreground. Open it once; if it was open during the change, leave it and open it again. The same holds for a server that sends without a gateway but still has Rocket.Chat's address in `Push_gateway`: it gets no token until that setting is changed. The server also sends no push to a user who is reading that room. |
| A push comes two minutes late | Rocket.Chat holds a push for 120 s while the receiver counts as online, and a phone that has just left the app still counts as online for up to half a minute. A message sent later than that arrives in seconds. |
| `route="probe+relay-unsure"` | Google could not be asked in time about a token the gateway did not know yet (slow, down, a revoked key). The push was relayed as a precaution; had Rocket.Chat's gateway refused the token, the answer became 503 and the server tries again: nothing is deleted or given up on a guess. Repeated lines: check outbound HTTPS to Google and the key. |
| Rustket on an iPhone gets nothing; the gateway warns "a push for Rustket on the iPhone, and no Apple key for it", Rocket.Chat logs `rustket push gateway: no Apple key for this app …` | There is no table `[apns]`, or none for this kind of build (`[apns.sandbox]` is for development builds only). On a server that the publisher of Rustket does not run this is expected: see [Who can use this](#who-can-use-this). The token stays. |
| The same, with "[apns] topic names another app" | `topic` is not the bundle id of the app on the phone. Leave the line out for the app of this project's releases. |
| "Apple refuses every push", with `reason="InvalidProviderToken"` | The key file, `key_id` and `team_id` do not belong together, or the key was revoked. Run `--check-apple`. The gateway asks Apple again once a minute; the server repeats each push for about half an hour. |
| "Apple refuses every push", with `reason="ExpiredProviderToken"` | The clock of the gateway's host is wrong. Set it right (`timedatectl`). The gateway notices it by itself; no restart is needed. |
| "Apple refuses every push", with `reason="TopicDisallowed"` or `"BadTopic"` | Apple takes the key, but not for this app: switch Push Notifications on for the App ID, check which apps the key is limited to, and compare `topic` letter by letter. A change in Apple's account needs no restart: the gateway asks again once a minute, over a new connection. |
| "Apple does not know this token in the environment …", many times | The two environments are mixed up: the key tables, or the kind of build. A development build needs `[apns.sandbox]`, TestFlight and the App Store need `[apns.production]`. One or two such lines are nothing: old or invented tokens. No token is deleted for this. The gateway does not ask about the same token again for 6 hours or until its restart. |
| Rustket on iPhones does not ring, messages arrive; the gateway warns "a ringing was too old: a repeat, or the server's clock is behind" | A call rings for one minute. If the Rocket.Chat server's clock is more than a minute behind the gateway's, every call looks too old. Set both clocks right. A single line is a repeat of the server after a failure. |
| A push to an iPhone comes some seconds late after a quiet time | A router on the way forgot the open connection to Apple. After 5 s without an answer the gateway sends the push again over a new one. |
| A push to an iPhone comes a minute late or not at all, the gateway warns "Apple did not answer in time" | Apple stayed silent on a new connection too. The server repeats the push, for about half an hour. If the warning stays, look at the way from this machine to Apple. |
| The service does not start, exit status 2 | A configuration error; the journal names the key and the rule (never a secret's value). Fix it and run `--check`. |
| The service is "inactive" after a start, no error | `/etc/rustket-push-gateway/config.toml` does not exist: the unit starts only with a configuration. |

## Updating

**To 0.2.0 for Rustket on the iPhone: update first, then add the table `[apns]`**
([Step 5](#step-5-add-the-apple-key-for-rustket-on-the-iphone)). To go back to an older
gateway, take the table out first: it would not start with it. An older gateway passes
the pushes of Rustket on the iPhone, title and text included, to Rocket.Chat's gateway,
which cannot deliver them and may have the phones' tokens deleted; such a phone gets
pushes again only after the app has registered itself anew. For a build of your own the same happens
when you take the table out of a newer gateway.

Install the newer package (the service is restarted by the package), or pull the
newer image and recreate the container. The gateway lets the pushes in work end
(up to 18 s) and meanwhile answers new ones 503, which the server tries again a
minute later. Only a push sent after that, until the new gateway listens, is
lost: a moment for the service, the time to recreate the container with Docker.
An incoming call that begins during the update does not ring on the phone, since
the server sends its push only once. So update at a quiet time. (A gateway up to
0.1.1 closes its port first: when it is the old one, pushes are lost from the
beginning of its stop.)

The token cache is in memory: after a restart the first push of each phone is
classified again, which costs one extra request to Google.

## Roll-back

Set `Push_gateway` back to the value noted in step 0
(`https://gateway.rocket.chat`), switch `Push_enable` off and on, wait some
seconds and test. The official apps get their pushes from Rocket.Chat's gateway
directly again; phones with Rustket get none until the gateway is back. The gateway
can then be stopped (`sudo systemctl disable --now rustket-push-gateway`) or
removed (`apt remove` or `dnf remove`; the files in `/etc/rustket-push-gateway`
stay until you delete them).

## What to know before you rely on it

- **The gateway sees what the server sends**: with the default settings and no
  enterprise licence that is the message text (up to 240 characters), the
  sender's names and the room's name, and the workspace's credential for
  Rocket.Chat's gateway. Run it on a host you trust as much as the server.
  It writes none of this to disk or to its log.
- **Google and Apple see it too**: the title, the sender and the text of a push for
  Rustket pass through Firebase or Apple in a form they can read, as they do for the
  official apps. `content = "id-only"`, in `[fcm]` and in `[apns]`, keeps the words out
  of it. On Android the app then fetches the text from your server; on the iPhone the
  notification says "New message".
- **The secret in the address is a second line of defence, not the only one**:
  keep the port unreachable for everything but the Rocket.Chat server.
  Rocket.Chat writes the gateway's whole address into its own error log when a
  connection fails; treat that log like the setting.
- **During a restart nobody holds the port for a moment**, and another program on
  the same host could take it and receive the pushes: if the log says `cannot
  listen` after a restart and other people can run programs there, stop that
  program and change the path secret.
- **A stopped gateway loses pushes** for all apps, official ones included. The
  unit restarts it within a second, forever; in Docker use `restart: always`.
- **A long outage of Rocket.Chat's gateway loses pushes of the official apps**:
  each is tried for about half an hour, then dropped. Rustket's pushes go on
  during it; in an outage of Google it is the other way round.
- **A push for an incoming call is sent only once.** Rocket.Chat does not try it
  again after any failure: one that meets a stopping gateway, or an outage of
  Google or of Rocket.Chat's gateway, is lost and the phone does not ring.
- **A large server** may want more than Rocket.Chat's 50 pushes under way at a
  time: the server's environment variable `PUSH_GATEWAY_MAX_CONCURRENT_REQUESTS`
  (for example 100). It counts for each Rocket.Chat instance: all of them together
  should stay well under the 256 the gateway takes at once, since retries come on
  top.
- **Tokens are never deleted on a guess**: the answer that makes Rocket.Chat
  forget a token is given only for a token known to be Rustket's that Google
  or Apple reports as no longer valid, or passed on from Rocket.Chat's gateway for a token
  known not to be Rustket's.
- The details behind each of these are in [push-gateway.md](push-gateway.md).

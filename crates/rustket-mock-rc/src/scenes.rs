//! What a started server holds. `demo` is the invented workspace of
//! `dev/seed-demo.sh`: pictures of it are public, so nothing real goes in.
//!
//! | Scene | What it is |
//! |---|---|
//! | `fixtures` | the mock's own defaults: alice's rooms; every login succeeds, with one and the same token, that of every server of these three |
//! | `empty` | the same without rooms |
//! | `wrong-password` | the same, the first login refused |
//! | `demo` | Maya Chen's workspace "Rustket Demo"; every login succeeds |
//! | `sign-in` | `demo` with the passwords below |
//! | `rooms` | `sign-in` with one room of every kind and mark, below |
//! | `many-rooms` | `sign-in` with 300 channels and 60 direct messages, below |
//! | `reading` | `sign-in` with rooms that have a history, below |
//! | `changes` | `reading` with six rooms more, below, the permissions of the server's roles over messages, a time limit for editing and deleting, and the emoji `:tea_time:` |
//! | `threads` | `changes` with another `demo-threads`, below: `changes` has the permissions, settings and rooms in which a message of a thread is edited and deleted, `reading` alone has not |
//! | `people` | `threads` with four rooms more, below, the permissions of the server's roles over members and direct messages, and Nils |
//! | `find` | `people` with people and rooms more that Maya's account does not hold, below, and the permissions to look for rooms, join and make them, and for `@all` and `@here` |
//! | `files` | `people` with pictures and files to look at, open and send in four rooms more, below, and the server's settings for uploads |
//! | `details` | `files` with rooms more, below, for what a room says of itself and what the user does to it, and the permissions to leave a room, find a channel, look at it and join it again |
//! | `search` | `details` with rooms more, below, for searching messages and for the lists of a room, and the permissions to see all rooms of a team |
//! | `manage` | `details` with rooms and people more, below, the permissions of the server's roles to change, archive and delete a room and to add people, a profile of Maya's with every field filled, and the settings for profiles and passwords |
//! | `keys` | `files` with encryption on and four encrypted rooms more, below; the user's keys are on the server, their password is `interop pass phrase words here` |
//! | `keys-new` | the same, but the user has no keys: the server keeps the pair that the app makes, and the rooms' keys are offered to it, but that of `demo-gifts` |
//! | `keys-manage` | `keys` with the permission to edit a group for its owners and moderators, as on a server by default: Maya switches the encryption of `demo-alone` on and off |
//! | `many-messages` | `sign-in` with `demo-many`, 3,000 messages nine minutes apart, read, and `demo-quiet` of `reading` |
//! | `two-factor-app` | then a code of the app: `123456` or the backup code `ABCD-1234` |
//! | `two-factor-mail` | then a mailed code; the first login mails it |
//! | `two-factor-mail-old` | the mail is there already, valid 10 minutes from the first login |
//! | `two-factor-mail-expired` | the mail is there already, expired a minute before the first login |
//! | `two-factor-password` | then the password once more |
//! | `new-keys` | `sign-in` with encryption on; the user has no keys |
//! | `services` | `sign-in` with LDAP and the login services below |
//! | `services-modern` | the same with `Accounts_OAuth_Use_Modern_Flow` on, and one service more |
//! | `services-only` | `services` without the form |
//!
//! No login service and no page of a scene names an address outside 127.0.0.1.
//! For that the first three have the modern flow on as well: without it the app
//! itself knows the addresses of Google and GitHub. Their services open pages
//! that do not exist. The messages, rooms and profile of these three are
//! captured ones and do name others (`example.com`, `rocket.chat`,
//! `localhost:3000`): a test must not open a link of theirs. The messages of
//! `demo-blocks` in `reading` name `example.com` and `example.org`, and so do
//! the topic, announcement and description of `demo-mill` in `details`,
//! `search` and `manage`: the same.
//!
//! The rows of `rooms` (`rows.rs`). An id is `demo-` and the name, or what
//! stands here in brackets; times are UTC, of December 2026 unless said:
//!
//! | Name | Kind | Mark | Last message |
//! |---|---|---|---|
//! | engineering | channel | favourite, read | Sam, 21st 09:41 |
//! | design | channel | unread without a number | Inês, 21st 09:32 |
//! | releases | channel | 1 unread, mentions Maya | Leo, 21st 09:15 |
//! | announcements | channel, read-only | 1 unread, mentions everybody | Priya, 21st 09:05 |
//! | random | channel | notifications off, read | Tomás, 20th 11:50 |
//! | support | channel | notifications off, 2 unread, both mention Maya | Sam, 20th 10:00 |
//! | build-log | channel | 3 unread, but hides its unread state | Leo, 21st 08:00 |
//! | quiet-corner | channel | read | none; made on the 1st 08:00 |
//! | platform-team | private, encrypted | read | Tomás, 20th 15:20, a key nobody has |
//! | offsite | private | an invitation by Inês, which the server counts as 1 unread mention | none; made on the 1st 08:00 |
//! | Mobile (`demo-mobile`) | public team | read | Priya, 17th 14:00, the file roadmap.pdf |
//! | Board (`demo-board`) | private team | read | Maya, 16th 10:00 |
//! | Thread panel: one pane or two? (`demo-thread-panel`) | discussion in engineering | 2 unread threads | Inês, 21st 07:30 |
//! | Priya Raman (`demo-dm-priya`) | direct, online | 2 unread | Priya, 21st 11:20 |
//! | Leo Fischer (`demo-dm-leo`) | direct, busy | read | Leo, 19th 16:05 |
//! | Sam Okafor (`demo-dm-sam`) | direct, away | favourite, read | Sam, 18th 14:20, a picture |
//! | Tomás Novak (`demo-dm-tomas`) | direct, offline | read | Tomás, 3rd 15:45, a voice message |
//! | Leo Fischer, Priya Raman (`demo-dm-leo-priya`) | group direct | read | Leo joined, 30 November 2025 09:00 |
//!
//! `many-rooms` has the channels `room-001` to `room-300` (`demo-room-001` …)
//! and the direct messages `person-01` to `person-60` (`demo-dm-person-01` …),
//! all of them offline; the first is of 21 December 10:59, each a minute older
//! than the one before. Read, but for `room-080` with 1,234 unread. Special
//! characters are allowed in names: `room-010` and `room-020` are both shown as
//! "Release notes", `room-030` by 300 characters, `room-040` with U+202E in its
//! name, `room-050` by emoji alone, `room-060` in Cyrillic, `room-070` in Thai.
//!
//! The rooms of `reading` (`reading.rs`). The ids of the messages are
//! `<rid>-h001` and up, the oldest first; the texts are ones of a fixed list.
//! `reading`, `changes`, `threads`, `people`, `find`, `files`, `details`, `search`, `manage`, `keys`, `keys-new`, `keys-manage` and `many-messages` have a clock: it shows 21 December 2026
//! 12:00:00 UTC when the server starts and runs on with the real one:
//!
//! | Id, name | What it is |
//! |---|---|
//! | `demo-long`, "release-planning" | channel, 400 messages from the 1st 08:00 to the 21st 11:00, six authors in runs of three (`h001`-`h003`, …), 40 seconds apart. System rows at `h020`, `h060`, `h100`, … `h380`; 15 to 40 lines at `h005`, `h015`, … `h395`, the others 1 to 4. Unread without a number from `h280` on, the first of three of Leo's; none of the unread ones is Maya's. `h200` is "The date stays the 18th.", `h280` "Shall we close the list today?", `h400` "See you at the stand-up." |
//! | `demo-short`, "standup" | channel, 12 lines of the 21st from 09:00 to 09:55, unread without a number from `h009` on |
//! | `demo-dm-priya`, "Priya Raman" | direct, 130 messages, the last on the 21st 11:20; 30 unread from `h101` on, all Priya's, of 1 or 2 lines; `h081` to `h100` have 6 to 10 |
//! | `demo-blocks`, "formatting" | channel, read, 42 messages, below; Maya ignores Tomás here |
//! | `demo-quiet`, "quiet-corner" | channel, read, 5 messages of the 19th and 20th |
//! | `demo-empty`, "new-room" | channel, no message |
//! | `demo-invited`, "offsite" | private, 40 messages, never opened: no last seen time, 1 unread mention, as the server marks a room one was added to |
//! | `demo-hidden`, "arrivals" | channel, 10 messages; the room hides `uj`, and the only one after the last seen time is a `uj`. As on the server `rooms.history` leaves it out: the app asks `chat.syncMessages` after 3 seconds and then marks the room |
//! | `demo-threads`, "roadmap" | channel, 6 messages and a reply each to `h002` and `h004` that the room does not show; read, but for these two threads |
//! | `demo-notices`, "notices" | read-only channel, read, 3 messages |
//! | `demo-secret`, "platform-team" | private, encrypted, read, 3 messages with a key nobody has |
//! | `demo-outside`, "guests" | a channel Maya is not in, 30 messages |
//! | `demo-closed`, "leads" | a private room Maya is not in, 3 messages |
//!
//! The messages `demo-blocks-<word>`, four minutes apart on the 21st from
//! 07:00, in this order; the trees are those of the server's parser
//! (`blocks.json`):
//!
//! | Word | What it is |
//! |---|---|
//! | `text` | bold, italic, struck, code, all of them nested; a second line with `:tada:` and `:party_parrot:`, which the server does not have |
//! | `headings`, `lists`, `tasks` | levels 1 to 4; three bullets and the numbers 3 and 4; one done, one not |
//! | `code` | `rust`, 12 lines, one of 200 characters |
//! | `quote` | `>` and `>>`; the server's parser makes one quote of it, with the second `>` in its text |
//! | `spoiler` | one in a line, one of two lines |
//! | `links` | "docs.example.org" that leads to example.com, a bare one, a `mailto:`, and links to `demo-long-h200`, `demo-outside-h010`, `demo-closed-h001` and `demo-long-h999`, which does not exist. As sent with `parseUrls: false`: no quotes |
//! | `mentions` | Maya, Priya, `@all`, `#standup` |
//! | `emoji`, `rule`, `time`, `table` | three emoji alone; a line between two; the 21st 11:00 UTC; two columns, two rows |
//! | `image`, `audio`, `video`, `file` | uploads whose addresses answer 404; `file` has a caption |
//! | `file-removed`, `encrypted`, `call` | a removed file; a key nobody has; the row of a video call |
//! | `reply`, `reply-here` | Maya's, with a quote of `demo-long-h280` and of `demo-blocks-text` |
//! | `card`, `preview`, `many` | an integration's card; a link with its preview; 35 cards |
//! | `reactions`, `reactions-many` | 3, one of them Maya's too; 52 |
//! | `thread` | 3 replies: `thread-r1` and `thread-r2`, which the room does not show, and `in-thread` |
//! | `in-thread`, `in-thread-far` | replies shown in the room; the parent of the second (`demo-blocks-far`) does not exist |
//! | `edited`, `alias`, `system`, `removed` | by Inês at 10:30; "Build Bot" with a picture of its own; Sam joined; deleted by its author |
//! | `long`, `line` | 20,000 characters in many lines; a word of 3,000 characters |
//! | `rtl`, `tall` | Arabic with an U+202E; a letter with 200 combining marks |
//! | `spoiler-link` | a covered spoiler and a link to `<url>/handbook`, an address of the mock that answers 404 |
//! | `ignored` | by Tomás |
//!
//! The rooms of `changes` that `reading` does not have (`changeable.rs`), all
//! channels but the last and all read. The ids of the messages are
//! `<rid>-<word>`, the oldest first. What Maya may do follows from the
//! server's rules and defaults: without a role she edits and deletes what is
//! her own, and pinning is for an owner. She can react and star everywhere,
//! but not react in the last read-only room. Editing and deleting are allowed
//! for ten years (5,256,000 minutes), counted by the scene's clock here and by
//! the machine's in the app; both agree on every message until December 2036.
//! The other rooms are those of `reading`, where she has no role either:
//!
//! | Id, name | What Maya may do | Messages |
//! |---|---|---|
//! | `demo-owner`, "workshop" | everything, to everybody's messages: she owns it | `leo` (`:thumbsup:` by Maya and Sam, `:tea_time:` by Inês), `own`, `quote` (Maya's, a quote of `leo`), `pinned` (Priya's, pinned by Maya, without the server's line about it), `starred` (Inês's), `file` (Maya's, with a caption), `sam` |
//! | `demo-member`, "kitchen" | nothing to other people's but react and star | `leo` (`:rocket:` by Sam), `own` (`:heart:` by Leo and Inês), `parent` (Maya's) with `reply` by Sam, which the room does not show, `priya`, `own-last` |
//! | `demo-late`, "cellar" | neither edit nor delete her messages of 4 January 2016 | `own-older`, `leo-old`, `own-old`, all of 2016; `priya`, `own` of the 21st |
//! | `demo-ro-react`, "bulletin" | read-only with reactions: not edit | `leo` (`:eyes:` by Sam and Tomás), `own`, `priya` |
//! | `demo-ro`, "house-rules" | read-only: neither edit nor react | the same words |
//! | `demo-dm-leo`, "Leo Fischer" | as in `demo-member`; nobody can pin in a direct message | `leo`, `own` (`:thumbsup:` by Leo), `leo-last` |
//!
//! In the read-only rooms Maya can still delete her own message: with a time
//! limit the server looks at the time alone. Without one
//! (`setting?key=Message_AllowDeleting_BlockDeleteInMinutes&value=0`) it
//! refuses that too.
//!
//! The room `demo-threads`, "roadmap", of `threads` (`threaded.rs`), in the
//! place of the one that `reading` and `changes` have under this id: a channel
//! with 38 threads, read but for two of them; Maya has no role in it. The
//! parents are `demo-threads-<word>`, the replies `demo-threads-<word>-r1` and
//! up; times are of the 21st unless said:
//!
//! | Word | The parent | Replies | Maya follows |
//! |---|---|---|---|
//! | `far` | Inês, 14th 09:00, "Where did the old lanterns go?"; the oldest message of the room, on none of its first pages | `r1` Leo 11:14, `r2` Priya 11:15: the first in the list | no |
//! | `t01` to `t30` | two hours apart from the 15th 08:00, six a day, with one line of the fixed list | one each, 30 minutes later | `t03`, `t06`, `t09`, … |
//! | `long` | Leo, 07:00, "Which shelf goes where?" | 120: `r001` 07:10 to `r120` 09:09, a minute apart, by Leo, Maya, Inês and Sam in turn | yes |
//! | `one` | Priya, 10:20, "Is the paint dry?" | `r1` Sam 10:24, "Almost." | no |
//! | `alone` | Inês, 10:30, "The ladder is back in the shed." | none; no thread | |
//! | `removed` | Sam, 10:34, deleted by him: "message removed" | `r1` Leo 10:36, `r2` Inês 10:38 | no |
//! | `shown` | Leo, 10:40, "When do we open?" | `r1` Priya 10:42; `r2` Tomás 10:44, "On Friday, for everybody.", which the room shows too | no |
//! | `mention` | Tomás, 10:50, "The store room is locked." | `r1` Inês 10:55, "@maya do you have the key?"; unread, with the mention | yes |
//! | `own` | Maya, 11:00, "I bring cake at three." | `r1` Leo 11:05; unread | yes |
//! | `followed` | Priya, 11:08, "The plan hangs in the hall." | `r1` Tomás 11:10 | yes |
//! | `last` | Sam, 11:20, "See you on Friday."; the room's last message | none | |
//!
//! `h001` to `h060` are messages without a thread, one an hour from the 18th
//! 10:00 on. The list begins with `far`, `followed`, `own`, `mention`, `shown`,
//! `removed`, `one`, `long`, then `t30` down to `t01`: 25 are a page of the
//! app's. 14 are followed, 2 unread.
//!
//! The rooms of `people` that `threads` does not have (`crew.rs`), all read.
//! Each has a message `<rid>-<username>` by everybody in it, of the 21st, two
//! minutes apart, in the order in which they stand here; Maya's come first.
//! What she may do follows from the server's defaults: an owner gives and takes
//! roles, mutes and removes; a moderator mutes and removes; everybody may
//! ignore, block, report and write to a person. Of herself a card offers the
//! roles alone:
//!
//! | Id, name | Maya | The others |
//! |---|---|---|
//! | `demo-people`, "front-desk" | owner; channel | Priya, an owner too; Inês, moderator; Leo, leader; Sam, no role; Tomás, no role, muted; Nils, no role |
//! | `demo-moderated`, "office-keys" | moderator; private group | Priya, the only owner: she cannot be removed; Leo and Sam, no role |
//! | `demo-alone`, "holiday-plans" | the only owner: she cannot give that up; private group | Inês, moderator; Tomás, no role |
//! | `demo-crew`, "Crew" | owner; the main room of a public team: who is removed is so with `teams.removeMember` | Leo, moderator; Sam, no role |
//!
//! Maya has a direct message with Priya and with Leo. With Sam, Inês, Tomás and
//! Nils she has none: a message to them, or blocking them, makes it, with the
//! id `demo-dm-<username>`. Nobody is blocked; Tomás is ignored in
//! `demo-blocks`, as in `reading`.
//!
//! What `find` has on top of `people` (`found.rs`). Maya has no direct message
//! and no room with these people:
//!
//! | Id, user name | Name | |
//! |---|---|---|
//! | `demo-gardenia`, `gardenia` | Gardenia Holt | her names begin like the rooms called "garden…" |
//! | `demo-barnaby`, `barnaby` | Barnaby Octavian Featherstone-Applewhite of Lower Willowbrook | 61 characters |
//! | `demo-otto`, `otto` | Otto Lindqvist | |
//! | `demo-wren`, `wren` | none | |
//! | `demo-edwin`, `edwin` | Edwin Marsh | the account is switched off: in no list; as on the server `spotlight` alone still gives him, and only for his whole user name |
//!
//! | Id, name | What it is |
//! |---|---|
//! | `demo-garden`, "garden" | a channel Maya is in, read: `ines`, `leo` |
//! | `demo-garden-tools`, "garden-tools" | the same, hidden: `sam`, `ines` |
//! | `demo-harvest`, "harvest" | the same, archived, so hidden too; 3 messages |
//! | `demo-garden-party`, "garden-party" | a channel Maya is not in, as all that follow; 12 messages of the 20th |
//! | `demo-greenhouse`, "greenhouse" | a channel that asks for a code: `tulip-42`; `barnaby`, `wren` |
//! | `demo-gazette`, "gazette" | a read-only channel: `priya`, `tomas` |
//! | `demo-coast`, "a-trip-to-the-coast-…" | a channel with a name of 109 characters: `otto` |
//! | `demo-orchard`, "Orchard" | the main room of a public team: `gardenia` |
//! | `demo-ladders`, "ladders" | a channel of this team: in the directory, never in `spotlight`; `leo` |
//! | `demo-benches`, "Where do the benches go?" | a discussion in garden-party: in `spotlight`, never in the directory; `gardenia`, `leo` |
//! | `demo-pond`, "pond" | an archived channel. As on the server `spotlight` and the directory have it, and it cannot be joined; `sam` |
//! | `demo-safe`, "safe-keys" | a private group: nothing finds it, and `rooms.info` refuses it |
//! | `demo-plot-01` … `demo-plot-60`, "plot-01" … | channels without a message, of 2, 3, 4, 5, 1, … members; with the other channels three pages and more of the directory |
//!
//! "garden" finds Gardenia, a room Maya sees, a hidden one and one she is not
//! in; "gar" too. No other name begins with `plot`, and on the server nothing
//! else has it; the app's own search goes by letters in their order, and for
//! `plot` lists "platform-team" first.
//!
//! The rooms of `files` that `people` does not have (`files.rs`), all read.
//! The messages are of the 21st from 08:00, four minutes apart, in the order in
//! which they stand here, `<rid>-<word>`. The id of a message's file is
//! `<rid>-<word>-file`, that of its thumbnail `<rid>-<word>-file-thumb`. The
//! server makes a thumbnail within 480 × 360 of a picture that is not smaller
//! than that on both sides; the message then says the thumbnail's sides.
//!
//! | Word in `demo-pictures`, "pictures" | The picture |
//! |---|---|
//! | `landscape`, `tall`, `wide` | JPEG of 1600 × 1000, 420 × 1680 and 2000 × 320, each with a thumbnail |
//! | `tiny` | PNG of 8 × 8 |
//! | `no-sides` | JPEG of 400 × 300; the message does not say so |
//! | `wrong-sides` | JPEG of 400 × 200; the message says 300 × 300 |
//! | `two` | "Which one is yours?" with two JPEG, the files `two-file` and `two-file2`; the server itself makes one of each upload |
//! | `caption` | Maya's, with "The blue one stood by the sink.", which the server keeps as `image_alt` |
//! | `quote` | Maya's "The window is new." under a quote of `landscape` |
//! | `gif`, `webp` | a clock that moves: 4 pictures of 320 × 240, 5 of 240 × 180 |
//! | `broken` | `door.jpg`: the head of a JPEG, then rubbish |
//! | `svg` | `table.png`, by name and type a PNG, is an SVG |
//! | `large` | JPEG of 8 MiB and a byte, with a thumbnail |
//! | `missing` | its address answers 404 |
//!
//! | Word in `demo-files`, "files" | The file |
//! |---|---|
//! | `pdf` | `plan.pdf`, two pages, with the caption "The plan, two pages" |
//! | `text`, `csv`, `html`, `zip` | `friday.txt`, `boxes.csv`, `invitation.html`, `papers.zip` (Maya's) |
//! | `audio` | `bell.mp3`, 2.6 seconds, two tones in turn |
//! | `video` | `ball.mp4`, 3 seconds of 320 × 240, H.264 with a tone |
//! | `unknown` | `lathe.bin`, 4 KiB of `application/octet-stream` |
//! | `long-name` | a PDF whose name has 300 characters, a `/` and a U+202E among them |
//! | `slow` | `model.bin`, 3 MiB |
//! | `empty` | `empty.txt` without a byte |
//! | `missing` | `receipt.pdf`; its address answers 404 |
//! | `thread` | Sam's "Who has the list of the tools?" with the reply `thread-r1`, `tools.csv` by Inês, which the room does not show |
//!
//! | Id, name | What it is |
//! |---|---|
//! | `demo-inbox`, "inbox" | a channel to send into: `leo`, and `thread` (Priya's) with the reply `thread-r1` by Inês |
//! | `demo-no-uploads`, "Sam Okafor" | a direct message, `sam` and `own`: Maya reads and writes, and files are refused. The server has no such setting for one room: `FileUpload_Enabled_Direct` is off, so that Priya's and Leo's direct messages take none either. It is Maya's direct message with Sam: writing to him or blocking him here uses it and makes no `demo-dm-sam` |
//!
//! The settings: files of at most 5 MiB (`FileUpload_MaxFileSize` 5242880);
//! refused are `image/svg+xml`, as by default, `application/x-msdownload` and
//! `application/x-msdos-program` (`FileUpload_MediaTypeBlackList`). The last
//! two are both an `.exe`. The app refuses by the same settings before it
//! sends, and so one that it is told to be `x-msdownload`. When nobody tells it
//! the type, it says `application/octet-stream`, the server makes
//! `x-msdos-program` of that and the name, and it is the server that refuses.
//!
//! The rooms that `details` has on top of `files` (`detailed.rs`), all read.
//! Maya has no role in them, so she can leave each but the group direct
//! message. The messages are of the 21st from 04:00 and 05:00, `<rid>-<user
//! name>`; `demo-mill-discussion` of 04:58 is the line about `demo-ovens`:
//!
//! | Id, name | What it is |
//! |---|---|
//! | `demo-mill`, "mill" | a channel with a topic in one line, an announcement in three and a description of about 1,500 characters, each with a link; the announcement's is `https://flour@example.org/orders` |
//! | `demo-ovens`, "Which oven first?" | a discussion in mill |
//! | `demo-dm-leo-priya`, "Leo Fischer, Priya Raman" | a group direct message |
//! | `demo-rota`, "rota" | a channel: phones for mentions only, `@all` and `@here` muted, the mark of a mention hidden |
//! | `demo-night-shift`, "night-shift" | a channel with its notifications off |
//! | `demo-recipes`, "recipes" | a channel, a favourite |
//!
//! Of the scenes below it: `demo-alone` has Maya for its last owner and cannot
//! be left, `demo-people` has Priya beside her; `demo-crew` is a team, which
//! she owns alone; `demo-moderated` is a private group that is gone once she
//! left it; `demo-notices` is read-only, `demo-dm-priya` a direct message with
//! a card.
//!
//! The rooms that `search` has on top of `details` (`searched.rs`), all read.
//! The ids of the messages are `<rid>-h001` and up or `<rid>-<word>`:
//!
//! | Id, name | What it is |
//! |---|---|
//! | `demo-boathouse`, "boathouse" | channel, 400 messages, one an hour from the 4th 08:00 on, and the reply `h382-r1` of `h382` |
//! | `demo-noticeboard`, "noticeboard" | channel, 40 messages, half an hour apart from the 18th 08:00 on; 32 are pinned (`h001` to `h030`), 32 starred (`h011` to `h040`), 32 mention Maya (all but every fourth). Each time two of them are `reply`, an answer to `h001`, and `file`, "notice.jpg" |
//! | `demo-storehouse`, "storehouse" | private, 27 files of each kind, `crate-01` to `crate-27` (pictures), `wheel-…` (videos), `bell-…` (sounds), `list-…` (texts) and `plan-…` (PDF), ten minutes apart. The last ones are named oddly: the crate by nothing, the list by two blanks, the plan by characters that nobody sees, the bell by 300 characters |
//! | `demo-dm-ines`, "Inês Duarte" | direct: `ines`, `oar` ("oar.jpg"), `own` |
//! | `demo-attic`, "attic" | private, encrypted since `h001`; `h002` and `h003` have a key nobody has |
//! | `demo-forum`, "forum" | channel with 30 discussions, `demo-forum-01` to `demo-forum-30` (the lines `d01` to `d30`), "Who takes the oars, number 1?" and the same of sails and ropes; Maya is in 01, 07, 13, 19 and 25 |
//! | `demo-guild`, "Guild" | public team, `teamId` `demo-guild-team`, where Maya has no role, with the channels `demo-guild-kiln-01`, `-forge-02`, `-press-03`, `-bench-04`, `-loom-05`, `-kiln-06` … `-loom-30`. 15 is private and hers; she is in 21. 31 and 32 are private, and the server tells her nothing of them |
//! | `demo-lookout`, "lookout" | a channel Maya is not in, 3 messages |
//! | `demo-strongroom`, "strongroom" | a private team Maya is not in (`demo-strongroom-team`) |
//!
//! No other message of the scene has these words:
//!
//! | Text | Found |
//! |---|---|
//! | `marrowick` | 66 messages of the boathouse: `h006`, `h012`, … `h396` |
//! | `copperwick` | 49 messages of 14 rooms: 30 of the boathouse (`h013`, `h026`, … `h390`), 6 of the noticeboard, 2 of `demo-dm-ines`, 1 each of the storehouse, `demo-forum-01`, `demo-guild` and its rooms 01 to 08 |
//! | `tindleby`, `quorley` | `h395` and `h140` of the boathouse: on the newest page of 50 and five pages before it |
//! | `fennimore` | `h382-r1`, which the room does not show |
//! | `pellowe`, `grindlow`, `larkspire` | `h386`, edited; `h391`, Maya's; `h388`, with emoji and Hebrew |
//! | `thrumble` | `h370`, at the end of a text of over 1,000 characters |
//! | `file-desc:sedgeling`, `file-title:ormolute` | `h376` "bow.pdf" and `h379` "ormolute.pdf", both without a text. The word alone finds neither, as on the server |
//! | `dunmallow` | `demo-guild-forge-12`, the only room |
//! | `wexcombe` | `demo-attic-h001`. The app asks no server about an encrypted room |
//! | `hazelwort` | `h001` and `h003` of the lookout; not in a search of every room |
//! | `ironquill`, `zorrowby` | the first in the strongroom alone, for nobody here; the second nowhere |
//!
//! Without the server-wide search the app asks the rooms one by one, 1.1
//! seconds apart: 62 of them, more than a minute. `in:<room>` in the text
//! keeps that short (`copperwick in:boathouse in:noticeboard`).
//!
//! Searching and the lists, in every scene with rows of its own:
//!
//! | Request | |
//! |---|---|
//! | `chat.search` | words, operators and patterns as the server reads them (`world/query.rs`, `world/searching.rs`). A pattern that `world/searching.rs` names as left out is a 400 of the mock's own |
//! | `rocketchatSearch.getProvider`, `rocketchatSearch.search` | the default provider, one room after the other unless `/__mock/setting` says otherwise. A room that the user may not read and a pattern that the database cannot run are never answered |
//! | `chat.getPinnedMessages`, `chat.getStarredMessages`, `chat.getMentionedMessages` | what the messages say now (`world/lists.rs`). The pinned ones come oldest first. A removed message with replies stays among the starred ones |
//! | `channels.files`, `groups.files`, `im.files` | the files of the scene and the sent ones, as long as their message is there and not removed; an unconfirmed one only without `onlyConfirmed`. `name` is a pattern with the limits of `chat.search` |
//! | `chat.getDiscussions`, `teams.listRooms` | by the title and the name. Only `search` has the permissions `view-all-teams` and `view-all-team-channels` |
//!
//! The rooms that `keys`, `keys-new` and `keys-manage` have on top of `files`
//! (`keys.rs`, `world/keys.rs`), all read. `E2E_Enable` and
//! `E2E_Enable_Encrypt_Files` are on, `E2E_Allow_Unencrypted_Messages` is off. The encrypted rooms of the
//! scenes below them keep their key that nobody has. The keys of the user are
//! the pair of the fixture `webcrypto_interop.json`; Leo and Priya have public
//! keys, the others none.
//!
//! | Id, name | What it is |
//! |---|---|
//! | `demo-party`, "surprise-party" | a private group of Priya, the owner, Inês, Leo and Sam; Maya has the key; 66 messages of the 21st from 07:00, three minutes apart |
//! | `demo-dm-ines`, "Inês Duarte" | a direct message with its key: `ines`, `own`, `last` |
//! | `demo-gifts`, "gift-list" | a private group whose key Maya does not have until `/__mock/roomKey`: `priya`, `leo`, `last` |
//! | `demo-choir`, "choir" | an encrypted private group without a key and without a message; Maya is its owner, Leo a moderator, Sam a member. The app makes the key |
//!
//! | Word in `demo-party`, in this order | The message |
//! |---|---|
//! | `h01` … `h44` | of everybody in turn, every fifth a long one |
//! | `long` | 40 lines |
//! | `leo`, `quote` | a text, and Priya's quote of it, the link inside the ciphertext |
//! | `thread` | Sam's "When do we meet?" with the replies `thread-r1`, `thread-r2` and `thread-r3`, which the room shows too |
//! | `edited` | changed, and still sealed |
//! | `plain-edit` | changed by a client that sent the new text readable |
//! | `markup` | bold, a code, emoji |
//! | `no-key` | sealed with a key nobody has |
//! | `broken` | the ciphertext does not open |
//! | `own` | Maya's |
//! | `picture`, `document`, `sound`, `own-file` | sealed files: "blue cup.jpg" with a text, "garden plan.pdf", "bell.mp3", Maya's "guests.txt" |
//! | `no-hash`, `wrong-hash` | "songs.txt" without a hash, "receipt.pdf" with another file's |
//! | `no-file-key` | "red cup.jpg" without the key of the file: the app shows a file like any other and gets the sealed bytes |
//! | `last`, `own-last` | Priya's and Maya's |
//!
//! | Requests of these two scenes | |
//! |---|---|
//! | `e2e.fetchMyKeys` | the pair and its backup, nothing after a reset |
//! | `e2e.setUserPublicAndPrivateKeys` | keeps a pair; `error-keys-already-set` for a second one without `force` |
//! | `e2e.setRoomKeyID`, `e2e.updateGroupKey`, `e2e.resetRoomKey`, `e2e.getUsersOfRoomWithoutKey`, `e2e.fetchUsersWaitingForGroupKey`, `e2e.provideUsersSuggestedGroupKeys`, `e2e.acceptSuggestedGroupKey`, `e2e.rejectSuggestedGroupKey`, `e2e.requestSubscriptionKeys` | by the server's rules, in its shapes and words. The other members have their clients open: who is given a key has it at once |
//! | a key that the app makes | is known to the mock when it is wrapped for the user's pair and the mock has the private key: the fixture's, or the one of `/__mock/keys?do=pair`. In `keys-new` it is not known, and `opened` is `null` |
//! | `chat.sendMessage`, `chat.update`, `rooms.media`, `rooms.mediaConfirm` | are opened and checked (`/__mock/sent`, `/__mock/changes`, `/__mock/uploads`, `/__mock/plain`) |
//! | `users.resetE2EKey` | asks for the factor of `/__mock/factor`; then the keys of the user are gone, those of the rooms too, every token is revoked and the sockets are closed, all before the answer |
//!
//! The rooms that `manage` has on top of `details` (`managed.rs`), all read:
//!
//! | Id, name | What it is |
//! |---|---|
//! | `demo-allotment`, "allotment" | a channel of Maya's with everything allowed: topic, announcement and description, 60 members. Priya owns it too, Inês is moderator, Leo leader, Tomás muted; `hand-01` to `hand-54` are in no other room, and every ninth of them is online |
//! | `demo-toolshed`, "toolshed" | a private group where Maya is a moderator only: she edits it, adds people and makes a link, and neither archives nor deletes it |
//! | `demo-fountain`, "fountain" | a channel where she has no role and may change nothing |
//! | `demo-square`, "town-square" | a default channel, hers and Tomás's. The server would let it be made private, the app does not |
//! | `demo-rulebook`, "rulebook" | a read-only channel, hers and Priya's |
//! | `demo-winter`, "winter-beds" | an archived channel, hers and Priya's; not in the room list |
//! | `demo-council`, "Council" | the main room of a private team, which cannot be deleted |
//! | `demo-council-seeds`, "council-seeds" | a channel of that team; deleted it leaves a line in the main room |
//! | `demo-potting`, "potting-bench" | a channel whose last owner she is, with Inês and Sam |
//! | `demo-diary`, "garden-diary" | a private group where she is alone |
//!
//! Nothing of a direct message may be changed. To add there are `guest-01` to
//! `guest-64` (a search gives ten at once: `guest-1`, `guest-2`, …), `rufus`,
//! who is banned from the allotment, and `wanda`, whom a search finds and whose
//! account is gone.
//!
//! Maya has the nickname "May", a bio of two lines, the status text "Among the
//! beans", a password, the verified address `maya@demo.rustket.local` and a
//! second one that is not verified. The permissions are the server's defaults,
//! but that an owner may bring an archived room back. So are the settings of
//! the password policy: 14 characters, none more than three times in a row, a
//! lower-case and an upper-case letter, a digit and a sign. What needs a second
//! factor asks for the password until `/__mock/factor`. With her account the
//! rooms of the scenes below go too: `demo-alone`, `demo-crew`,
//! `demo-council-seeds` and `demo-potting` get another owner, `demo-diary` is
//! deleted.
//!
//! What the user does to a room and the own status, in every scene with rows of
//! its own:
//!
//! | Request | |
//! |---|---|
//! | `rooms.favorite`, `rooms.leave`, `rooms.saveNotification` | by the server's rules, in its words (`world/details.rs`). Leaving needs `leave-c` or `leave-p`, which only `details`, `search` and `manage` have; the sockets hear of the room, the line, in a discussion of its message in the parent, and then that the subscription went; a room left is no longer in `rooms.get`, and its subscription stands in `remove` of `subscriptions.get`. `Favorite_Rooms` refuses nothing, as on the server |
//! | `channels.invite`, `groups.invite` | one person, or for a group those of `userIds` or `usernames`, is in the room from then on, with the server's line; one who is there already is none, and the user alone hears of it (`world/inviting.rs`). Refused: nobody of that name, one who is banned (`manage`), an archived channel, no permission: an owner or a moderator has it in every scene |
//! | `findOrCreateInvite` | a link, the same one again for the same room, days and uses. Its address, `/invite/<id>` of this server, has no page. Only `manage` has the permission |
//! | `rooms.saveRoomSettings`, `rooms.changeArchivationState`, `rooms.delete` | by the server's rules, in its words (`world/settings.rs`). A form is checked whole first and then saved field by field, in the order of their names: a name that is taken leaves the announcement and the description saved, and the topic and the type not. Of a deleted room the sockets hear that the subscription went, and nothing more. With a room its discussions go, and the message that stood for a deleted discussion is one of none. Only `manage` has the permissions, and `keys-manage` those of a form; `encrypted` of a direct message needs none, so that `keys` has it there |
//! | `users.updateOwnBasicInfo` | name, user name, nickname, bio, status, address and password, one after the other, and what was saved before a refusal stays (`world/profile.rs`). A new user name goes into the rooms, messages and mentions. A new address is not verified, and until it is a code by mail is asked for nowhere; for it and for a password the second factor is asked. After a new password the other tokens are refused; no socket closes |
//! | `users.setAvatar`, `users.resetAvatar` | the picture that `/avatar/<user name>` gives from then on, with a new etag, at most `FileUpload_MaxFileSize`; then the letter again |
//! | `pw.getPolicy` | by the settings `Accounts_Password_Policy_…`; off where a scene does not set them |
//! | `users.deleteOwnAccount` | the SHA-256 of the password, or of the user name for somebody without one; `user-last-owner` with the rooms that get another owner and those that go, until `confirmRelinquish` (`world/deletion.rs`). Afterwards every token and every sign-in is refused; no socket closes. Only `manage` allows it |
//! | `users.setStatus` | the status, its text (120 UTF-16 units, longer ones are cut) and its end (neither for `online` without a text), which `/api/v1/me`, a login, `users.info` and `users.presence` have from then on (`world/own.rs`). The end is compared with the machine's clock, and nothing happens when it comes. The server's limit of five a minute is not kept |
//! | `custom-user-status.list` | "At the market" (`demo-status-market`, away) and "Minding the oven, please knock only when something is burning" (`demo-status-oven`, busy) |
//!
//! What the people say of themselves, in every scene with rows of its own:
//!
//! | Who | Status text | Bio | Time zone |
//! |---|---|---|---|
//! | Leo | "Back at two" | "Builds the shelves and the benches." | 1 hour ahead of UTC |
//! | Priya | "In the workshop until five" | two lines: "Plans the rooms.", "Ask me for a key." | 5 hours and a half ahead |
//! | Tomás | none | "Keeps the store room." | 1 hour ahead |
//! | Inês | "On the train" | none | UTC |
//! | Sam, `person-01` … | none | none | not said |
//! | Nils (`demo-nils`, `nils`), only in `people` and the scenes on top of it | none | none | not said; he has no name but the user name |
//! | Those of `find` alone | none | none | not said |
//!
//! What a server with rows of its own answers, that is every scene but
//! `fixtures` and `wrong-password` (`world.rs`). `/__mock/rooms`,
//! `/__mock/presence` and `/__mock/avatar` change it and tell the live sockets:
//!
//! | | |
//! |---|---|
//! | `rooms.get`, `subscriptions.get` | with `updatedSince` only rows whose `_updatedAt` is greater. A change is stamped with the real clock, or that of the scene. The app asks from 30 seconds before the newest row it knows, so some rows come again |
//! | `remove` of `subscriptions.get` | the id of the **subscription** (`<rid>-sub`) of a room the user was removed from. In `rooms.get` such a room is only missing |
//! | `users.presence` with `ids` | those who are not offline; `full` false |
//! | with a `from` of less than 10 minutes ago, by the scene's clock where it has one | who changed since, the offline too, without the user; `full` false |
//! | with an older `from` or none | everybody who is not offline; `full` true |
//! | People | Maya is online. `demo` and the scenes on top of it: Priya online, Leo away. `rooms`: as above. The others are offline. In `empty` the user is `alice`; the people are there and can write into a room that a control added |
//! | `/api/v1/me`, the answer of a login | the user's status is the one of now |
//! | `chat.sendMessage` | keeps the message under the client's id as the room's last one, with its mention when it begins with `@maya`; the room is read for the user up to it. Its time is that of the scene's clock; without one the 21st 10:00:00, a second later with each message, so it can stand above older rows of a room. Told to the sockets as `/__mock/echo` says; every request is listed by `/__mock/sent`. A line `[ ](<address of the server>/…?msg=<id>)` at the start becomes the quote of a message Maya can read. Other markup stays text. A reply is counted at its parent, which Maya then follows; it reads nothing |
//! | what it refuses, in the server's order | `tshow` without `tmid`; a `tmid` with `Threads_enabled` off: `error-not-allowed`; longer than `Message_MaxAllowedSize` in UTF-16 units (5,000 when it is not set): `error-message-size-exceeded`; an unknown room: `error-invalid-room`; `room_is_archived`; a private room Maya is not in: `error-not-allowed`; `room_is_blocked`; "You can't send messages because the room is readonly."; `You_have_been_muted`; a plain text in an encrypted room while `E2E_Enable` is on (`new-keys`): `error-not-allowed`. All but the first three also put a private notice of `rocket.cat` into the room, which nothing stores |
//! | an `_id` that is there already | nothing is stored or told: 400 "Cannot read properties of undefined (reading 'starred')", without a code |
//! | `chat.react`, `chat.update`, `chat.delete`, `chat.pinMessage`, `chat.unPinMessage`, `chat.starMessage`, `chat.unStarMessage`, `subscriptions.unread`, `chat.followMessage`, `chat.unfollowMessage` | change the message, the room and the subscription by the server's rules (`world/changes.rs`, `world/threads.rs`) and refuse in its words. Who may do what comes from `permissions.listAll`: outside `changes` and the scenes on top of it that has no permission to pin or to delete, so both are refused there. Told to the sockets as `/__mock/echo` says; every request is listed by `/__mock/changes` |
//! | a pin | puts the line `message_pinned` into the room, which is counted but is no last message. As from the server the sockets hear of the line and the room, not of the pinned message |
//! | a deleted message | goes; with `Message_ShowDeletedStatus` on, and for one with replies, it stays as a row "message removed" |
//! | `/avatar/<username>`, `/avatar/uid/<id>`, `/avatar/room/<rid>` | the server's SVG with one letter, a discussion's that of its parent. Leo has a PNG, Sam a 404 (but not in `empty`). Unlike the real server's they need no credentials |
//! | The messages of a room | in the scenes without a history its last one, and those of the controls |
//! | `rooms.history` | the server's pages: `count` (20 without, at most 100), `previous` or `next` in milliseconds, without the message of that time; `cursor`; `firstUnread` and `unreadNotLoaded` after `lastSeen`; no replies that the room does not show with `showThreadMessages=false`; never a type that the room hides. 404 for an unknown room, 403 for a private one Maya is not in. `aroundId` is refused |
//! | `subscriptions.read` | reads the room; without `readThreads` unread threads stay, and the mark with them. Told to the sockets; listed by `/__mock/reads`. 400 without a subscription |
//! | `chat.getThreadMessages` | the replies without the parent, the oldest first or by `sort`; `offset`, `count` (50 without, at most 100) and `total`. None for the id of a reply. 400 for an unknown message, "Not Allowed" in a private room Maya is not in, "Threads Disabled" with `Threads_enabled` off. `aroundId` is refused |
//! | `chat.getThreadsList` | the parents of a room, the newest reply first, with the same pages; `type` `following` or `unread`, `text` in the parent's text, whatever the case. The same refusals |
//! | `chat.readThread` | the thread is unread no more; with the last one the room's mark goes too. Told to the sockets; listed by `/__mock/reads`. The same refusals |
//! | a reply | of somebody else: unread for Maya when she follows the thread or is mentioned, and then only; the room is marked with it and gets no number. A reply that the room shows too is its last message |
//! | `chat.syncMessages` | what is newer than `lastUpdate`, of any type, and the messages that were deleted since |
//! | `chat.getMessage`, `rooms.info` (`roomId`, `roomName`) | also of a channel Maya is not in; 400 for what is unknown or private |
//! | `subscriptions.getOne` | `null` for a room without a subscription |
//! | Who is in a room | in a direct message its members. Elsewhere, but for the rooms of `people`, Tomás as its owner, who wrote in it, and of Leo, Priya, Tomás, Inês and Sam, in this order, as many as its number of members has room for |
//! | `users.info` (`userId`, `username`; either finds by both) | the person with status, status text, bio and time zone, `canViewAllInfo` false: no mail address, no server roles. Of Maya herself both. 400 "User not found." |
//! | `channels.roles`, `groups.roles` | who has a role in the room, by user name. 400 for an unknown, an archived or the other kind of room |
//! | `rooms.membersOrderedByRole`, `im.members` | the members, by role, status and name, and by user name, without whose account is off; `filter`, `status[]`, `offset`, `count` |
//! | `channels.addOwner` … `groups.removeLeader`, `rooms.muteUser`, `rooms.unmuteUser`, `channels.kick`, `groups.kick`, `teams.removeMember`, `chat.ignoreUser`, `im.create`, `im.blockUser` and the methods `blockUser` and `unblockUser`, `rooms.hide`, `rooms.open` | by the server's rules (`world/people.rs`), with its lines in the room, and refused in its order and words. Who may comes from `permissions.listAll`: outside `people` and the scenes on top of it nobody may but ignore, block and hide. Told to the sockets as `/__mock/echo` says; listed by `/__mock/members`, but for `rooms.open`. A new direct message with one whose account is off is read-only |
//! | `users.autocomplete` | by user name and name, whatever the case: the partners of direct messages first (by their bio too), the one with the most of them before the others, then everybody else by user name, the user too; 10 in all. Without `view-outside-room` only who shares a room. `exceptions` and `conditions` of the `selector` count |
//! | `rooms.autocomplete.channelAndPrivate` | the channels and groups Maya is in whose name begins so, hidden ones too, by name; 10. No archived one and no discussion |
//! | `spotlight` | `#` asks for rooms alone, `@` for people alone. 5 channels Maya is not in, by name: discussions, teams and archived ones too, but no other room of a team; none without `view-outside-room` and `view-c-room`. 5 people, all `outside`: first the one with exactly this user name, then by name (by user name with `UI_Use_Real_Name` off), also by their bio, the user too; without `view-outside-room` and `view-d-room` only partners of direct messages |
//! | `directory` | `type` `channels`: every channel and Maya's own groups, archived ones too, no team and no discussion, those of a team with `belongsTo`; `teams`: the public ones and her own; `users`: everybody whose account is on. `text`, `offset`, `count` (50 without, at most 100, 10 for 0 and less) and one `sort`: without it by name, the last first. "Please verify the parameters" for another type or sort and without `view-c-room`, or for people `view-outside-room` and `view-d-room` |
//! | `rooms.nameExists` | whether any room has exactly this name |
//! | `rooms.join` | Maya is in the room: one unread that mentions her, a line `uj` (`ut` in a discussion, `ujt` in a team), one member more. Refused in this order: an unknown room, an archived one, `error-not-allowed` for a direct message, a private room and without `view-c-room`, `error-code-required`, `error-code-invalid`. For a room she is in nothing changes. Told to the sockets as `/__mock/echo` says; every request is listed by `/__mock/joins` |
//! | `channels.create`, `groups.create` | a room of Maya's with the `members` that exist, `readOnly`, and `topic`, `broadcast` and `encrypted` of `extraData`; the server writes no line into it. Its id is `demo-<name>`. Refused: no permission (outside `find` nobody has it), a name with other characters than letters, digits, `-`, `_` and `.`, or one of the server's own, a name that is taken, also by a room Maya does not see. Where names may have special characters they are left out of the room's `name`, and a taken one gets a number. Told and listed the same, by `/__mock/made`. `rooms.createDiscussion` is not there |
//! | `commands.list` | not there, a 404: the app has no commands to suggest after a `/` |
//! | `/file-upload/<id>/<name>` | the file with its type, its length and `attachment` with its name. 404 for an unknown id; then 403 without the user's credentials (`rc_uid` and `rc_token` in the query or as cookies, or the headers) and for a file of a room Maya is not in. A deleted message takes its files along, unless it has replies. The files of the scenes that do not stand on `files` are not there. No ranges |
//! | `rooms.media/<rid>` | keeps the file in memory, all of them up to 64 MiB, then the oldest go. Refused in this order: 403 for an unknown room and a private one Maya is not in; no file; `error-file-too-large`; `error-file-upload-disabled`; `error-direct-message-file-upload-not-allowed`; `error-invalid-file-type`; an empty one (`file-too-small`); a JPEG, PNG, GIF or WebP by its type whose bytes are none, and any BMP. (The server also takes an SVG that is called one of these, as in `svg`; the mock does not.) Whether Maya may write there is asked by the confirm |
//! | `rooms.mediaConfirm/<rid>/<file id>` | the file's message, with `msg` as its text and `description` as its caption, in the thread of `tmid`; it does and is told what one of `chat.sendMessage` is, and refused like it. 403 as above, `invalid-file` for an unknown id. A second confirm makes a second message and answers with the first, as the server does. A thumbnail here is the picture itself under an id of its own with the sides of a thumbnail; `image_preview` is left out; the turn in a JPEG's EXIF data is not looked at |
//! | `chat.reportMessage`, `moderation.reportUser` | taken, and nothing changes; listed by `/__mock/reports`. 400 for blank words (of a person only for none), an unknown message or person, a message in a private room Maya is not in |
//!
//! What every server answers about push notifications (`push.rs`,
//! `/__mock/pushTokens`, `/__mock/pushServer`):
//!
//! | | |
//! |---|---|
//! | `push.info` | the server sends, through a gateway that is not Rocket.Chat's own |
//! | `POST push.token` | one record per token and app name and one per login: the last to register takes a record over. 400 without `type`, `value` or `appName`, for another `type` and for a member the API does not know |
//! | `DELETE push.token` | the user's records with this token; 404 when there is none |
//! | the end of a login | its record goes with it |
//! | `uniqueID` | the server's name for itself, the same under each of its addresses |
//!
//! What the sign-ins of Maya's workspace do, as Rocket.Chat 8.9.1 unless said
//! otherwise:
//!
//! | | |
//! |---|---|
//! | User name | any; the account is always Maya's |
//! | Password | `wrong` is refused, any other signs in (`demo`: `wrong` too), plain or as its SHA-256; it is checked before the code, and again with each code |
//! | Token | a new one for each login, good on its own server only; a logout revokes its own only. The token that `/__mock/start` gives comes from no login; it is good until a session made from its link signs out, or `revoke` or `force-logout` ends it: a test that needs it after that starts a new server |
//! | The code `123456` | the only right one; for a mail always that of the newest mail |
//! | A mailed code | valid 10 minutes (the server's default is an hour), works once |
//! | The answer that says a mail went out (`codeGenerated`) | names no expiry; the next refusal does (`codeExpires`) |
//! | An expired code | the first request that meets it is refused, `123456` too and uncounted, with the past expiry (more than five minutes after it: with a new mail), and deletes the code. The next login or code brings a new mail and is refused; then `123456` is right |
//! | The fifth wrong code of one mail | `totp-max-attempts` |
//! | The next code after it, or a login | the server mails a new code with its answer and refuses the code it was sent, `123456` too; then `123456` is right |
//! | `users.2fa.sendEmailCode` | always succeeds; a new mail, nothing counted yet. A login or a code after it names its expiry |
//! | After a sign-in with a mailed code | the mail of the scene is there again, as before the first login (a real server would mail a new one) |
//! | The backup code | works each time (a real one once), also without its dash, as the app sends it |
//! | The method `password` | a real server asks for it at protected calls only, never at a login; no method is listed as available |
//! | Encryption keys | the pair the app uploads is kept and given back, so a second sign-in finds keys: a server is good for one first sign-in. A second pair without `force` is refused |
//!
//! The login services (`services.rs`), in this order. Each page is headed
//! "Rustket Demo" and has the links named here in quotes:
//!
//! | Name, label | In `services` and `services-only` | In `services-modern` |
//! |---|---|---|
//! | `keycloak` "Company login" (custom OAuth) | `/oauth/authorize?…&state=…`: "Sign in" ends on `/_oauth/keycloak`, whose script opens the link with `type=oauth`; "Sign in by redirect" on a `302` with the same link; "Refuse" on a script that opens the link with `error=access_denied` | `/oauth/keycloak?loginClient=desktop`: "Sign in" goes by `/_oauth/keycloak` to `/home?loginCode=…`, whose script opens a token link |
//! | `saml` "Company SSO" | flagged `offerBrowserContinue`. `/_saml/authorize/demo-saml/<token>?loginClient=desktop`: "Sign in" ends on `/saml/<server's token>`, which signs the browser in to the web app and says "Welcome"; nothing comes back and every poll is refused | not flagged. The last page opens the link with `type=saml` and the server's token |
//! | `cas` "Library" | `/cas/login?service=<url>/_cas/<token>`: "Sign in" leads to `/_cas/<token>?ticket=…`, a page with nothing but `window.close()`; the next poll signs in | the same |
//! | `gitlab`, no label | as `keycloak` (`API_Gitlab_URL` is the server itself) | as `keycloak` |
//! | `departments`, a label of 60 letters | as `keycloak` | as `keycloak` |
//! | `unfinished` "Unfinished login", no client id | the app refuses to start it | the app starts it, `/oauth/unfinished` is a 404 |
//! | `hidden` "Hidden login" | `showButton` is false: never offered | the same |
//! | `popup` "Pop-up login", `loginStyle` `popup` | not there | the app opens the web app, as for "Sign in with browser" |
//!
//! The web app, `/home?loginClient=desktop`, in all three scenes:
//!
//! | | |
//! |---|---|
//! | "Sign in" | keeps a new session in `localStorage` and says "Welcome"; the script opens the token link and changes the address to `/home` 100 ms later |
//! | "Sign in with a pop-up" | `window.open` of `/oauth/popup`, which posts to its opener and closes; the opener then opens the token link and changes the address to `/home` at once. No session is kept, as in the real web app |
//! | "Sign in at another address" | opens a token link of `http://127.0.0.1:1`; no session is kept |
//! | With a session in `localStorage` | "Welcome" and the token link, without a tap, once the server says that the session is still good; one that was signed out is forgotten and the links are shown |
//! | Without `loginClient` | the same, but only a pop-up's or the other address's link is opened |
//! | `/oauth/popup`, opened by itself | a dead end: there is no opener to post to |
//! | The last pages of the modern OAuth and SAML logins | do not look at a stored session. By its source the real web app hands that one over there too (`useShareSessionWithOtherClients`), beside the login's own link; which comes first is not known, and the app ignores a token link while it waits for SAML |
//!
//! | What the server gave out | |
//! |---|---|
//! | Credentials of OAuth, SAML and CAS, a `loginCode` | good once; any other is refused as "No matching login attempt found", a poll before its time too |
//! | The token of a token link | that of the browser's session: a sign-out in the app ends both |
//! | `/__mock/answer` with `on=login` | holds and cuts these logins and polls too |
//! | `localStorage` | belongs to the address with its port: a new server has a browser that never signed in, also on the port of an earlier one, whose sessions it refuses |

use std::sync::{Arc, Mutex, PoisonError};

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::avatars::{self, Look};
use crate::changeable;
use crate::crew;
use crate::detailed;
use crate::files;
use crate::found;
use crate::keys::{self, Pair, first_pair};
use crate::login::{self, Factor, Guard, OldMail};
use crate::managed;
use crate::mock_rc::{MockRc, Reply, TOKEN, UID, fixture};
use crate::reading;
use crate::rows::{self, INES, LEO, MAYA, NILS, PRIYA, Row, SAM, TOMAS, User};
use crate::searched;
use crate::services;
use crate::threaded;
use crate::world::{OWN_EMOJI, Start, Status, World};

/// Fills a server; `None` for a scene without rows of its own.
type Setup = fn(&MockRc) -> Option<World>;

const SCENES: [(&str, Setup); 29] = [
    ("fixtures", |m| {
        fixtures(m);
        None
    }),
    ("demo", |m| Some(demo(m))),
    ("empty", |m| Some(empty(m))),
    ("wrong-password", |m| {
        wrong_password(m);
        None
    }),
    ("sign-in", |m| sign_in(m, Factor::None)),
    ("rooms", |m| {
        let statuses = vec![
            (PRIYA, Status::Online),
            (LEO, Status::Busy),
            (SAM, Status::Away),
        ];
        let world = workspace(m, rows::rooms(), statuses, vec![], false, None);
        with_form(m, &world, Factor::None);
        Some(world)
    }),
    ("many-rooms", |m| {
        let people = (1..=60).map(rows::person).collect();
        let world = workspace(m, rows::many_rooms(), vec![], people, true, None);
        with_form(m, &world, Factor::None);
        Some(world)
    }),
    ("reading", |m| {
        Some(with_history(m, reading::reading(&m.url()), vec![]))
    }),
    ("changes", |m| {
        let mut rows = reading::reading(&m.url());
        rows.extend(changeable::rooms(&m.url()));
        let world = with_history(m, rows, vec![]);
        may_change(m, &world);
        Some(world)
    }),
    ("threads", |m| Some(threads(m, vec![], vec![]))),
    ("people", |m| Some(people(m, vec![], vec![]))),
    ("find", |m| Some(find(m))),
    ("files", |m| Some(files(m, vec![], vec![]))),
    ("details", |m| Some(details(m, vec![], vec![]))),
    ("search", |m| Some(search(m))),
    ("manage", |m| Some(manage(m))),
    ("keys", |m| keys(m, Some(first_pair()))),
    ("keys-new", |m| keys(m, None)),
    ("keys-manage", |m| {
        let world = keys(m, Some(first_pair()))?;
        // The default of 8.9.1.
        world.allow(&[("edit-room", &["admin", "owner", "moderator"])]);
        Some(world)
    }),
    ("many-messages", |m| {
        Some(with_history(m, reading::many_messages(), vec![]))
    }),
    ("two-factor-app", |m| sign_in(m, Factor::App)),
    ("two-factor-mail", |m| {
        sign_in(m, Factor::Mail(OldMail::None))
    }),
    ("two-factor-mail-old", |m| {
        sign_in(m, Factor::Mail(OldMail::Valid))
    }),
    ("two-factor-mail-expired", |m| {
        sign_in(m, Factor::Mail(OldMail::Expired))
    }),
    ("two-factor-password", |m| sign_in(m, Factor::Password)),
    ("new-keys", new_keys),
    ("services", |m| with_services(m, false)),
    ("services-modern", |m| with_services(m, true)),
    ("services-only", |m| {
        let world = with_services(m, false);
        m.set_setting("Accounts_ShowFormLogin", json!(false));
        world
    }),
];

pub fn names() -> impl Iterator<Item = &'static str> {
    SCENES.iter().map(|(name, _)| *name)
}

/// A new server with the scene `name`; `None` when there is no such scene.
pub fn start(name: &str) -> Option<(MockRc, Option<World>)> {
    let (_, setup) = SCENES.iter().find(|(n, _)| *n == name)?;
    let mock = MockRc::start();
    let world = setup(&mock);
    Some((mock, world))
}

/// The mock's defaults, with every address of its login services on the mock.
fn fixtures(mock: &MockRc) {
    let mut answer: Value =
        serde_json::from_str(&fixture("settings_oauth.json")).unwrap_or_default();
    let services = answer["services"].as_array_mut().into_iter().flatten();
    for value in services.flat_map(|s| s.as_object_mut().into_iter().flatten()) {
        if let Some(url) = value.1.as_str().and_then(|v| url::Url::parse(v).ok())
            && matches!(url.scheme(), "http" | "https")
        {
            *value.1 = json!(format!("{}{}", mock.url(), url.path()));
        }
    }
    mock.route("GET", "/api/v1/settings.oauth", Reply::json(200, answer));
    mock.set_setting("Accounts_OAuth_Use_Modern_Flow", json!(true));
}

/// Signed in, no rooms.
fn empty(mock: &MockRc) -> World {
    fixtures(mock);
    let start = Start {
        me: rows::user(UID, "alice", "Alice"),
        record: serde_json::from_str(&fixture("me.json")).unwrap_or_default(),
        others: vec![LEO, PRIYA, TOMAS, INES, SAM],
        rows: vec![],
        statuses: vec![],
        looks: vec![],
        special_names: false,
        clock: None,
    };
    let world = World::install(mock, start);
    let state = world.clone();
    mock.route_fn("POST", "/api/v1/login", move |_| accept(TOKEN, &state));
    world
}

/// The first sign-in is refused, the next ones succeed.
fn wrong_password(mock: &MockRc) {
    fixtures(mock);
    mock.push_login(Reply::fixture(401, "login_unauthorized.json"));
}

/// [`demo`], whose login refuses the wrong password and asks for `factor`.
fn sign_in(mock: &MockRc, factor: Factor) -> Option<World> {
    let world = demo(mock);
    with_form(mock, &world, factor);
    Some(world)
}

fn with_form(mock: &MockRc, world: &World, factor: Factor) {
    guarded(mock, world, Guard::new(factor));
}

fn guarded(mock: &MockRc, world: &World, guard: Guard) {
    world.set_guard(guard.clone());
    let state = world.clone();
    login::install(mock, "maya", guard, None, move || {
        accept(&state.new_token(), &state)
    });
}

/// [`sign_in`] with LDAP and the login services.
fn with_services(mock: &MockRc, modern: bool) -> Option<World> {
    let world = demo(mock);
    let browser = Some(services::install(mock, modern));
    let guard = Guard::new(Factor::None);
    world.set_guard(guard.clone());
    let state = world.clone();
    login::install(mock, "maya", guard, browser, move || {
        accept(&state.new_token(), &state)
    });
    Some(world)
}

/// [`sign_in`] on a server with encryption, for a user without keys.
fn new_keys(mock: &MockRc) -> Option<World> {
    let world = sign_in(mock, Factor::None);
    mock.set_setting("E2E_Enable", json!(true));
    let ok = json!({"success": true});
    // `public_key` and `private_key`, as uploaded.
    let keys = Arc::new(Mutex::new(ok.clone()));
    let held = keys.clone();
    mock.route_fn("GET", "/api/v1/e2e.fetchMyKeys", move |_| {
        let keys = held.lock().unwrap_or_else(PoisonError::into_inner);
        Reply::json(200, keys.clone())
    });
    let done = ok.clone();
    mock.route_fn(
        "POST",
        "/api/v1/e2e.setUserPublicAndPrivateKeys",
        move |r| {
            let sent = r.json();
            let mut keys = keys.lock().unwrap_or_else(PoisonError::into_inner);
            if keys["private_key"].is_string() && sent["force"] != true {
                let error = "Keys already set [error-keys-already-set]";
                let details = json!({"method": "e2e.setUserPublicAndPrivateKeys"});
                let body = json!({"success": false, "error": error,
                              "errorType": "error-keys-already-set", "details": details});
                return Reply::json(400, body);
            }
            for name in ["public_key", "private_key"] {
                keys[name] = sent[name].clone();
            }
            Reply::json(200, done.clone())
        },
    );
    let path = "/api/v1/e2e.requestSubscriptionKeys";
    mock.route("POST", path, Reply::json(200, ok));
    world
}

/// Maya, in the shape of the fixtures.
fn maya(mock: &MockRc) -> Value {
    let mut me: Value = serde_json::from_str(&fixture("me.json")).unwrap_or_default();
    me["_id"] = json!(MAYA.id);
    me["username"] = json!(MAYA.username);
    me["name"] = json!(MAYA.name);
    me["email"] = json!("maya@demo.rustket.local");
    me["emails"] = json!([{"address": "maya@demo.rustket.local", "verified": true}]);
    me["avatarUrl"] = json!(format!("{}/avatar/maya", mock.url()));
    me
}

/// The answer of a login that succeeds.
fn accept(token: &str, world: &World) -> Reply {
    let me = world.me();
    let mut login: Value = serde_json::from_str(&fixture("login_success.json")).unwrap_or_default();
    login["data"]["userId"] = me["_id"].clone();
    login["data"]["authToken"] = json!(token);
    login["data"]["me"] = me;
    Reply::json(200, login)
}

fn demo(mock: &MockRc) -> World {
    workspace(mock, rows::demo(), statuses(), vec![], false, None)
}

/// Those of `demo`.
fn statuses() -> Vec<(User, Status)> {
    vec![(PRIYA, Status::Online), (LEO, Status::Away)]
}

/// `changes` with the room of `threaded.rs`, `rooms` and `people` more.
fn threads(mock: &MockRc, rooms: Vec<Row>, people: Vec<User>) -> World {
    let mut rows = reading::reading(&mock.url());
    rows.extend(changeable::rooms(&mock.url()));
    let room = threaded::room();
    rows.retain(|row| row.rid() != room.rid());
    rows.push(room);
    rows.extend(rooms);
    let world = with_history(mock, rows, people);
    may_change(mock, &world);
    mock.set_setting("Threads_enabled", json!(true));
    world
}

/// `threads` with the rooms of `crew.rs` and `rooms` more, the permissions of
/// the server's roles over people, Nils and `more` people.
fn people(mock: &MockRc, rooms: Vec<Row>, more: Vec<User>) -> World {
    let mut rows = crew::rooms();
    rows.extend(rooms);
    let mut others = vec![NILS];
    others.extend(more);
    let world = threads(mock, rows, others);
    // The defaults of 8.9.1, as in `may_change`.
    let moderators: &[&str] = &["admin", "owner", "moderator"];
    let owners: &[&str] = &["admin", "owner"];
    world.allow(&[
        ("set-owner", owners),
        ("set-moderator", owners),
        ("set-leader", owners),
        ("mute-user", moderators),
        ("remove-user", moderators),
        ("edit-team-member", moderators),
        ("create-d", &["admin", "user", "bot", "app"]),
        ("view-d-room", &["admin", "user", "bot", "app", "guest"]),
    ]);
    world
}

/// `people` with the rooms and people of `found.rs`, and the permissions of the
/// server's roles to look for rooms, join and make them and to mention everybody.
fn find(mock: &MockRc) -> World {
    let world = people(mock, found::rooms(), found::people());
    world.deactivate(&[found::EDWIN]);
    // The defaults of 8.9.1 too: `user` has no `view-joined-room`.
    let users: &[&str] = &["admin", "user", "bot", "app"];
    world.allow(&[
        ("create-c", users),
        ("create-p", users),
        ("mention-all", &["admin", "owner", "moderator", "user"]),
        ("mention-here", &["admin", "owner", "moderator", "user"]),
    ]);
    may_look(&world);
    world
}

/// The permissions of the server's roles to see a channel one is not in, find
/// it and join it.
fn may_look(world: &World) {
    world.allow(&[
        ("view-c-room", &["admin", "user", "bot", "app", "anonymous"]),
        (
            "view-outside-room",
            &["admin", "owner", "moderator", "user"],
        ),
        ("preview-c-room", &["admin", "user", "anonymous"]),
        ("view-joined-room", &["guest", "bot", "app", "anonymous"]),
        ("join-without-join-code", &["admin", "bot", "app"]),
    ]);
}

/// `people` with the rooms of `files.rs`, `rooms` and `more` people, what the server
/// holds for the former, and its settings for uploads.
fn files(mock: &MockRc, rooms: Vec<Row>, more: Vec<User>) -> World {
    let (mut rows, held) = files::rooms(&mock.url());
    rows.extend(rooms);
    let world = people(mock, rows, more);
    world.hold(held);
    for (id, value) in [
        ("FileUpload_Enabled", json!(true)),
        ("FileUpload_Enabled_Direct", json!(false)),
        ("FileUpload_MaxFileSize", json!(5 << 20)),
        ("FileUpload_MediaTypeWhiteList", json!("")),
        (
            "FileUpload_MediaTypeBlackList",
            json!("image/svg+xml,application/x-msdownload,application/x-msdos-program"),
        ),
    ] {
        mock.set_setting(id, value);
    }
    world
}

/// `files` with the rooms of `detailed.rs`, `rooms` and `more` people, and the
/// permissions of the server's roles to leave a room, look at it and join it
/// again.
fn details(mock: &MockRc, rooms: Vec<Row>, more: Vec<User>) -> World {
    let mut rows = detailed::rooms();
    rows.extend(rooms);
    let world = files(mock, rows, more);
    may_look(&world);
    // The defaults of 8.9.1.
    let users: &[&str] = &["admin", "user", "bot", "anonymous", "app"];
    world.allow(&[("leave-c", users), ("leave-p", users)]);
    world
}

/// `details` with the rooms of `searched.rs`, and the permissions of the
/// server's roles to see the rooms of a team.
fn search(mock: &MockRc) -> World {
    let (rooms, held) = searched::rooms();
    let world = details(mock, rooms, vec![]);
    world.hold(held);
    // The defaults of 8.9.1.
    world.allow(&[
        ("view-all-teams", &["admin"]),
        ("view-all-team-channels", &["admin", "owner"]),
    ]);
    world
}

/// `details` with the rooms and people of `managed.rs`, and the permissions
/// and settings of the server to change a room, its members and the own
/// account.
fn manage(mock: &MockRc) -> World {
    let world = details(mock, managed::rooms(), managed::people());
    world.vanish(&[managed::WANDA]);
    let there = managed::hands().into_iter().step_by(9);
    let there: Vec<_> = there.map(|user| (user, Status::Online)).collect();
    world.show(&there);
    world.describe(&managed::record());
    // The defaults of 8.9.1, but for `unarchive-room`: an owner has it here, as
    // an administrator may choose, or nobody could undo what they archived.
    let users: &[&str] = &["admin", "user", "bot", "app"];
    let moderators: &[&str] = &["admin", "owner", "moderator"];
    let owners: &[&str] = &["admin", "owner"];
    world.allow(&[
        ("edit-room", moderators),
        ("edit-room-avatar", moderators),
        ("edit-room-retention-policy", &["admin"]),
        ("view-room-administration", &["admin"]),
        ("set-readonly", owners),
        ("set-react-when-readonly", owners),
        ("archive-room", owners),
        ("unarchive-room", owners),
        ("create-c", users),
        ("create-p", users),
        ("delete-c", owners),
        ("delete-p", owners),
        ("delete-d", &["admin"]),
        ("create-team-channel", moderators),
        ("create-team-group", moderators),
        ("delete-team-channel", moderators),
        ("delete-team-group", moderators),
        ("add-user-to-joined-room", moderators),
        ("add-user-to-any-c-room", &["admin"]),
        ("add-user-to-any-p-room", &[]),
        ("create-invite-links", moderators),
        ("toggle-room-e2e-encryption", owners),
    ]);
    for id in [
        "Accounts_AllowUserProfileChange",
        "Accounts_AllowUsernameChange",
        "Accounts_AllowRealNameChange",
        "Accounts_AllowEmailChange",
        "Accounts_AllowPasswordChange",
        "Accounts_AllowUserAvatarChange",
        "Accounts_AllowUserStatusMessageChange",
        "Accounts_AllowDeleteOwnAccount",
        "Accounts_TwoFactorAuthentication_Enabled",
        "Accounts_Password_Policy_Enabled",
        "Accounts_Password_Policy_ForbidRepeatingCharacters",
        "Accounts_Password_Policy_AtLeastOneLowercase",
        "Accounts_Password_Policy_AtLeastOneUppercase",
        "Accounts_Password_Policy_AtLeastOneNumber",
        "Accounts_Password_Policy_AtLeastOneSpecialCharacter",
    ] {
        mock.set_setting(id, json!(true));
    }
    for (id, value) in [
        ("Accounts_Password_Policy_MinLength", 14),
        ("Accounts_Password_Policy_MaxLength", -1),
        ("Accounts_Password_Policy_ForbidRepeatingCharactersCount", 3),
    ] {
        mock.set_setting(id, json!(value));
    }
    world
}

/// `files` with encryption on, the rooms of `keys.rs` and the user's `pair`.
fn keys(mock: &MockRc, pair: Option<Pair>) -> Option<World> {
    // The room keys and texts are fixed: that they can be sealed is tested.
    let sealed = keys::rooms(&mock.url()).ok()?;
    let world = files(mock, sealed.rows, vec![]);
    world.hold(sealed.files);
    world.allow(&[("toggle-room-e2e-encryption", &["owner"])]);
    for (id, value) in [
        ("E2E_Enable", true),
        ("E2E_Allow_Unencrypted_Messages", false),
        ("E2E_Enable_Encrypt_Files", true),
        ("Accounts_TwoFactorAuthentication_Enabled", true),
    ] {
        mock.set_setting(id, json!(value));
    }
    world.install_keys(mock, pair, sealed.keys);
    Some(world)
}

/// The people of `demo` and `more` with other rows, on the clock of
/// `reading.rs`.
fn with_history(mock: &MockRc, rows: Vec<Row>, more: Vec<User>) -> World {
    let clock = DateTime::parse_from_rfc3339(reading::CLOCK).ok();
    let clock = clock.map(|at| at.to_utc());
    let world = workspace(mock, rows, statuses(), more, false, clock);
    with_form(mock, &world, Factor::None);
    world
}

/// The permissions of the server's roles over messages, a time limit for
/// editing and deleting, and an emoji of the workspace's own.
fn may_change(mock: &MockRc, world: &World) {
    // The defaults of 8.9.1 (`lib/authorization/constant/permissions.ts`).
    let moderators: &[&str] = &["admin", "owner", "moderator"];
    world.allow(&[
        ("edit-message", moderators),
        ("delete-message", moderators),
        ("pin-message", moderators),
        ("post-readonly", moderators),
        ("delete-own-message", &["admin", "user"]),
        ("force-delete-message", &["admin", "owner"]),
        ("bypass-time-limit-edit-and-delete", &["bot", "app"]),
    ]);
    for (id, value) in [
        ("Message_AllowEditing", json!(true)),
        ("Message_AllowDeleting", json!(true)),
        ("Message_AllowPinning", json!(true)),
        ("Message_AllowStarring", json!(true)),
        ("Message_ShowDeletedStatus", json!(false)),
        (
            "Message_AllowEditing_BlockEditInMinutes",
            json!(changeable::LIMIT),
        ),
        (
            "Message_AllowDeleting_BlockDeleteInMinutes",
            json!(changeable::LIMIT),
        ),
    ] {
        mock.set_setting(id, value);
    }
    let [name, alias] = OWN_EMOJI;
    let own = json!([{"_id": "demo-emoji", "name": name, "aliases": [alias], "extension": "png",
                      "etag": "demo-1", "_updatedAt": "2026-12-01T08:00:00.000Z"}]);
    let all = json!({"emojis": {"update": own, "remove": []}, "success": true});
    mock.route("GET", "/api/v1/emoji-custom.list", Reply::json(200, all));
    let picture = Reply::bytes(200, "image/png", avatars::PICTURE.to_vec());
    mock.route("GET", &format!("/emoji-custom/{name}.png"), picture);
}

/// Maya's workspace with these rows, the statuses of those who are not
/// offline, `more` people and a clock of its own.
fn workspace(
    mock: &MockRc,
    rows: Vec<Row>,
    statuses: Vec<(User, Status)>,
    more: Vec<User>,
    special_names: bool,
    clock: Option<DateTime<Utc>>,
) -> World {
    mock.set_user(&MAYA.id);
    // The one that every server knows.
    mock.drop_token(TOKEN);
    let server = mock.clone();
    mock.route_fn("POST", "/api/v1/logout", move |r| {
        server.drop_token(r.header("x-auth-token").unwrap_or_default());
        let message = "You've been logged out!";
        Reply::json(
            200,
            json!({"status": "success", "data": {"message": message}}),
        )
    });
    // Encryption is off, as on the dev server: the encrypted room is shown as
    // one, and no error about keys the mock does not have. Said, not left out:
    // the core takes a missing `E2E_Enable` as settings not loaded yet.
    for (id, value) in [
        ("E2E_Enable", json!(false)),
        ("Site_Name", json!("Rustket Demo")),
        ("Site_Url", json!(mock.url())),
        ("UI_Use_Real_Name", json!(true)),
        (
            "UI_Allow_room_names_with_special_chars",
            json!(special_names),
        ),
    ] {
        mock.set_setting(id, value);
    }

    let mut others = vec![LEO, PRIYA, TOMAS, INES, SAM];
    others.extend(more);
    let start = Start {
        me: MAYA,
        record: maya(mock),
        others,
        rows,
        statuses,
        looks: vec![(LEO, Look::Png), (SAM, Look::NotFound)],
        special_names,
        clock,
    };
    let world = World::install(mock, start);
    let state = world.clone();
    mock.route_fn("POST", "/api/v1/login", move |_| {
        accept(&state.new_token(), &state)
    });

    // The default would answer another workspace's sign-in buttons.
    let none = json!({"services": [], "success": true});
    mock.route("GET", "/api/v1/settings.oauth", Reply::json(200, none));
    world
}

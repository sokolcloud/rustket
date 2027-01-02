//! The mock Rocket.Chat of the facade tests as a program: tests in Swift or
//! Kotlin ask its control server for servers of their own (`control.rs`) with
//! a chosen content (`scenes.rs`). Loopback only.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

mod answers;
mod avatars;
mod changeable;
mod control;
mod crew;
mod detailed;
mod files;
mod found;
mod keys;
mod login;
mod managed;
#[path = "../../rustket-ffi/tests/support/mock_rc.rs"]
mod mock_rc;
mod pages;
mod push;
mod reading;
mod rows;
mod scenes;
mod searched;
mod services;
mod threaded;
mod world;

const HELP: &str = "\
rustket-mock-rc: a mock Rocket.Chat server on 127.0.0.1 for the mobile apps' tests.

It starts a control server on a free port, writes its address (one line) to the
standard output and runs until it is killed. It reads its answers from
crates/rocketchat/tests/fixtures of the checkout it was built in.

A started server stays until the program ends and holds about 4 open files: with
macOS's usual limit of 256 one run has room for about 60. Raise the limit
(ulimit -n) before it starts when the tests need more.

    POST /__mock/start?scene=<name>    a new server: {\"id\":1,\"url\":\"http://127.0.0.1:41234\",
                                       \"user\":\"…\",\"token\":\"…\"}: an id of its user and a token
                                       that is valid without a sign-in, for a link,
                                       until a session made from it signs out
                                       (revoke and force-logout end it too)
    GET  /__mock/requests?id=1         its REST requests: [{\"method\",\"path\",\"query\"}]
    GET  /__mock/sockets?id=1          its WebSockets: {\"opened\":1,\"live\":1}
    POST /__mock/kill?id=1             drop the live WebSockets
    POST /__mock/refuse?id=1&on=true   drop every new connection (on=false: accept again);
                                       to the app each reads as a lost answer
    POST /__mock/port?id=1&open=0      close the port and drop the live WebSockets: no
                                       connection can be made. open=1: the same port again.
                                       A request that is held goes on
    POST /__mock/revoke?id=1           no token of the user is valid any more
    POST /__mock/force-logout?id=1     the same, and the live sessions are told that the
                                       server ended them: once the app is online
    POST /__mock/answer?id=1&on=<what>&how=<how>
                                       how the server answers from now on:
        on   options    the login options (/api/info, settings.public, settings.oauth)
                        while nobody is signed in
             login      a login without a code, a browser's login and its polls too
             code       a login with a code
             mail       the request for a new code by mail
             me         /api/v1/me: whose the token of a link is; a session asks it too
             rooms      rooms.get and subscriptions.get, the first load and the later ones
             avatars    the pictures of people and rooms
             history    rooms.history, the pages of a room
             read       subscriptions.read and chat.readThread
             sync       chat.syncMessages: an open room after a reconnect, and when its
                        unread state is not explained by the messages the app has
             info       rooms.info
             message    chat.getMessage
             thread     chat.getThreadMessages, the replies of one thread
             threads    chat.getThreadsList, the threads of a room
             send       chat.sendMessage
             change     each of the following:
             react      chat.react
             edit       chat.update
             delete     chat.delete
             pin        chat.pinMessage and chat.unPinMessage
             star       chat.starMessage and chat.unStarMessage
             unread     subscriptions.unread
             follow     chat.followMessage and chat.unfollowMessage
                        What is set for one of these seven goes before what is set for
                        change, until it is ok again
             people     what the card of a person reads: users.info, channels.roles and
                        groups.roles; the lists of a room's members too
             roles      of these channels.roles and groups.roles alone; goes before people
             member     each of the following, which go before it as those of change do:
             role       giving and taking a role (channels.addOwner … groups.removeLeader)
             mute       rooms.muteUser and rooms.unmuteUser
             remove     channels.kick, groups.kick and teams.removeMember
             ignore     chat.ignoreUser
             block      im.blockUser, and the methods blockUser and unblockUser of a server
                        before 8.6 (see version). Alone it is the second half of a block:
                        the direct message is made and the person not blocked
             create     im.create, which makes the direct message with a person; not in
                        member
             hide       rooms.hide: the app hides the empty direct message that it made for
                        a block, once the person is blocked; not in member
             report     chat.reportMessage and moderation.reportUser
             file       the bytes of an uploaded file or its thumbnail (/file-upload/…)
             media      rooms.media, the first step of an upload: the bytes
             confirm    rooms.mediaConfirm, the second: the message
             fetch-keys the user's encryption keys (e2e.fetchMyKeys)
             save-keys  e2e.setUserPublicAndPrivateKeys: new keys, or another password
             reset-keys users.resetE2EKey
             room-keys  every other request of e2e.*, about the keys of rooms
             suggest    users.autocomplete and rooms.autocomplete.channelAndPrivate
             find       spotlight, people and rooms by a text
             directory  directory
             name       rooms.nameExists
             join       rooms.join
             new-room   channels.create and groups.create
             favorite   rooms.favorite
             leave      rooms.leave
             notify     rooms.saveNotification
             status     users.setStatus
             statuses   custom-user-status.list, the workspace's own statuses
             search     chat.search, and rocketchatSearch.search of the provider, which the
                        app asks when it searches every room
             provider   rocketchatSearch.getProvider; while it fails the app asks
                        chat.search
             pinned     chat.getPinnedMessages
             starred    chat.getStarredMessages
             mentioned  chat.getMentionedMessages
             room-files channels.files, groups.files and im.files
             discussions chat.getDiscussions
             team-rooms teams.listRooms
             invite     channels.invite and groups.invite, one request for each person
             invite-link      findOrCreateInvite
             room-settings    rooms.saveRoomSettings
             archive    rooms.changeArchivationState, both ways
             delete-room      rooms.delete
             reset-room-key   e2e.resetRoomKey; goes before room-keys
             profile    users.updateOwnBasicInfo: the fields, the address, the password
             avatar     users.setAvatar and users.resetAvatar
             policy     pw.getPolicy
             delete-account   users.deleteOwnAccount
                        &rid=<rid> with one of these but provider and team-rooms: only the
                        requests about this room, before what is set for all
        how  ok         as the scene does; also lets go what is held. For the writes (send,
                        the changes, member and its five, create, hide, report, media,
                        confirm, save-keys, reset-keys, room-keys, join, new-room,
                        favorite, leave, notify, status and the last ten but policy),
                        cut and lost end what is held under the same name too: its
                        connection breaks off, and what it did stays
             hold       the answer waits for ok (the request is listed at once, and has
                        its effect at once: a held read marks the room and tells the
                        sockets, a held send is in the room, a held change is done, and
                        echo says when the sockets hear); the app gives up after 60
                        seconds, so let it go before. A held reset-keys has deleted the
                        keys and ended every session: only its answer waits. A file: its length and the first
                        half of its bytes come, the last 10 KiB of a half over 64 KiB
                        in small pieces for as long as it is held, so that the app
                        counts nearly half; the rest waits for ok, and cut breaks it
                        off there
             cut        the connection breaks off without an answer
             not-found  a 404 that is not the API's; refused for history, where the
                        client then asks an older method, and for the writes but media,
                        confirm and the last ten
             error      a 500
             limit      the next request only: a 429 that asks for 2 seconds (by the
                        machine's clock); then ok. &after=<n>: n requests pass
                        before it
             lost       for the writes, people and roles only: the server does what it is
                        asked, and the connection breaks off without an answer
             refused    for the same only: a 400 with error-not-allowed
                   A write that comes in under cut, error, limit or refused does nothing.
    GET  /__mock/reads?id=1            the subscriptions.read and chat.readThread that the
                                       server handled, in order: {\"reads\":[{\"rid\",
                                       \"readThreads\",\"newest\",\"atMs\"}]}. newest: the id of
                                       the room's newest message then; atMs: when it came,
                                       by the machine's clock. The reading of a thread has
                                       \"tmid\" too, and its newest reply as newest. Not
                                       those cut, failed or limited
    GET  /__mock/sent?id=1             every chat.sendMessage that came in whole, in order:
                                       {\"sent\":[{\"rid\",\"id\",\"text\",\"stored\",\"atMs\"}]}.
                                       A reply has \"tmid\" and \"tshow\" too, as it was
                                       sent; tshow: the room shows it too.
                                       stored: whether this request put the message into
                                       the room: false for one cut, failed, limited or
                                       refused, and for an id that is there already.
                                       In the scenes of keys it has \"encrypted\" too, how
                                       it came, and \"plain\": readable into a room that was
                                       encrypted then. A sealed one has \"kid\", the id of its
                                       key, and \"opened\": true, with the opened text as text;
                                       false: the key does not open it; null: the mock does
                                       not have the key. \"current\": that key was the room's
                                       when it came. A walk checks both: an earlier key opens
                                       too, and nothing may go out under it. Plain is also a
                                       sealed one with anything readable beside its content
    GET  /__mock/changes?id=1          every request of answer's change that came in whole, in
                                       order: {\"changes\":[{\"what\",\"rid\",\"id\",\"done\",
                                       \"atMs\"}]}. what: the last part of the endpoint's name
                                       (react, update, delete, pinMessage, unPinMessage,
                                       starMessage, unStarMessage, unread, followMessage,
                                       unfollowMessage). id: the
                                       message, null for an unread with the room alone; rid:
                                       its room, null for an unknown message. done: false for
                                       one cut, failed, limited or refused, and for one that
                                       found nothing to change. A react that says so has
                                       \"on\", but not its emoji; an update instead of the text
                                       its \"length\" in UTF-16 units and its \"digest\": FNV-1a,
                                       64 bits, of its UTF-8 bytes in 16 hex digits. In the
                                       scenes of keys an update has what a send has there
                                       (encrypted, plain, kid, opened, current); a sealed one has its
                                       opened \"text\" too, with the length and digest of that
    GET  /__mock/members?id=1          every request of answer's member, create and hide that
                                       came in whole, in order: {\"members\":[{\"what\",
                                       \"rid\",\"user\",\"done\",\"atMs\"}]}. what: the last part of
                                       the endpoint's name (addOwner, removeOwner,
                                       addModerator, removeModerator, addLeader, removeLeader,
                                       muteUser, unmuteUser, kick, removeMember, ignoreUser,
                                       blockUser, unblockUser, create, hide). user: the id of
                                       the person, null for an unknown name and for hide.
                                       done: false for one cut, failed, limited or refused,
                                       and for one that found nothing to change. ignoreUser,
                                       blockUser and unblockUser have \"on\"; create has
                                       \"made\": true for a new room, and its rid only once it
                                       is done
    GET  /__mock/reports?id=1          every report that came in whole, in order:
                                       {\"reports\":[{\"what\",\"length\",\"done\",\"atMs\"}]}, of
                                       a message (what: message) with \"rid\" and \"id\", of a
                                       person (what: user) with \"user\". length: the
                                       characters of its words, which are not kept (Unicode
                                       code points, as the app counts them). done: the server
                                       took it
    GET  /__mock/joins?id=1            every rooms.join that came in whole, in order:
                                       {\"joins\":[{\"rid\",\"code\",\"done\",\"atMs\"}]}. code: none,
                                       right or wrong, null for one where the room asks for
                                       none; never the code itself. done: false for one cut,
                                       failed, limited or refused, and for a room that the
                                       user is in already
    GET  /__mock/made?id=1             every channels.create and groups.create that came in
                                       whole, in order: {\"made\":[{\"what\",\"rid\",\"name\",
                                       \"members\",\"readOnly\",\"encrypted\",\"topicLength\",
                                       \"done\",\"atMs\"}]}. what: channel or group; rid: null
                                       unless it was made; name and members (user names) as
                                       they were sent; topicLength: in Unicode code points
    GET  /__mock/writes?id=1           every rooms.favorite, rooms.leave,
                                       rooms.saveNotification, users.setStatus, and every
                                       request of invite to delete-account above but
                                       pw.getPolicy that came in whole, in order:
                                       {\"writes\":[{\"what\",\"rid\",\"value\",\"done\",
                                       \"atMs\"}]}. what: the request without what stands
                                       before its dot. value of favorite: true or false;
                                       null for leave; the settings as they were sent, one that
                                       no server knows too; of a
                                       status {\"status\",\"length\",\"expiresAtMs\"}, each null
                                       when it was not said, and length the UTF-16 units of
                                       the text, never the text. invite: {\"people\":1};
                                       findOrCreateInvite: {\"days\",\"maxUses\"};
                                       saveRoomSettings and updateOwnBasicInfo:
                                       {\"fields\",\"saved\"}, the names of the fields the
                                       request had and of those that were saved, also of
                                       one refused halfway (done: false then), the latter
                                       with \"factor\": totp, email, password or null, the
                                       method of a code; changeArchivationState: archive or
                                       unarchive; setAvatar: {\"bytes\"}; deleteOwnAccount:
                                       {\"relinquish\"}; the others null. Never a name, a
                                       text, an address, a password, its digest or a code.
                                       rid: null for what is no room's.
                                       done: false for one cut, failed, limited or refused
    GET  /__mock/searches?id=1         every chat.search and rocketchatSearch.search that
                                       came in whole, in order: {\"searches\":[{\"what\",
                                       \"rid\",\"offset\",\"length\",\"done\",\"atMs\"}]}. what:
                                       chat.search or provider; rid: null for a search of
                                       every room at once; offset: 0 for the provider's;
                                       length: the Unicode code points of the text, which
                                       stands nowhere, not in requests either. done: false
                                       for one cut, failed, limited or refused, and for one
                                       that the server never answers
    GET  /__mock/uploads?id=1          every rooms.media that came in whole with a file, in
                                       order, and what its confirm said: {\"uploads\":[{
                                       \"rid\",\"file\",\"size\",\"sha256\",
                                       \"sentMime\",\"mime\",\"nameLength\",
                                       \"tmid\",\"textLength\",\"captionLength\",
                                       \"confirms\",\"confirmed\",\"atMs\"}]}. file: the id it got, null for one cut,
                                       failed, limited or refused; sha256: of the file's
                                       bytes, in hex; sentMime: the type the app said;
                                       mime: the one the server keeps, by the name's
                                       extension where the app said
                                       application/octet-stream; the lengths in
                                       Unicode code points, never a name or a text;
                                       tmid: as the confirm said it;
                                       confirms: how many came for this file; confirmed:
                                       whether one of them made the message.
                                       In the scenes of keys also \"encrypted\", \"kid\",
                                       \"opened\" and \"current\" as in sent (current: both requests
                                       under the key of their time), \"plain\" and \"readable\":
                                       which of name, type, description and bytes came readable
                                       in the two requests; bytes: the file itself, also when
                                       there is no sealed content or no SHA-256 in it, since
                                       nothing says then that it is sealed. A sealed one has \"inside\", what is in it once
                                       opened: {\"name\",\"mime\",\"size\",\"sha256\",\"text\",
                                       \"description\"}; the size and sha256 beside it are of
                                       the bytes that came. opened: the opened bytes have the
                                       SHA-256 that the app says; false without one
    GET  /__mock/plain?id=1            what came readable into a room that was encrypted then,
                                       also what was refused: {\"sends\":0,\"edits\":0,
                                       \"files\":0}. A send or an edit counts once it came in
                                       whole, a file also when it broke off after a readable
                                       name, type or description. A file counts once. Always 0 but in
                                       the scenes of keys
    GET  /__mock/downloads?id=1        how often each file was asked for, by its id:
                                       {\"downloads\":[{\"file\",\"count\"}]}, those cut,
                                       held, failed and unknown too
    POST /__mock/echo?id=1&how=<how>   when the sockets hear of what the user sent or changed, also
                                       of what is done to a person:
        how  after      once its answer is written, let go or lost, as from the start
             before     at once; the answer comes 300 ms later, or when it is let go
             never      not at all; it is in rooms.history, chat.syncMessages and
                        chat.getMessage all the same
                   What holds when the message or change comes in counts for it.
    POST /__mock/setting?id=1&key=<key>&value=<value>
                                       a setting of the server, told to the sockets:
        key   Message_MaxAllowedSize                       the longest message, in UTF-16
                                                           units
              Message_AllowEditing, Message_AllowDeleting,
              Message_AllowPinning, Message_AllowStarring  true or false
              Message_ShowDeletedStatus                    true: a deleted message stays as
                                                           a row that says so
              Threads_enabled                              false: no thread can be read,
                                                           listed, followed or answered
              Message_AllowEditing_BlockEditInMinutes,
              Message_AllowDeleting_BlockDeleteInMinutes   how old a message may be; 0: any
                                                           age
              FileUpload_Enabled, FileUpload_Enabled_Direct  true or false: files at all,
                                                           files in direct messages
              FileUpload_MaxFileSize                       the largest file in bytes; -1:
                                                           any size, 0: none is taken
              FileUpload_MediaTypeWhiteList,
              FileUpload_MediaTypeBlackList                types with commas between them
                                                           (video/*); empty: no list
              FileUpload_Storage_Type                      FileSystem, as from the start, or
                                                           GridFS, the real server's
                                                           default: files come without their
                                                           length, since it compresses them.
                                                           The app hears nothing of it
              Favorite_Rooms                               false: the app offers no
                                                           favourites; the server takes them
                                                           all the same
              Accounts_AllowInvisibleStatusOption          false: nobody can set offline
              Accounts_AllowUserStatusMessageChange        false: a status has no text
              Accounts_AllowUserProfileChange,
              Accounts_AllowRealNameChange,
              Accounts_AllowUsernameChange,
              Accounts_AllowEmailChange,
              Accounts_AllowPasswordChange,
              Accounts_AllowUserAvatarChange               false: the user cannot change it
              Accounts_AllowDeleteOwnAccount               true in \"manage\" alone
              Accounts_Password_Policy_Enabled,
              Accounts_Password_Policy_ForbidRepeatingCharacters,
              Accounts_Password_Policy_AtLeastOneLowercase,
              Accounts_Password_Policy_AtLeastOneUppercase,
              Accounts_Password_Policy_AtLeastOneNumber,
              Accounts_Password_Policy_AtLeastOneSpecialCharacter
                                                           true or false: what a new
                                                           password needs
              Accounts_Password_Policy_MinLength,
              Accounts_Password_Policy_MaxLength,
              Accounts_Password_Policy_ForbidRepeatingCharactersCount
                                                           a number; -1: no limit
              Accounts_Password_History_Enabled            true: none of the last five
                                                           passwords. The app hears nothing
                                                           of it
              E2E_Enable                                   true or false: encryption at all
              E2E_Allow_Unencrypted_Messages               true: a readable text is taken in
                                                           an encrypted room
              E2E_Enable_Encrypt_Files                     false: a sealed file is refused
              Search.defaultProvider.GlobalSearchEnabled   true: the provider searches every
                                                           room with one request; false, as
                                                           from the start: room by room. The
                                                           app hears nothing of it and asks
                                                           once a session: set it before
                                                           the sign-in
              Message_AlwaysSearchRegExp                   true: every text is a pattern. The
                                                           app hears nothing of it
              Search.Provider                              defaultProvider or
                                                           chatpalProvider, as older servers
                                                           have it: the app then asks
                                                           chat.search. Before the sign-in,
                                                           too
    GET  /__mock/pushTokens?id=1       the devices' push tokens the server holds, the oldest
                                       registration first: {\"tokens\":[{\"user\",\"app\",
                                       \"kind\",\"token\"}]}. kind: apn or gcm; token: its first
                                       8 digits. One per token and app, for the login that
                                       registered last; it goes with that login
    POST /__mock/pushServer?id=1&state=<state>
                                       how the server sends notifications from now on:
        state  on          through a gateway of its own, as from the start: a signed-in
                           app registers its token
               off         not at all (Push_enable, told to the sockets)
               official    through Rocket.Chat's own gateway
               broken      every request about notifications is a 500
                   The app hears of official, broken and on at its next session. broken
                   shows as Failed only where something is to be registered: with
                   another token (not after official) or after a new sign-in; what was
                   Registered or OfficialGateway stays so in a new session.

The next controls, rooms to factor, change what the server holds and tell the live
sockets. They, reads, sent, changes, members, reports, uploads, downloads, plain, joins, made,
writes, searches and echo work in the scenes with rows of their own: all but \"fixtures\" and
\"wrong-password\"; keys and roomKey only in the scenes of keys: \"keys\", \"keys-new\"
and \"keys-manage\", which is \"keys\" where the owners and moderators of a group may edit it
(and so switch its encryption). Percent-encode the values.

    POST /__mock/rooms?id=1&do=message&rid=<rid>&from=<username>&text=<text>
                                       a message, the room's last one from now on:
                                       {\"id\":\"<message id>\"}. It counts
                                       in a direct message; a channel or group is only marked
                                       unread. &mention=me or &mention=all puts @<the user> or
                                       @all before the text, and it counts everywhere.
                                       The text is taken as it is, a paragraph for each
                                       line: no markup, no other mention, unlike the
                                       real server
                                       &at=2026-12-21T11:59:00Z: the time it shows
                                       (refused in \"reading\", \"changes\", \"threads\",
                                       \"people\", \"find\", \"files\", \"details\", \"search\",
                                       \"manage\",
                                       the scenes of keys and \"many-messages\", which have a clock
                                       of their own)
                                       In a room whose key the mock has, message, reply and
                                       edit seal the text; &plain=1 sends it readable
    POST /__mock/rooms?id=1&do=reply&rid=<rid>&tmid=<message id>&from=<username>&text=<text>
                                       a reply in the thread of this message, or of the one
                                       it is a reply to: {\"id\":\"<message id>\"}. &mention=
                                       as above. &shown=1: the room shows it too. Unread for
                                       the user only when they follow the thread, wrote the
                                       message or are mentioned; it never counts at the room.
                                       Refused while threads are off
    POST /__mock/rooms?id=1&do=edit&rid=<rid>&id=<message id>&text=<text>
                                       its author gives a message another text, taken as
                                       it is too; its mentions go. The first id is the
                                       server's, the second the message's
    POST /__mock/rooms?id=1&do=delete&rid=<rid>&id=<message id>
                                       its author deletes a message. One with replies stays
                                       as a row that says so; a reply is counted at its
                                       parent no more, and its thread is not unread any more
    POST /__mock/rooms?id=1&do=react&rid=<rid>&id=<message id>&from=<username>&emoji=<name>
                                       somebody else reacts to a message; &on=0: takes it
                                       back. The name without or with colons, of an emoji
                                       that the server knows: src/world/changes.rs lists
                                       them. Nothing changes when it is so already
    POST /__mock/rooms?id=1&do=typing&rid=<rid>&from=<username>&on=1|0
                                       somebody begins or stops typing; the app forgets
                                       it by itself after 15 seconds
    POST /__mock/rooms?id=1&do=read&rid=<rid>
                                       the user read the room and its threads elsewhere
    POST /__mock/rooms?id=1&do=unread&rid=<rid>&id=<message id>
                                       the user marked the room unread elsewhere, from this
                                       message of somebody else on. Nothing changes when it
                                       is unread already
    POST /__mock/rooms?id=1&do=state&rid=<rid>&<state>=1|0
                                       who may write into the room, one state at a time:
                                       ro, archived, muted (the user), encrypted (with the
                                       room's key where the mock has it, else with one that
                                       nobody has); in a direct message of two blocked
                                       (by the partner) and blocker (the user blocked the
                                       partner), but not archived or muted. An archived
                                       room leaves the room list. No line about it appears
                                       in the room, unlike the real server
    POST /__mock/rooms?id=1&do=remove&rid=<rid>
                                       the user is removed from a channel or group, which
                                       lives on
    POST /__mock/rooms?id=1&do=add&name=<name>
                                       a new channel with a message of Tomás: {\"rid\":\"…\"}
    POST /__mock/rooms?id=1&do=rename&rid=<rid>&name=<name>
                                       another name, which marks the room unread too
                                       (but for a discussion)
    POST /__mock/rooms?id=1&do=favorite&rid=<rid>&on=1|0
                                       the user's other client marks the room or not
    POST /__mock/rooms?id=1&do=leave&rid=<rid>
                                       the user leaves the room in another client. Refused
                                       for a direct message and for the room's last owner,
                                       but not for a permission
    POST /__mock/rooms?id=1&do=notify&rid=<rid>&<setting>=<value>
                                       the user's notification settings of the room, one or
                                       more: desktopNotifications, mobilePushNotifications,
                                       emailNotifications (all, mentions, nothing or
                                       default); disableNotifications, muteGroupMentions,
                                       hideUnreadStatus, hideMentionStatus (1 or 0);
                                       unreadAlert, audioNotificationValue (any text). The
                                       sockets hear of each by itself. Any other name or
                                       value is refused, and nothing is changed then
    POST /__mock/rooms?id=1&do=topic&rid=<rid>&text=<text>
    POST /__mock/rooms?id=1&do=private&rid=<rid>&on=1|0
    POST /__mock/rooms?id=1&do=invite&rid=<rid>&user=<username>
    POST /__mock/rooms?id=1&do=role&rid=<rid>&role=owner|moderator|leader&on=1|0
    POST /__mock/rooms?id=1&do=delete-room&rid=<rid>
                                       Tomás does it to a channel or group, with the
                                       server's line: another topic, private or public,
                                       somebody more, a role of the user's given or taken
                                       (not that of the last owner), and the room's end for
                                       everybody, with its discussions. For read-only and archived see do=state,
                                       for the name do=rename
    POST /__mock/own?id=1&do=name|username|nickname|bio|email|password&value=<value>
    POST /__mock/own?id=1&do=verified|no-password
                                       the user's own record, changed in another client: an
                                       empty nickname or bio clears it; a new address is not
                                       verified until do=verified; with a new password every
                                       login is refused from then on, and no socket closes.
                                       no-password: as somebody who signed up through
                                       another service: no password is right from then on,
                                       until password sets one
    POST /__mock/presence?id=1&user=<username>&status=online|away|busy|offline
                                       somebody's status. The signed-in user's status text
                                       and its end go with it, unless &text=<text> or
                                       &expires=<time, as 2026-12-21T12:30:00Z> is there: then
                                       it is as if another client of theirs had set all. An
                                       empty text= clears the text, without one the old text
                                       stays; without expires= the status has no end. As on
                                       the server, online without a text or with an empty one
                                       keeps neither text nor end. The end
                                       has to be ahead by the machine's clock, and nothing
                                       happens when it comes
    POST /__mock/avatar?id=1&user=<username>&how=letter|png|not-found
    POST /__mock/push?id=1&kind=<kind>&room=<rid>&from=<username>&text=<text>
                                       something happens in the room, and the answer is the
                                       notification that Rustket's push gateway makes of it
                                       for Apple, whole, for `simctl push`. Nothing is sent
                                       to anybody, and a token or pushServer changes nothing
        kind  message    a message, as rooms?do=message. Not in a direct message of more
                         than two; so for the others
              thread     a reply that the room does not show, in the thread of its newest
                         message, or of &tmid=<message id>, as in rooms?do=reply; in a
                         channel or group. The user follows the thread from then on
              encrypted  a message with a key nobody has, without text=
              idOnly     a message, and the notification names it alone, as a server does
                         that keeps texts to itself. &by=gateway: the room too, as the
                         gateway writes what is too large for Apple
              call       a video call rings, in a direct message; the room keeps nothing
                         of it. Without text=
              test       the administrator's test. Without room=, from= and text=
    POST /__mock/preference?id=1&key=alsoSendThreadToChannel&value=default|always|never
                                       what the user chose in another client for the box
                                       \"also send to the room\" of a thread: default, on for
                                       the first reply only. From the start it is not chosen,
                                       which is default too
    POST /__mock/version?id=1&value=<version>
                                       the version that /api/info names from now on, as 8.5.0;
                                       the app hears of it at its next session. Before 8.6 it
                                       blocks by the methods blockUser and unblockUser. The
                                       server itself stays as it is
    POST /__mock/roomKey?id=1&how=<how>&rid=<rid>
                                       the user gets the room's key, or without rid the key
                                       of every room that has one: {\"rooms\":[\"<rid>\"]},
                                       those that the user did not have
        how  offer      as from the client of another member: the app has to take it
             set        it is there at once
             change     another member gives this room a new key: {\"kid\":\"…\"}. The server
                        keeps the old one for the user, who waits for the new one until
                        the next offer or set. rid is needed
    POST /__mock/keys?id=1&do=password&value=<password>
                                       the user's keys have another password from now on; the
                                       app asks for it only where it does not hold the keys
    POST /__mock/keys?id=1&do=reset    the user has no keys any more: reset in another
                                       client, which ends every session
    POST /__mock/keys?id=1&do=pair     the same, and new keys were made there at once:
                                       {\"password\":\"…\"} opens them, and the rooms' keys are
                                       there for them
    POST /__mock/factor?id=1&value=none|password|app|mail
                                       what users.resetE2EKey, a new address and a new
                                       password ask the user for: nothing, the
                                       password (the SHA-256 of any but \"wrong\", until one
                                       was chosen), as from the
                                       start, a code of the app or one by mail (123456; only
                                       for a verified address). With
                                       app and mail a login asks for the code too

The password of the encryption keys in \"keys\" is: interop pass phrase words here
The join code of the channel \"greenhouse\" in \"find\" is: tulip-42

The words to search for in \"search\" (src/scenes.rs has the rooms):
    marrowick     66 messages of demo-boathouse
    copperwick    49 messages of 14 rooms: 30 of demo-boathouse, 6 of demo-noticeboard, 2 of
                  demo-dm-ines, 1 each of demo-storehouse, demo-forum-01, demo-guild and the
                  team's rooms 01 to 08
    tindleby      demo-boathouse-h395, on the newest page; quorley: h140, five pages back
    fennimore     the reply h382-r1 in the thread of h382
    pellowe       h386, edited; grindlow: h391, Maya's own; larkspire: h388, with emoji and
                  Hebrew; thrumble: h370, at the end of a text of over 1,000 characters
    file-desc:sedgeling, file-title:ormolute    h376 and h379, each a file without a text
    dunmallow     one room alone, demo-guild-forge-12
    wexcombe      demo-attic-h001, the readable message of an encrypted room
    hazelwort     2 messages of demo-lookout, a channel that Maya only looks at
    ironquill     demo-strongroom, which she may not read; zorrowby: nowhere

Scenes: src/scenes.rs says what each one holds; a start with an unknown name lists them.
Those whose name starts with \"services\" have login services, and the server has web pages
to sign in on: the web app at /home?loginClient=desktop and a page for each service. They
are plain HTML that a real browser can run; the texts of their links are in src/scenes.rs.
No login service and no page names an address outside 127.0.0.1; the captured
messages, rooms and profile of \"fixtures\", \"empty\" and \"wrong-password\" do, and the
messages of \"reading\", \"changes\", \"threads\", \"people\", \"find\", \"files\", \"details\",
\"search\", \"manage\" and those of keys (example.com and example.org), the rooms of
\"details\", \"search\" and \"manage\", and the second address of the user in \"manage\".

Options:
    --url-file <path>  write the address to this file too (renamed into place).
                       Delete a file of an earlier run before you start the
                       program: it is replaced only once the new server is up
    -h, --help         this text
";

fn main() -> ExitCode {
    let mut url_file = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--url-file") => match args.next() {
                Some(path) => url_file = Some(PathBuf::from(path)),
                None => return usage("--url-file needs a path"),
            },
            Some("-h" | "--help") => {
                print!("{HELP}");
                return ExitCode::SUCCESS;
            }
            _ => return usage(&format!("unknown argument {}", arg.display())),
        }
    }
    let line = format!("{}\n", control::start().url());
    if let Some(path) = url_file
        && let Err(e) = write_whole(&path, &line)
    {
        eprintln!("rustket-mock-rc: {}: {e}", path.display());
        return ExitCode::FAILURE;
    }
    let mut out = std::io::stdout();
    if let Err(e) = out.write_all(line.as_bytes()).and_then(|()| out.flush()) {
        eprintln!("rustket-mock-rc: standard output: {e}");
        return ExitCode::FAILURE;
    }
    // The servers run on threads of their own.
    loop {
        std::thread::park();
    }
}

fn usage(problem: &str) -> ExitCode {
    eprintln!("rustket-mock-rc: {problem}\n\n{HELP}");
    ExitCode::from(2)
}

/// Writes `path` under another name in its directory and renames it into
/// place: a reader never sees it half written.
fn write_whole(path: &Path, content: &str) -> std::io::Result<()> {
    let mut name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("not a file name"))?
        .to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let part = path.with_file_name(name);
    std::fs::write(&part, content)?;
    std::fs::rename(&part, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&part);
    })
}

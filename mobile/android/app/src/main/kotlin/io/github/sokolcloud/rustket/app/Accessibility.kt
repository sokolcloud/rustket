package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.AccountSnapshot
import io.github.sokolcloud.rustket.ffi.Connection
import io.github.sokolcloud.rustket.ffi.Delivery
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.LocalizedText
import io.github.sokolcloud.rustket.ffi.MessageBody
import io.github.sokolcloud.rustket.ffi.MessageRow
import io.github.sokolcloud.rustket.ffi.ReactionStub
import io.github.sokolcloud.rustket.ffi.SendAvailability
import io.github.sokolcloud.rustket.ffi.TimelineSnapshot
import java.text.BreakIterator
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/** Where a screen reader stands beside the stop it was sent to: at the [TOP] are the screen's first controls. */
enum class ReaderPlace { STOP, TOP, ELSEWHERE, NOWHERE }

/** What a screen reader is told, decided here (mobile/android/README.md, "Accessibility"). Nothing of it is ever logged. */
object SpokenRules {
    /**
     * Whether a screen reader that was sent to a stop is brought back to it from [place], where it stands
     * a moment later; null: not now, false: the person took it on. After a press [byKey] the input focus
     * may take it anywhere, after a touch only to the screen's top.
     */
    fun readerHeld(byKey: Boolean, place: ReaderPlace): Boolean? = when (place) {
        ReaderPlace.STOP -> null
        ReaderPlace.TOP -> true
        // In another window (the soft keyboard), or on its way.
        ReaderPlace.NOWHERE -> if (byKey) true else null
        ReaderPlace.ELSEWHERE -> byKey
    }

    /**
     * Whether a screen reader is put back where it stood before another window was in front; null: not
     * now, no place of it is [seen] yet. Not where it is there already ([kept]), a stop was [asked] for
     * meanwhile, or the person [touched] something since: the place is theirs then.
     */
    fun readerBack(seen: Boolean, kept: Boolean, asked: Boolean, touched: Boolean): Boolean? = when {
        asked || touched -> false
        !seen -> null
        else -> !kept
    }

    /** A field's hint once something is typed; while the field is empty its placeholder is read. */
    fun hint(text: CharSequence, hint: String): String? = hint.takeIf { text.isNotEmpty() }

    /** What is said of [text]: nothing for a blank one. */
    fun said(text: String): String? = text.trim().takeIf { it.isNotEmpty() }

    /**
     * What a message's row is read out with before its texts: who wrote it, and when where no
     * header says so ([grouped]). The header's name is a stop of its own ([nameStop]: its tap),
     * so that the row does not read it; a name without a tap is read with the row already. Null: nothing.
     */
    fun rowLabel(author: String, time: String, grouped: Boolean, nameStop: Boolean): String? =
        listOf(author.takeIf { grouped || nameStop }, time.takeIf { grouped })
            .mapNotNull { it?.trim()?.ifEmpty { null } }
            .joinToString(", ")
            .ifEmpty { null }

    /**
     * How a list search ended: [nothing] (the screen's own sentence) without a row; how many were
     * found once that is known (the server's [total], or no [more] after the [shown] ones), else
     * that the first ones are shown. [messages]: they are counted as messages. Null: not known
     * yet (a page whose rows were all left out, with more to come).
     */
    fun outcome(total: Long?, shown: Int, more: Boolean, nothing: LocalizedText, messages: Boolean = false): LocalizedText? {
        val count = total ?: shown.toLong().takeUnless { more }
        return when {
            shown == 0 && !more -> nothing
            count != null -> text(if (messages) "mobile.search_all.found" else "mobile.find.found", "count" to count)
            shown == 0 -> null
            else -> text("mobile.find.first", "count" to shown.toLong())
        }
    }

    /** [outcome] of a paged list as it is now; null while a page is asked, and for a failure, whose own line is live. */
    fun outcome(s: PagedState<*>, nothing: LocalizedText, messages: Boolean = false): LocalizedText? =
        if (!s.loaded || s.loading || s.error != null) null else outcome(s.total?.toLong(), s.hits.size, s.nextOffset != null, nothing, messages)

    /**
     * What a field with [error] says of it by itself. Nothing (it only is invalid) where the line under it
     * says it: the refusal of what was sent ([answer]), to which the reader goes, and any error where the
     * phone's voice, which reads a field's own, is not of the app's language ([sameVoice]).
     */
    fun fieldError(error: String?, answer: Boolean, sameVoice: Boolean): String? = error?.let { if (answer || !sameVoice) "" else it }

    /** A status text that was just set, after [status] (the word "Status"); a cleared one: the [presence] that is left. */
    fun statusSet(status: String, typed: String, presence: String?): String? = (said(typed) ?: presence)?.let { about(status, it) }

    /** The unread bar's line: its [title], and the [words] it shows where they are others. */
    fun unreadBar(title: String, words: String): String = if (words == title) title else menuTitle(title, words)

    /** A row's action that says of which room it is: [label] and the [room]'s name. */
    fun ofRoom(label: String, room: String): String = menuTitle(label, room)

    /** A call's card in one stop: its [title], the [second] line, and the [names] of those who joined that the card shows as faces. */
    fun callCard(title: String, second: String?, names: List<String>): String =
        (listOf(title, second.orEmpty()) + names).mapNotNull(::said).joinToString(", ")

    /** [what] happened to the thing called [name], whose name stands beside it on screen. */
    fun about(name: String, what: String): String = "$name: $what"

    /** The button to the newest message: what it does ([label]), and how many came below ([count], null: none). */
    fun jump(label: String, count: String?): String = listOfNotNull(label, count).joinToString(", ")

    /** Messages that failed to be sent ([FailedSaid]): one with its reason ([send]: the room's header now), several by their number, those that may have been sent apart. */
    fun notSent(rows: List<MessageRow>, send: SendAvailability?, resolve: (LocalizedText) -> String): String =
        if (rows.size == 1) {
            RowTexts.failed(rows.first().delivery, send, maybe = rows.first().maybeSent, lost = rows.first().lostWithApp).joinToString(": ", transform = resolve)
        } else {
            val (waiting, failed) = rows.partition { it.delivery is Delivery.Waiting }
            val (maybe, not) = failed.partition { it.maybeSent }
            listOf("mobile.room.not_sent_count" to not.size, "mobile.room.maybe_sent_count" to maybe.size, "mobile.room.waiting_count" to waiting.size)
                .filter { it.second > 0 }
                .joinToString(", ") { (key, n) -> resolve(text(key, "count" to n.toString())) }
        }

    /** The name of a message's menu: [label] and whose message it is. */
    fun menuTitle(label: String, author: String): String = listOf(label, author.trim()).filter { it.isNotEmpty() }.joinToString(", ")

    /**
     * What is said of a message the screen went to, or that the user showed: its [author], then
     * [instead] when given (the line of a collapsed row), else its text; a body that is no text
     * by its placeholder (of [words]); without any text the first attachment, by its caption, its name or its
     * kind. A spoiler is said as [spoiler], never its text (null: the user revealed it); a time
     * as [formatTime] gives it.
     */
    fun shownRow(
        author: String,
        instead: String?,
        body: MessageBody,
        blocks: List<RichBlock>?,
        attachments: List<AttachmentNode>,
        spoiler: String?,
        words: HiddenWords,
        formatTime: (Long) -> String,
        resolve: (LocalizedText) -> String,
    ): String {
        fun spokenOf(b: List<RichBlock>?): String? = b.orEmpty().joinToString(" ") { block ->
            if (spoiler == null) RichRules.spokenShown(block.runs, formatTime) else RichRules.spokenHidden(block.runs, spoiler, formatTime)
        }.let(::said)
        val what = instead ?: when (body) {
            is MessageBody.System -> resolve(body.text)
            is MessageBody.Encrypted, MessageBody.Removed -> RowTexts.placeholder(body, words)?.let(resolve)
            is MessageBody.Rich -> spokenOf(blocks) ?: attachments.firstNotNullOfOrNull { attachment(it, ::spokenOf, resolve) }
        }
        return listOfNotNull(said(author), what?.let(::said)).joinToString(": ")
    }

    private fun attachment(node: AttachmentNode, words: (List<RichBlock>?) -> String?, resolve: (LocalizedText) -> String): String? = when (val s = node.shown) {
        is Shown.Picture -> words(s.caption) ?: s.name ?: resolve(text("preview.image"))
        is Shown.FileCard -> words(s.caption) ?: s.name ?: resolve(
            text(
                when (s.kind) {
                    FileKind.AUDIO -> "preview.audio"
                    FileKind.VIDEO -> "preview.video"
                    FileKind.OTHER -> "preview.file"
                },
            ),
        )
        is Shown.Quote -> s.author?.let { resolve(text("room_composer.quoting", "user" to it)) } ?: resolve(text("room_composer.format.quote"))
        is Shown.Card -> s.title ?: s.author ?: words(s.text)
        is Shown.LinkPreview -> s.title ?: s.site ?: s.description
        Shown.Removed -> resolve(text("room_render.file_removed"))
        null -> null
    } ?: node.children.firstNotNullOfOrNull { attachment(it, words, resolve) }

    /** The user's own reaction [emoji] among [reactions], as a tap on it in the menu or the picker gives it; null: not there. */
    fun ownReaction(emoji: String, reactions: List<ReactionStub>): ReactionStub? =
        QuickRules.row(listOf(emoji), reactions).first().givenKey?.let { key -> reactions.firstOrNull { it.mine && it.key == key } }

    /** A chosen sort's state: that it is chosen, and its [order]. */
    fun chosenOrder(chosen: String, order: String): String = menuTitle(chosen, order)

    /**
     * What a screen reader says when [screen] opens (its pane's title): what its bar shows, or its
     * own sentence where the bar shows only the workspace. Two screens that can follow each other
     * never have the same one: it would not be said again. Null: the name is not known yet, or the
     * screen is not the shell's. [placeholder]: two panes, and no room is open beside the list.
     */
    fun paneTitle(screen: Screen, names: PaneNames, placeholder: Boolean = false, resolve: (LocalizedText) -> String): String? {
        fun of(label: String, name: String?): String? = name?.let(::said)?.let { ofRoom(resolve(text(label)), it) }
        return when (screen) {
            Screen.Starting -> resolve(text("mobile.app.starting"))
            is Screen.StartFailed -> resolve(screen.error)
            is Screen.AddServer -> resolve(text("add_server.title"))
            is Screen.Restoring -> resolve(text("mobile.account.restoring"))
            is Screen.WaitingForSecrets -> resolve(text("mobile.account.waiting_secrets"))
            is Screen.Login -> names.site?.let(::said)?.let { resolve(text("login.title", "site" to it)) }
            is Screen.Home -> if (placeholder) resolve(text("mobile.panes.choose_room")) else of("room_composer.ac.rooms", names.workspace)
            is Screen.Room -> names.room
            // Not the title alone: the room that opens has it too.
            is Screen.Opening -> ofRoom(resolve(text("mobile.find.opening")), screen.opening.title)
            is Screen.Directory -> resolve(text("directory.title"))
            is Screen.SearchAll -> resolve(text("search.hint_title"))
            is Screen.New -> resolve(NewRules.title(screen.kind))
            is Screen.ThreadList -> of("room_header.threads", names.room)
            is Screen.Search -> of("room_header.search", names.room)
            // Without the members' number: it comes later and would be said as another title.
            is Screen.Panel -> DetailsRules.listTitle(screen.kind)?.let(resolve)
            is Screen.Thread -> names.thread?.let(resolve)
            is Screen.Account -> of("account.title", names.workspace)
            is Screen.AppSettings -> resolve(text("settings.title"))
            is Screen.Profile -> resolve(text("account.profile"))
            is Screen.Notices -> resolve(text("legal.third_party"))
            is Screen.Viewer -> screen.media.name?.let(::said) ?: resolve(text("preview.image"))
            is Screen.Video -> screen.media.name?.let(::said) ?: resolve(text("preview.video"))
            is Screen.SelectText -> selectTitle(screen.text, resolve)
            is Screen.Pick -> resolve(PickRules.title(screen.pick))
            is Screen.Failed -> resolve(failed(screen.error))
            Screen.Terms -> resolve(text("legal.terms_title"))
            is Screen.AgeClosed -> resolve(AgeTexts.title(screen.why))
            Screen.Diagnostics -> null
        }?.let(::said)
    }

    /** The title of [text]'s page as a screen reader hears it: what it is for and whose message it is. */
    fun selectTitle(text: OpenText, resolve: (LocalizedText) -> String): String =
        menuTitle(resolve(text("mobile.room.select_text_title")), text.author)

    /** The sentence of an account that stopped after an error: its screen's line and its title. */
    fun failed(error: ErrorInfo): LocalizedText = text("mobile.account.failed", "error" to ErrorText.of(error))

    /** What a person has to know of the account's connection. */
    fun connectionKind(snapshot: AccountSnapshot): ConnectionKind = when {
        // Suspended, signed out, restoring: no session is expected, and the screen says so.
        snapshot.phase != AccountPhase.SignedIn -> ConnectionKind.QUIET
        else -> when (snapshot.connection) {
            Connection.Online -> ConnectionKind.ONLINE
            Connection.Connecting -> ConnectionKind.CONNECTING
            Connection.Offline, is Connection.Reconnecting -> ConnectionKind.LOST
            is Connection.Failed -> ConnectionKind.FAILED
        }
    }

    /** The sentence of [connectionKind]: attempts and seconds are never in it. Null: nothing is said. */
    fun connectionText(snapshot: AccountSnapshot): LocalizedText? = when (connectionKind(snapshot)) {
        ConnectionKind.ONLINE -> text("mobile.connection.online")
        ConnectionKind.CONNECTING -> text("connection.connecting")
        ConnectionKind.LOST -> text("mobile.connection.lost")
        ConnectionKind.FAILED -> StatusText.connection(snapshot.phase, snapshot.connection, 0).text
        ConnectionKind.QUIET -> null
    }

    /** Whether a failure is said: it was not there [before] and is [after]; one that is there when it is first seen ([before] null) is not. */
    fun failedNow(before: Boolean?, after: Boolean): Boolean = before == false && after
}

/** The names a pane's title is made of ([SpokenRules.paneTitle]); null: not known (yet). [site]: the server's own name for the sign-in. */
data class PaneNames(val workspace: String? = null, val site: String? = null, val room: String? = null, val thread: LocalizedText? = null)

/** The connection as it is said ([SpokenRules.connectionKind]). */
enum class ConnectionKind { ONLINE, CONNECTING, LOST, FAILED, QUIET }

/**
 * What a person was told of an account's connection, kept with the account (a rotation says
 * nothing again). A state is offered to [next] once its [key] held for [Key.waitMs]. Main thread.
 */
class ConnectionSaid {
    /** While it stays equal the wait goes on. [waitMs] null: nothing is judged. Each of the [taps] starts a wait anew. */
    data class Key(val kind: ConnectionKind, val text: LocalizedText?, val waitMs: Long?, val taps: Int)

    /** How far the try of a tap on "Retry" is; [ENDED]: its outcome is not judged yet. */
    private enum class Asked { NO, TAPPED, RUNS, ENDED }

    /** The last thing said that is not over; null: connected, as far as the person knows. */
    private var told: Pair<ConnectionKind, LocalizedText?>? = null

    private var asked = Asked.NO
    private val tapsFlow = MutableStateFlow(0)

    /** The taps on "Retry" so far: the state after one is judged again, also when it never changed. */
    val taps: StateFlow<Int> = tapsFlow.asStateFlow()

    /** "Retry" was tapped, and "Connecting…" said for it. */
    fun tapped() {
        told = ConnectionKind.CONNECTING to null
        asked = Asked.TAPPED
        tapsFlow.update { it + 1 }
    }

    /**
     * What [snapshot] is for the voice; asked for each state as it comes, the same one gives the
     * same answer. It waits as long as the strip. After a tap nothing is judged while the try
     * runs, and its end is said after a moment. Nor before the first repeat after a loss, whose
     * begin starts the wait: most losses heal in it.
     */
    fun key(snapshot: AccountSnapshot): Key {
        val lost = (snapshot.connection as? Connection.Reconnecting)?.takeIf { snapshot.phase == AccountPhase.SignedIn }
        val runs = lost != null && lost.retryInMs == null
        if (runs && asked == Asked.TAPPED) asked = Asked.RUNS
        if (!runs && asked == Asked.RUNS) asked = Asked.ENDED
        val kind = SpokenRules.connectionKind(snapshot)
        val delayMs = ListRules.stripDelayMs(snapshot)
        val first = asked == Asked.NO && lost != null && lost.attempt <= 1u
        val waitMs = when {
            kind == ConnectionKind.ONLINE -> delayMs
            asked == Asked.RUNS || first && !runs -> null
            asked != Asked.NO -> maxOf(delayMs, ListRules.QUIET_STRIP_MS)
            else -> delayMs
        }
        return Key(kind, SpokenRules.connectionText(snapshot), waitMs, tapsFlow.value)
    }

    /** [key] held as long as it must (a failure's sentence differs by its reason): whether to say it. */
    fun next(key: Key): Boolean {
        val (kind, text) = key
        // Paused: what was said still stands when the app comes back.
        if (kind == ConnectionKind.QUIET) return false
        asked = Asked.NO
        val before = told
        if (kind == ConnectionKind.ONLINE) {
            told = null
            return before != null
        }
        val same = before?.first == kind && (kind != ConnectionKind.FAILED || before.second == text)
        // A lost connection is tried again by itself every few seconds: still lost.
        if (same || kind == ConnectionKind.CONNECTING && before?.first == ConnectionKind.LOST) return false
        told = kind to text
        return true
    }
}

/**
 * The room the list comes back from, for the keyboard's focus: one pane only (beside the list the
 * row never left). Main thread.
 */
class LastRoom {
    private var room: OpenRoom? = null

    /** [screen] is shown. Whatever is neither the list nor over a room ends the way back. */
    fun seen(screen: Screen, twoPanes: Boolean) {
        val now = if (screen is Screen.Home) room else of(screen)
        room = now.takeUnless { twoPanes }
    }

    /** The room to go back to in the list of [serverId], once. */
    fun take(serverId: String): String? = room?.takeIf { it.serverId == serverId }?.rid.also { room = null }

    companion object {
        /** The room of [screen] or under it; null: it belongs to none. */
        fun of(screen: Screen): OpenRoom? = when (screen) {
            is Screen.Room -> OpenRoom(screen.serverId, screen.rid)
            is Screen.Thread -> screen.key.room
            is Screen.ThreadList -> screen.key.room
            is Screen.Search -> screen.room
            is Screen.Panel -> screen.room
            is Screen.Viewer -> screen.media.room
            is Screen.Video -> screen.media.room
            is Screen.SelectText -> screen.text.room
            is Screen.Pick -> screen.pick.room
            else -> null
        }
    }
}

/**
 * The picture or video the viewer or the player showed, for a screen reader: it goes back to the
 * card that opened it ([OpenMedia.card]; a message and its quote show the same picture). When the viewer went on
 * to a picture that is not on screen, to the one it was opened from ([takeFirst]). So does the
 * message whose text was on its page ([takeRow]). Main thread.
 */
class LastMedia {
    private var url: String? = null
    private var card: String? = null

    /** What the viewer was opened with. */
    private var first: OpenMedia? = null
    private var open = false

    /** The message of the text's page or of the page that picks a room: its room, its thread and its id. */
    private var row: Triple<OpenRoom, OpenThread?, String>? = null

    /** [screen] is shown. */
    fun seen(screen: Screen) {
        val media = when (screen) {
            is Screen.SelectText -> {
                row = Triple(screen.text.room, screen.text.thread, screen.text.id)
                return
            }
            is Screen.Pick -> {
                val room = screen.pick.room ?: return
                row = Triple(room, screen.pick.thread, screen.pick.quote?.id ?: return)
                return
            }
            is Screen.Viewer -> screen.media
            is Screen.Video -> screen.media
            else -> {
                open = false
                return
            }
        }
        if (!open) first = media
        open = true
        url = media.url
        card = media.card
    }

    /** Whether it was [url], and no card took it yet. */
    fun isOf(url: String): Boolean = this.url == url

    /** Whether [card] of [url] is the one to go back to; null: any card of it, the first that asks. */
    fun take(url: String, card: String? = null): Boolean =
        (isOf(url) && (card == null || this.card == null || this.card == card)).also { if (it) forget() }

    /** Whether the viewer was opened with [url]'s picture and went on from it, and no card took the place yet. */
    fun began(url: String): Boolean = this.url != null && this.url != url && first?.url == url

    /** Whether [card] of [url] is the one it was opened from: asked once the cards of the picture shown last had their time. */
    fun takeFirst(url: String, card: String? = null): Boolean =
        (began(url) && (card == null || first?.card == null || first?.card == card)).also { if (it) forget() }

    /** The message of [room] or its [thread] whose text was on its page, once. */
    fun takeRow(room: OpenRoom, thread: OpenThread?): String? = row?.takeIf { it.first == room && it.second == thread }?.third?.also { row = null }

    /** The screen under it is there: a card that scrolls in later takes nothing. */
    fun forget() {
        row = null
        url = null
        card = null
        first = null
    }
}

/**
 * When a card's failure is said ([SpokenRules.failedNow]), once each. A second failure right after
 * a try may never show anything in between (the states are conflated), so a try of the user's
 * ([tried]) counts as "not failed".
 */
class FailureWatch(private var tries: Int = 0) {
    private var failed: Boolean? = null

    /** [now]: how often the user tried so far; true when that is a new try. */
    fun tried(now: Int): Boolean {
        if (now == tries) return false
        tries = now
        if (failed == true) failed = false
        return true
    }

    /** The card shows a failure now, or none; whether to say it. */
    fun next(now: Boolean): Boolean {
        val say = SpokenRules.failedNow(failed, now)
        failed = now
        return say
    }
}

/**
 * Which card says a failure when several show the same file (a message and a quote of it): the one
 * where it was last tried ([tried]), once a try; another that shows it once that one is [gone] (a
 * rotation). A failure nobody tried for here is not said. Main thread.
 */
class FailureVoices {
    /** A try whose failure was not said; [card] null: it is gone. */
    private class Try(var card: FailureWatch?)

    /** By the file's server and address. */
    private val tries = HashMap<Pair<String, String>, Try>()

    fun tried(ref: FileRef, card: FailureWatch) {
        tries[ref.serverId to ref.url] = Try(card)
    }

    fun gone(ref: FileRef, card: FailureWatch) {
        tries[ref.serverId to ref.url]?.let { if (it.card === card) it.card = null }
    }

    /** Whether [card] says the failure of [ref] that it shows now. */
    fun take(ref: FileRef, card: FailureWatch): Boolean {
        val key = ref.serverId to ref.url
        val t = tries[key] ?: return false
        if (t.card != null && t.card !== card) return false
        tries.remove(key)
        return true
    }
}

/**
 * When a list search's outcome is said ([SpokenRules.outcome]): once for each text or filter the
 * person changed ([key]); not for what the screen opened with ([key], [query]), a further page or
 * the same list asked again. A list without a [query] (null) is always its key's own.
 */
class OutcomeWatch(private var key: Any?, private var query: Long?) {
    private var due = false

    /** The query of the answer that belonged to the key before: its rows may still show under a new key. */
    private var old = query

    /** The list is of [key] now, its [query] with an outcome when [known]: whether to say it. */
    fun next(key: Any?, query: Long?, known: Boolean): Boolean {
        if (key != this.key) {
            this.key = key
            old = this.query
            due = true
        }
        this.query = query
        if (!due || !known || query != null && query == old) return false
        due = false
        return true
    }
}

/**
 * How many messages of others arrived since the last time that was said, kept with the list's
 * memory ([ListMemory]: a rotation keeps it, a new timeline starts anew). The first timeline with
 * its first page in only sets the mark; older pages above the mark never count. Main thread.
 */
class ArrivalsSaid {
    /** The newest sent row counted so far; null: there was none. */
    private var mark: String? = null
    private var started = false

    /** Without a [mark]: the room was empty, so whatever comes is new. */
    private var empty = false
    private var due = 0
    private var saidAt: Long? = null

    fun seen(t: TimelineSnapshot) {
        // Saved rows and what comes before the first page are no arrivals.
        if (t.savedRows || !t.firstPageLoaded) return
        val from = when (val m = mark) {
            null -> if (empty) 0 else t.rows.size
            // The marked row is gone (deleted): a new mark, in silence.
            else -> t.rows.indexOfLast { it.id == m }.let { if (it < 0) t.rows.size else it + 1 }
        }
        if (started) due += t.rows.drop(from).count { !it.author.isMe && it.delivery == Delivery.Sent }
        started = true
        mark = t.rows.lastOrNull { it.delivery == Delivery.Sent }?.id
        empty = mark == null && !t.hasMoreBefore
    }

    /** How long until what is due may be said, at most every [EVERY_MS]; null: nothing is. */
    fun waitMs(now: Long): Long? =
        if (due == 0) null else saidAt?.let { (it + EVERY_MS - now).coerceIn(0, EVERY_MS) } ?: 0

    /** The number to say [now]; it counts as said. */
    fun take(now: Long): Int {
        saidAt = now
        return due.also { due = 0 }
    }

    companion object {
        const val EVERY_MS = 5_000L
    }
}

/**
 * The messages whose sending failed and was not said yet, kept with the room's session (a
 * rotation keeps it). A failure counts also when the row was never seen on its way (offline a
 * send fails in milliseconds, and the timelines in between are skipped): what is failed and not
 * known as failed. One that waits to be sent by itself is said once, however often it is tried.
 * The first timeline only fills what is known. [next] on the main thread.
 */
class FailedSaid {
    /** The place of a timeline in its room's changes. */
    data class At(val epoch: ULong, val version: ULong)

    /** A retry the facade took: the timeline before it and the one that shows its start (or its end already). */
    data class Retry(val before: At, val after: At)

    /** The failures known, and the timeline each was first seen in. */
    private var known: Map<String, At>? = null
    /** The rows that waited: said, and never again. */
    private var waited: Set<String> = emptySet()
    private val retryFlow = MutableStateFlow<Map<String, Retry>>(emptyMap())

    /** The retries not judged yet: [next] is asked again when one comes (its failure may be on screen already). */
    val retries: StateFlow<Map<String, Retry>> = retryFlow.asStateFlow()

    /** The facade took a retry of row [id]: from timeline [after] on a failure is a new one. */
    fun retried(id: String, before: TimelineSnapshot, after: TimelineSnapshot) =
        retryFlow.update { it + (id to Retry(at(before), at(after))) }

    /** The rows of [t] whose failure is to be said now. */
    fun next(t: TimelineSnapshot): List<MessageRow> {
        val now = at(t)
        val old = known
        val judged = retryFlow.value.filterValues { it.after.epoch != now.epoch || now.version >= it.after.version }
        val failed = t.rows.filter { it.delivery is Delivery.Failed }
        val new = if (old == null) {
            emptyList()
        } else {
            failed.filter { row ->
                val since = old[row.id]
                val retry = judged[row.id]
                // Failed before the retry and failed after it: again. One said since is not.
                since == null || retry != null && retry.after.epoch == now.epoch && since.epoch == retry.before.epoch && since.version <= retry.before.version
            }
        }
        // A row that is only gone for now (a timeline that loads anew) stays known.
        val on = t.rows.mapTo(HashSet()) { it.id }
        val said = if (old == null) failed else new
        known = old.orEmpty().filterKeys { id -> id !in on || failed.any { it.id == id } } + said.associate { it.id to now }
        val waiting = t.rows.filter { it.delivery is Delivery.Waiting }
        val newlyWaiting = if (old == null) emptyList() else waiting.filter { it.id !in waited }
        waited = waited + waiting.map { it.id }
        if (judged.isNotEmpty()) retryFlow.update { all -> all.filterNot { (id, r) -> judged[id] == r } }
        return new + newlyWaiting
    }

    private fun at(t: TimelineSnapshot) = At(t.epoch, t.version)
}

/** A key that opens a message's menu ([MenuKeys]). */
enum class MenuKey {
    /** Enter, the number pad's, the D-pad's centre: a link or a button inside the row has its own. */
    OPEN,

    /** The menu key: also from inside the row. */
    MENU,
}

/** The keys of one message's row: its menu opens when a key goes up that went down here. */
class MenuKeys {
    private var held: MenuKey? = null

    /** [key] went down; [own]: the row itself has the focus. Whether the row takes it. */
    fun down(key: MenuKey, own: Boolean): Boolean {
        val takes = key == MenuKey.MENU || own
        held = key.takeIf { takes }
        return takes
    }

    /** [key] went up: whether the menu opens. */
    fun up(key: MenuKey, own: Boolean): Boolean {
        val opens = held == key && (key == MenuKey.MENU || own)
        held = null
        return opens
    }

    /** The focus left the row. */
    fun left() {
        held = null
    }
}

/** Texts that are cut at the usual font size and get more room at a larger one. */
object LargeFont {
    /** Whether a line's parts may go under each other. */
    fun wraps(scale: Float): Boolean = scale > 1f

    /** The lines of a name that is one line at the usual size. */
    fun lines(scale: Float): Int = if (wraps(scale)) 2 else 1

    /** The lines of a room's name in its bar and in the room list, which grow with them. */
    fun titleLines(scale: Float): Int = if (scale >= 1.5f) 2 else 1

    /** Whether a room's time stands beside its preview, so that its name has the whole line. */
    fun timeBelow(scale: Float): Boolean = titleLines(scale) > 1

    /** Whether a line of [text] that is not the last ([ends]: where each ends) ends where no line may, inside a word. */
    fun breaksWord(text: String, ends: List<Int>): Boolean =
        BreakIterator.getLineInstance().run {
            setText(text)
            ends.any { it in 1 until text.length && !isBoundary(it) }
        }

    /** The lines of the connection strip's sentence. */
    fun stripLines(scale: Float): Int = if (wraps(scale)) 4 else 2

    /** The lines of the title above an encrypted room's messages. */
    fun keyTitleLines(scale: Float, windowHeightDp: Int): Int = if (windowHeightDp < QuoteBars.LOW_WINDOW_DP) 1 else lines(scale)

    /** The lines of the sentence under it: the longest is whole, but for a long name in it; a low window keeps its height for a message. */
    fun keyLines(scale: Float, windowHeightDp: Int): Int = when {
        windowHeightDp < QuoteBars.LOW_WINDOW_DP -> if (scale >= 1.5f) 1 else 2
        wraps(scale) -> 6
        else -> 3
    }

    /** Whether the button of that strip, [widthDp] wide, stands under its text: beside it the text would have too little width. */
    fun keyActionUnder(scale: Float, widthDp: Float, windowHeightDp: Int): Boolean =
        windowHeightDp >= QuoteBars.LOW_WINDOW_DP && widthDp / scale < KEY_BESIDE_DP

    private const val KEY_BESIDE_DP = 340f

    /** Whether Retry of the encryption banner, [widthDp] wide, stands under its words: beside it they would have less than about half of the width. */
    fun retryUnder(scale: Float, widthDp: Float): Boolean = widthDp / scale < RETRY_BESIDE_DP

    private const val RETRY_BESIDE_DP = 260f

    /** Whether a failed upload's buttons stand under its text; a low window has no height for that. */
    fun uploadButtonsUnder(scale: Float, windowHeightDp: Int): Boolean = scale >= 1.3f && windowHeightDp >= QuoteBars.LOW_WINDOW_DP

    /** Whether a dialog's title scrolls with its text: over it, with long buttons under each other, it leaves the text no room in a low window. */
    fun titleScrolls(scale: Float, windowHeightDp: Int): Boolean = scale >= 1.3f && windowHeightDp < QuoteBars.LOW_WINDOW_DP
}

object SheetRules {
    /**
     * Whether a gesture (a drag down, a tap outside) may close a sheet: not while it is [busy], nor
     * over a [text] typed in it, which would go with the sheet. "Cancel" and Back close it then.
     */
    fun closesByGesture(busy: Boolean, text: String): Boolean = !busy && text.isBlank()

    /**
     * The same for a sheet of [secrets] or an address, whose spaces count too. It may close while it is
     * [sending]: what was sent goes on without it and says elsewhere how it ended.
     */
    fun closesByGesture(sending: Boolean, secrets: List<String>): Boolean = sending || secrets.all(String::isEmpty)

    /** Whether a tall sheet opens at its whole height: what lies below a half one is reached neither by Tab nor surely by a screen reader. */
    fun whole(touchExploration: Boolean, keyboard: Boolean): Boolean = touchExploration || keyboard

    /**
     * What a sheet of [sheet] px keeps free at a side where a bar or the cut-out covers [covered] px of
     * the window of [window] px: only what lies over the sheet, which stands in the window's middle.
     */
    fun side(covered: Int, window: Int, sheet: Int): Int = (covered - (window - sheet).coerceAtLeast(0) / 2).coerceAtLeast(0)

    /**
     * Whether a sheet whose content leaves [free] px of the window takes the whole height: where, whole, it
     * would stand under the status bar of [bar] px. Its content is kept clear of the bar by as much ([kept]) as
     * the sheet reaches under it now: without this, such a sheet grows as it nears the top.
     */
    fun fills(free: Int, kept: Int, bar: Int): Boolean = free + kept < bar

    /** What a sheet standing at [offset] px keeps clear of a status bar of [bar] px. */
    fun kept(offset: Int, bar: Int): Int = (bar - offset.coerceAtLeast(0)).coerceAtLeast(0)

    /** Whether a notice stays until it is dismissed: one with an [action], for a person who needs time to reach it. */
    fun noticeStays(action: Boolean, touchExploration: Boolean, keyboard: Boolean): Boolean = action && (touchExploration || keyboard)

    /**
     * How far (px) a notice of [notice] px is lifted from the lower edge so that it stands above the
     * composer of [composer] px: no further than [room] px, the height there is, lets it stay whole.
     */
    fun noticeLift(composer: Int, notice: Int, room: Int): Int = if (notice == 0) 0 else composer.coerceAtMost(room - notice).coerceAtLeast(0)

    /** Whether a sheet's buttons scroll with the rest instead of staying on screen: where the keyboard leaves no height for both. */
    fun buttonsScroll(windowHeightDp: Int, keyboard: Boolean): Boolean = keyboard && windowHeightDp < QuoteBars.LOW_WINDOW_DP
}

/** What the systems before the newer ones leave to the app: the window's focus and the ground of the system's buttons. */
object OldAndroidRules {
    /** Below 9 a window without a focus gives it to its first view that takes one, in touch mode too. */
    fun contentTakesFocus(sdk: Int): Boolean = sdk < 28

    /** Below 9 the system may draw its buttons white while the keyboard is up, whatever the window asked for. */
    fun buttonsTurnWhite(sdk: Int): Boolean = sdk < 28

    /** Whether the bar is black under them: the [keyboard] brings a ground of its own, but not to a bar at the [side]. */
    fun blackBar(sdk: Int, keyboard: Boolean, side: Boolean): Boolean = buttonsTurnWhite(sdk) && keyboard && side

    /** Below 10 the system puts no ground of its own behind the buttons over a sheet; one at the bottom ([bottom]) needs one. */
    fun sheetNeedsGround(sdk: Int, bottom: Boolean): Boolean = sdk < 29 && bottom
}

/** Which of Material's forms of its date and time pickers stands on screen: the calendar and the clock, or the typed ones. */
object PickerRules {
    /** Under this height (dp) neither the calendar (568) nor the upright clock fits between the system's bars. */
    const val LOW_DP = 640

    fun low(windowHeightDp: Int): Boolean = windowHeightDp < LOW_DP

    /**
     * Whether the time is typed: in a [low] window always; else what the user [asked] for with the
     * switch, and until then where the clock's hand serves nobody (a keyboard cannot turn it) or its
     * figures do not grow with the font.
     */
    fun timeTyped(low: Boolean, keyboard: Boolean, scale: Float, asked: Boolean?): Boolean = low || (asked ?: timeSwitch(false, keyboard, scale))

    /** Whether Material's switch between the clock and the typed time is offered: where both serve. */
    fun timeSwitch(low: Boolean, keyboard: Boolean, scale: Float): Boolean = !low && (keyboard || scale >= 1.3f)
}

/** What Tab does in a field of several lines ([FocusKeys.tab]). */
enum class TabMove { NEXT, PREVIOUS, NOTHING }

/** A key that scrolls a text ([FocusKeys.scroll]). */
enum class ScrollKey { UP, DOWN, PAGE_UP, PAGE_DOWN, LEFT, RIGHT }

/** The keys of a hardware keyboard that move the focus or scroll. */
object FocusKeys {
    /**
     * Tab leaves a field, back with Shift: the move on the key's way down, nothing on its way up.
     * Both are taken, so that no tab character is typed; null: another key's meaning (with Ctrl,
     * Alt or Meta), left to the field.
     */
    fun tab(down: Boolean, shift: Boolean, ctrl: Boolean, alt: Boolean, meta: Boolean): TabMove? = when {
        ctrl || alt || meta -> null
        !down -> TabMove.NOTHING
        shift -> TabMove.PREVIOUS
        else -> TabMove.NEXT
    }

    /** Whether Enter with these keys sends what a field of several lines holds: with Ctrl alone. By itself it is a new line. */
    fun sends(ctrl: Boolean, shift: Boolean, alt: Boolean, meta: Boolean): Boolean = ctrl && !shift && !alt && !meta

    /**
     * How far [key] scrolls (px, down is positive): a [line] or the [view]. Null at the end it
     * scrolls to ([back], [forward]: whether there is more): the key then moves the focus on.
     * Left and right are a sideways scroll's.
     */
    fun scroll(key: ScrollKey, line: Float, view: Float, back: Boolean, forward: Boolean): Float? = when (key) {
        ScrollKey.UP, ScrollKey.LEFT -> (-line).takeIf { back }
        ScrollKey.DOWN, ScrollKey.RIGHT -> line.takeIf { forward }
        ScrollKey.PAGE_UP -> (-view).takeIf { back }
        ScrollKey.PAGE_DOWN -> view.takeIf { forward }
    }
}

/** A button whose work runs (`SubmitButton`): it stays enabled, since a disabled one loses the keyboard's focus, and takes no tap. */
object SubmitRules {
    /**
     * Whether a field takes the focus while its form is sent ([busy]): with the keys of a
     * [keyboard], whose place it is, and under a [reader], whose own place would go with the focus.
     * At a touch it is disabled: it would open the soft keyboard again when the answer comes.
     */
    fun fieldEnabled(busy: Boolean, keyboard: Boolean, reader: Boolean): Boolean = !busy || keyboard || reader

    /**
     * Whether a field that keeps the focus while its form is sent ([busy]) is read-only then. Not under a
     * [reader]: a field that is no longer read-only opens the soft keyboard that was closed. Its edits are refused.
     */
    fun fieldReadOnly(busy: Boolean, reader: Boolean): Boolean = busy && !reader

    /**
     * Whether the focus may be put into a text field without the person asking: with the keys of a
     * [keyboard]. Under a [reader] only just after a control was pressed by a key ([pressedMsAgo],
     * null: never): it puts the app into the keyboard's input mode by itself, and the field would
     * open the soft keyboard that was closed. The reader itself is sent there too (`focusGoesOn`).
     */
    fun fieldKeys(keyboard: Boolean, reader: Boolean, pressedMsAgo: Long?): Boolean =
        keyboard && (!reader || pressedByKey(pressedMsAgo))

    /** Whether what goes on now answers a press by a key, [msAgo] (null: never). */
    fun pressedByKey(msAgo: Long?): Boolean = msAgo != null && msAgo in 0..PRESSED_MS

    /** How long what a key pressed may take to answer (a sign-in, a save) for the answer still to be that key's. */
    const val PRESSED_MS = 15_000L

    fun enabled(busy: Boolean, enabled: Boolean): Boolean = busy || enabled

    fun takesTap(busy: Boolean, enabled: Boolean): Boolean = enabled && !busy
}

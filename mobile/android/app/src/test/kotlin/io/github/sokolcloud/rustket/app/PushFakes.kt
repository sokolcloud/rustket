package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.RestStub
import io.github.sokolcloud.rustket.await
import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.HostDirs
import io.github.sokolcloud.rustket.ffi.HostSecretStore
import io.github.sokolcloud.rustket.ffi.PushNote
import io.github.sokolcloud.rustket.ffi.PushNoteKind
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.waitUntil
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.CoroutineContext
import kotlinx.coroutines.CancellableContinuation
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Delay
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.DisposableHandle
import kotlinx.coroutines.InternalCoroutinesApi

/** A device token and a push text that must never reach a log line or a toString(). */
const val MARKER_TOKEN = "TOKEN-c0ffee-SECRET"
const val MARKER_TEXT = "TEXT-of-the-push-SECRET"

/** What the next token call does instead of answering. */
enum class Misstep { FAIL, CANCEL, HANG }

/**
 * Firebase's token calls: counted; [failNext] makes the next token call throw, [next] makes it
 * fail, be cancelled or hang; [failNextDelete] makes the next delete throw. [deletes] counts the
 * token deletes that succeeded, [deleteTries] every one; the installation's likewise. A hung call
 * goes on when [release] is called, also after its caller gave it up, as Firebase's own do.
 */
class FakeMessaging(var token: String = MARKER_TOKEN) : PushMessaging {
    val tokens = AtomicInteger()
    val deletes = AtomicInteger()
    val deleteTries = AtomicInteger()

    val installationDeletes = AtomicInteger()

    @Volatile var failNextInstallationDelete = false

    /** Called with each token call, before it answers. */
    @Volatile var onToken: () -> Unit = {}

    /** The calls in order: "token", "delete", "installation". */
    val order: MutableList<String> = CopyOnWriteArrayList()

    /** The installation IDs Google holds: a token call registers one when the phone knows none. */
    val atGoogle: MutableSet<Int> = java.util.concurrent.CopyOnWriteArraySet()

    /** The installation ID the phone knows. */
    @Volatile var onPhone: Int? = null
    private val ids = AtomicInteger()

    @Volatile var failNext = false

    @Volatile var next: Misstep? = null

    @Volatile var failNextDelete = false

    @Volatile var hangNextDelete = false

    @Volatile var hangNextInstallationDelete = false

    @Volatile private var hung: CompletableDeferred<Unit>? = null

    /** A call hangs until [release]. */
    val hanging: Boolean get() = hung != null

    private suspend fun hang() {
        val gate = CompletableDeferred<Unit>()
        hung = gate
        gate.await()
    }

    /** The hung call goes on to its end. */
    fun release() {
        val gate = checkNotNull(hung)
        hung = null
        gate.complete(Unit)
    }

    override suspend fun token(): String {
        tokens.incrementAndGet()
        order += "token"
        onToken()
        if (failNext) {
            failNext = false
            throw java.io.IOException("SERVICE_NOT_AVAILABLE $token")
        }
        when (next.also { next = null }) {
            Misstep.FAIL -> throw java.io.IOException("SERVICE_NOT_AVAILABLE $token")
            Misstep.CANCEL -> throw kotlinx.coroutines.CancellationException("the task was cancelled")
            Misstep.HANG -> hang()
            null -> Unit
        }
        if (onPhone == null) onPhone = ids.incrementAndGet().also { atGoogle += it }
        return token
    }

    override suspend fun deleteToken() {
        deleteTries.incrementAndGet()
        order += "delete"
        if (failNextDelete) {
            failNextDelete = false
            throw java.io.IOException("SERVICE_NOT_AVAILABLE")
        }
        if (hangNextDelete) {
            hangNextDelete = false
            hang()
        }
        deletes.incrementAndGet()
    }

    /** Deletes the ID known at its start; at its end the phone knows none, whatever came meanwhile. */
    override suspend fun deleteInstallation() {
        order += "installation"
        val known = onPhone
        if (failNextInstallationDelete) {
            failNextInstallationDelete = false
            throw java.io.IOException("SERVICE_NOT_AVAILABLE")
        }
        if (hangNextInstallationDelete) {
            hangNextInstallationDelete = false
            hang()
        }
        if (known != null) atGoogle -= known
        onPhone = null
        installationDeletes.incrementAndGet()
    }
}

/**
 * A dispatcher on which no time passes by itself: a bounded wait runs out only when the test
 * says so ([runOut]).
 */
@OptIn(InternalCoroutinesApi::class)
class HandTime : CoroutineDispatcher(), Delay {
    private val timers = CopyOnWriteArrayList<Runnable>()

    /** The waits under way. */
    val waiting: Int get() = timers.size

    override fun dispatch(context: CoroutineContext, block: Runnable) = Dispatchers.Default.dispatch(context, block)

    override fun scheduleResumeAfterDelay(timeMillis: Long, continuation: CancellableContinuation<Unit>) =
        throw UnsupportedOperationException("only bounded waits")

    override fun invokeOnTimeout(timeMillis: Long, block: Runnable, context: CoroutineContext): DisposableHandle {
        timers += block
        return DisposableHandle { timers -= block }
    }

    /** Every wait under way runs out. */
    fun runOut() {
        for (t in timers.toList()) if (timers.remove(t)) t.run()
    }
}

/** The device's push values in memory; one instance stands for the device across "processes". */
class MemoryPrefs : PushPrefs {
    @Volatile var asked = false

    @Volatile var pending = false

    /** "May hold a token at Firebase"; null: never written (an update from an earlier version). */
    @Volatile var held: Boolean? = null

    override fun mayHoldToken() = held ?: true

    override fun setMayHoldToken(may: Boolean) {
        held = may
    }

    override fun permissionAsked() = asked

    override fun markPermissionAsked() {
        asked = true
    }

    override fun clearPending() = pending

    /** Called with each write of the mark, before it is stored. */
    @Volatile var onSetPending: (Boolean) -> Unit = {}

    override fun setClearPending(pending: Boolean) {
        onSetPending(pending)
        this.pending = pending
    }

    @Volatile var renew = false

    override fun renewPending() = renew

    override fun setRenewPending(pending: Boolean) {
        renew = pending
    }

    @Volatile var noted: Set<String> = emptySet()

    override fun replying() = noted

    override fun setReplying(tags: Set<String>) {
        noted = tags
    }
}

/** The facade's push calls: what was given and cleared, and [notes] answered by `note`. */
class FakePushCalls : PushCalls {
    val given: MutableList<String> = CopyOnWriteArrayList()
    val clears = AtomicInteger()

    /** The next `clearToken` throws (after being counted). */
    @Volatile var failNextClear = false

    @Volatile var answer: (Map<String, String>) -> PushNote? = { null }

    /** Whether an account is here that a push can be for. */
    @Volatile var anAccount = true

    override suspend fun setToken(token: String) {
        given += token
    }

    override suspend fun clearToken() {
        clears.incrementAndGet()
        if (failNextClear) {
            failNextClear = false
            throw java.io.IOException("the facade's clear failed")
        }
    }

    override fun note(data: Map<String, String>): PushNote? = answer(data)

    override fun expected(): Boolean = anAccount

    /** Whether more than one is; null: the call throws. */
    @Volatile var manyAccounts: Boolean? = false

    override fun several(data: Map<String, String>): Boolean = manyAccounts ?: throw IllegalStateException()
}

class FakeShelf : NotificationShelf {
    val tags: MutableSet<String> = Collections.synchronizedSet(LinkedHashSet())
    val cancelled: MutableList<String> = CopyOnWriteArrayList()

    /** What the shown notifications say of their newest push, as Android's extras do. */
    val sent: MutableMap<String, Long?> = Collections.synchronizedMap(HashMap())

    override fun activeTags(): List<String> = synchronized(tags) { tags.toList() }

    /** Runs when one of [newest]'s times is read, after everything was listed. */
    @Volatile var onRead: () -> Unit = {}

    override fun newest(): Map<String, Long?> {
        val listed = activeTags().associateWith { sent[it] }
        return object : Map<String, Long?> by listed {
            override fun get(key: String): Long? = listed[key].also { onRead() }
        }
    }

    /** Runs in a cancel, before the notification goes. */
    @Volatile var onCancel: () -> Unit = {}

    /** As `NotificationManager.notify` with [AndroidPush]'s extras. */
    fun post(shown: PushShown) {
        sent[shown.tag] = PushRules.newest(shown.tag in tags, sent[shown.tag], shown.sent)
        tags += shown.tag
    }

    override fun cancel(tag: String) {
        onCancel()
        cancelled += tag
        tags -= tag
        sent -= tag
    }
}

class FakePush(override val configured: Boolean = true) : PushPlatform {
    @Volatile var allowedNow = true

    @Volatile var mayAskNow = false

    val fakeMessaging = FakeMessaging()
    val shown: MutableList<PushShown> = CopyOnWriteArrayList()
    override val shelf = FakeShelf()

    override val prefs = MemoryPrefs()

    val asked: Boolean get() = prefs.asked

    override fun allowed() = allowedNow

    @Volatile var deliversNow = true

    /** How often the token flow read it: just before it would ask for a token. */
    val deliversReads = AtomicInteger()

    override fun delivers(): Boolean = deliversNow.also { deliversReads.incrementAndGet() }

    override fun mayAsk() = mayAskNow

    override fun messaging(): PushMessaging = fakeMessaging

    override fun show(shown: PushShown) {
        this.shown += shown
        shelf.post(shown)
    }

    /** What was posted at the end of actions: the tag and the line's key ("sent" for the person's own words). */
    val answered: MutableList<Pair<String, String>> = CopyOnWriteArrayList()

    override fun answer(tag: String, act: PushAct?, line: ActionResult.Line) {
        answered += tag to (line.key ?: "sent").substringAfterLast('.')
        shelf.tags += tag
    }
}

/** A push note as the facade makes one. */
fun note(
    kind: PushNoteKind = PushNoteKind.MESSAGE,
    account: String? = "acc",
    room: String? = "r1",
    thread: String? = null,
    title: String? = "Bob",
    text: String? = MARKER_TEXT,
    roomName: String? = null,
    sender: String? = null,
    encrypted: Boolean = false,
    accountName: String? = "Work chat",
    call: Boolean = false,
    inThread: Boolean = thread != null,
    message: String? = "m1",
    user: String? = "u1",
    roomKind: io.github.sokolcloud.rustket.ffi.RoomKind? = null,
) = PushNote(
    accountId = account,
    accountName = accountName.takeIf { account != null },
    kind = kind,
    roomId = room,
    roomKind = roomKind,
    roomName = roomName,
    threadId = thread,
    messageId = message,
    senderName = sender,
    senderUsername = null,
    encrypted = encrypted,
    title = title,
    text = text,
    group = 0,
    call = call,
    inThread = inThread,
    userId = user,
)

/**
 * Every log line of push is one of its fixed forms: a counter, the note's kind, an exception's
 * class; nothing taken from a push or a token (not a part of it, not its length or hash).
 */
private val PUSH_LOG = Regex(
    "push (token (given|cleared)|(reply|mark) ended: [a-z_]+|(reply|mark): [A-Za-z]+|token: [A-Za-z]+|notice (UNREAD|MISSED) (not )?shown|\\d+( (not )?shown \\((MESSAGE|ID_ONLY|PLAIN|null)\\)|: [A-Za-z]+))",
)

fun assertPushLogsPlain(logs: List<String>) {
    for (line in logs) {
        if (line.startsWith("push")) org.junit.Assert.assertTrue(line, PUSH_LOG.matches(line))
    }
}

/** A secret store that outlives a `Rustket`; while [gate] is set, a read of a stored secret waits for it (its account stays `Restoring`). */
class MapStore : HostSecretStore {
    val entries = ConcurrentHashMap<String, ByteArray>()

    @Volatile var gate: java.util.concurrent.CountDownLatch? = null

    private fun key(service: String, account: String) = "$service\u0000$account"

    override fun get(service: String, account: String): ByteArray? {
        val value = entries[key(service, account)] ?: return null
        // Not the core's own probe of the store: its start waits for that.
        if (":probe" !in key(service, account)) gate?.await(30, java.util.concurrent.TimeUnit.SECONDS)
        return value
    }

    override fun set(service: String, account: String, value: ByteArray) {
        entries[key(service, account)] = value
    }

    override fun delete(service: String, account: String): Boolean = entries.remove(key(service, account)) != null

    /**
     * Waits until a sign-in's token is here: the core shows `SignedIn` first and writes the token
     * beside it, which neither `suspend()` nor `close()` waits for. A process that reads before
     * finds none and signs the account out.
     */
    fun awaitToken() = waitUntil("the token stored") { entries.keys.any { ":probe" !in it } }
}

/** A stub server that takes alice's sign-in (no session: its WebSocket answers 404). */
fun signInStub(): RestStub = RestStub().apply {
    route("POST", "/api/v1/login", RestStub.Reply.fixture(200, "login_success.json"))
    route("POST", "/api/v1/logout", RestStub.Reply.json(200, """{"status":"success","data":{}}"""))
}

/** Adds [stub]'s server to a started, resumed [core] and signs alice in; the account's id. */
suspend fun signInOn(core: AppCore, stub: RestStub): String {
    val known = core.accounts.value.map { it.serverId }
    core.probe(stub.url).use { core.addServer(it) }
    val entry = core.accounts.value.single { it.serverId !in known }
    entry.timed.await("options") { it.snapshot.phase is AccountPhase.SignedOut && it.snapshot.login?.options != null }
    core.loginPassword(entry.serverId, "alice", "alicepass")
    entry.timed.await("signed in") { it.snapshot.phase == AccountPhase.SignedIn }
    entry.inFlight.await("idle") { it == 0 }
    return entry.serverId
}

/** An earlier process: alice signed in on [stub], her account saved in [dirs] and [store]. */
suspend fun savedSignIn(stub: RestStub, dirs: HostDirs, store: MapStore) {
    val rustket = Rustket.withHostSecrets(dirs, store)
    try {
        // A platform without push: nothing of it is spent or asked.
        val core = AppCore(rustket, debug = false, clock = { System.nanoTime() / 1_000_000 }, log = {})
        core.launch()
        core.toForeground()
        core.lifecycle.state.await("started") { it == StartState.Started }
        signInOn(core, stub)
        store.awaitToken()
        rustket.suspend()
    } finally {
        rustket.close()
    }
}

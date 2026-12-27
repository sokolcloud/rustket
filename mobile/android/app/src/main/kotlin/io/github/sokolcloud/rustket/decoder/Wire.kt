package io.github.sokolcloud.rustket.decoder

/**
 * What the app and its picture process ([PictureService]) say to each other: raw binder calls, all
 * from the app. A reply holds ints only, read one by one and checked here before anything is made
 * of them: the other side has read members' files, so nothing it says is taken on trust.
 */
internal object Wire {
    const val VERSION = 1

    /** version, write end of the mark's pipe: version, pid. */
    const val HELLO = 1

    /** One-way: session, memory limit (long), length, read end of a pipe with the file's bytes; or [WHOLE_FILE] and the file itself. */
    const val SOURCE = 2
    const val WHOLE_FILE = -1

    /** session: status, width, height. */
    const val OPEN = 3

    /** session, sample, rule, side, 565 allowed, write end of a pipe: status, width, height, config, opaque. The rows follow through the pipe. */
    const val DECODE = 4

    /** One-way: session. */
    const val CLOSE = 5

    /** session, width, height, the memory both sides hold for one frame of that size: status ([CANNOT]: also what does not move). */
    const val PLAY = 6

    /** session: status, how long it is to be seen in ms, whether it is the last. It lies in the memory [PLAY] brought. */
    const val FRAME = 7

    const val OK = 1

    /** The picture cannot be decoded; the process is well. */
    const val CANNOT = 2

    /** The longer side at most the side asked. */
    const val FIT = 1

    /** The shorter side at most the side asked, then the square in the middle. */
    const val COVER = 2

    /** As [FIT], with more time: a person looks at this one picture alone. */
    const val VIEW = 3

    const val CONFIG_8888 = 1
    const val CONFIG_565 = 2

    /** As [CONFIG_8888], its colours in Display P3 instead of sRGB: only for [VIEW]. */
    const val CONFIG_P3 = 3

    /** The byte the process leaves in the mark's pipe before it ends itself: its memory, its time, an uncaught exception. */
    const val MARK_MEMORY = 1
    const val MARK_TIME = 2
    const val MARK_EXCEPTION = 3

    /** The buffer each side keeps for the rows, and the most a row may take. */
    const val STRIP = 2 shl 20

    const val SOURCE_MS = 5_000L
    const val OPEN_MS = 5_000L
    const val FRAME_MS = 5_000L

    /** The longer side a moving picture is played at. */
    const val PLAYED = 1_280

    /** How long a picture of [w]×[h] may take by its [rule], the reading of its pixels included. */
    fun decodeMs(w: Int, h: Int, rule: Int): Long =
        (3_000L + w.toLong() * h / 5_000_000L * 1_000L).coerceAtMost(if (rule == VIEW) 30_000L else 10_000L)

    /**
     * Whether the system hands a file that begins with [bytes] to its media services (HEIC, AVIF), which the picture process
     * cannot reach. Only what the platform itself takes for one, by the first box and its brands:
     * it asks its other decoders first, and gives a box without such a brand, or a raw photo's, to the
     * one for raw photos. Whatever is not surely a HEIF goes to the picture process.
     */
    fun isHeif(bytes: ByteArray): Boolean {
        fun word(at: Int) = String(bytes, at, 4, Charsets.ISO_8859_1)
        // A box of 16 to 255 bytes: no other format's head begins with three zeros and goes on so.
        if (bytes.size < 16 || (0..2).any { bytes[it] != 0.toByte() } || word(4) != "ftyp") return false
        val end = minOf(bytes[3].toInt() and 0xFF, bytes.size, HEAD)
        if (end < 16 || word(8) == RAW_BRAND) return false
        // Between the first brand and the others stands a version.
        return (listOf(8) + (16..end - 4 step 4)).any { word(it) in HEIF_BRANDS }
    }

    private val HEIF_BRANDS = setOf("mif1", "heic", "msf1", "hevc", "avif", "avis")
    private const val RAW_BRAND = "crx "

    /** The platform looks at the first 32 bytes of a file only: the first brand and four others. */
    const val HEAD = 32

    /** The pid of a [HELLO]; null for another version or anything else. */
    fun hello(reply: IntArray): Int? = reply.takeIf { it.size == 2 && it[0] == VERSION && it[1] > 0 }?.get(1)

    sealed interface Answer<out T> {
        data class Said<T>(val value: T) : Answer<T>

        data object Cannot : Answer<Nothing>

        /** No honest process answers this. */
        data object Lie : Answer<Nothing>
    }

    data class Size(val width: Int, val height: Int)

    /** The size at which a moving picture of [size] is played: its longer side at most [side]. */
    fun played(size: Size, side: Int): Size {
        val longer = maxOf(size.width, size.height)
        if (longer <= side) return size
        fun by(it: Int) = (it.toLong() * side / longer).toInt().coerceAtLeast(1)
        return Size(by(size.width), by(size.height))
    }

    /** Whether it plays. */
    fun playing(reply: IntArray): Answer<Unit> = when {
        reply.contentEquals(intArrayOf(CANNOT)) -> Answer.Cannot
        reply.contentEquals(intArrayOf(OK)) -> Answer.Said(Unit)
        else -> Answer.Lie
    }

    data class Frame(val ms: Int, val last: Boolean)

    fun frame(reply: IntArray): Answer<Frame> = when {
        reply.contentEquals(intArrayOf(CANNOT)) -> Answer.Cannot
        reply.size != 3 || reply[0] != OK || reply[1] < 0 || reply[2] !in 0..1 -> Answer.Lie
        else -> Answer.Said(Frame(reply[1], reply[2] == 1))
    }

    fun open(reply: IntArray): Answer<Size> = when {
        reply.contentEquals(intArrayOf(CANNOT)) -> Answer.Cannot
        reply.size != 3 || reply[0] != OK || reply[1] < 1 || reply[2] < 1 -> Answer.Lie
        else -> Answer.Said(Size(reply[1], reply[2]))
    }

    /** What the app asks of a picture whose size it knows. */
    data class Plan(val sample: Int, val rule: Int, val side: Int, val small: Boolean)

    data class Shape(val width: Int, val height: Int, val small: Boolean, val opaque: Boolean, val p3: Boolean = false) {
        val rowBytes: Int get() = width * if (small) 2 else 4
    }

    /** The finished picture announced for [plan], never larger than it asked. */
    fun picture(reply: IntArray, plan: Plan): Answer<Shape> {
        if (reply.contentEquals(intArrayOf(CANNOT))) return Answer.Cannot
        if (reply.size != 5 || reply[0] != OK) return Answer.Lie
        val (_, w, h, config, opaque) = reply
        if (w !in 1..plan.side || h !in 1..plan.side || (plan.rule == COVER && w != h)) return Answer.Lie
        if (config != CONFIG_8888 && !(config == CONFIG_565 && plan.small) && !(config == CONFIG_P3 && plan.rule == VIEW)) return Answer.Lie
        if (opaque != 0 && opaque != 1) return Answer.Lie
        val each = if (config == CONFIG_565) 2L else 4L
        if (w * each > STRIP || w.toLong() * h * each > plan.side.toLong() * plan.side * 4) return Answer.Lie
        return Answer.Said(Shape(w, h, config == CONFIG_565, opaque == 1, config == CONFIG_P3))
    }
}

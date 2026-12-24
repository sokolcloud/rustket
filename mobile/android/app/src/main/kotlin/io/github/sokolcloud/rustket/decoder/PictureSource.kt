package io.github.sokolcloud.rustket.decoder

import java.io.File
import java.io.FileInputStream
import java.io.InputStream
import java.security.MessageDigest

/** A picture's file as the app has it. The calls read it: not on the main thread. */
internal sealed interface PictureSource {
    /** What the decoding may hold of it besides the pixels. */
    val held: Long

    /** Its first bytes, as many as [Wire.isHeif] asks for. */
    fun head(): ByteArray

    /** Which file it is ([FileId]). */
    fun id(): String

    /** Held in memory: it goes to the picture process through a pipe. */
    class Bytes(val bytes: ByteArray) : PictureSource {
        override val held: Long get() = bytes.size.toLong()

        override fun head(): ByteArray = bytes.copyOf(minOf(bytes.size, Wire.HEAD))

        override fun id(): String = FileId.of(bytes)
    }

    /** On the disk, however large: opened by the app, read by the picture process. */
    class OnDisk(val file: File) : PictureSource {
        // Read a piece at a time, but for a WebP, which its decoder holds.
        override val held: Long get() = file.length().coerceAtMost(MOST_HELD)

        override fun head(): ByteArray = FileInputStream(file).use(::headOf)

        override fun id(): String = FileInputStream(file).use(FileId::of)

        private companion object {
            const val MOST_HELD = 64L shl 20
        }
    }
}

/** The first [Wire.HEAD] bytes of [from], or as many as there are. */
internal fun headOf(from: InputStream): ByteArray {
    val head = ByteArray(Wire.HEAD)
    var at = 0
    while (at < head.size) {
        val n = from.read(head, at, head.size - at)
        if (n <= 0) break
        at += n
    }
    return head.copyOf(at)
}

/**
 * Which file a picture is, whoever sent it and wherever it shows: by all its bytes, for what is held
 * against one file must not fall on another that somebody made to look like it.
 */
internal object FileId {
    fun of(bytes: ByteArray): String = text(digest().digest(bytes))

    fun of(from: InputStream): String {
        val digest = digest()
        val buffer = ByteArray(64 shl 10)
        while (true) {
            val n = from.read(buffer)
            if (n < 0) return text(digest.digest())
            digest.update(buffer, 0, n)
        }
    }

    private fun digest() = MessageDigest.getInstance("SHA-256")

    private fun text(hash: ByteArray) = hash.joinToString("") { "%02x".format(it) }
}

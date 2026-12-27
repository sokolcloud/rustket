package io.github.sokolcloud.rustket.decoder

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Process
import android.system.Os
import android.system.OsConstants
import androidx.core.graphics.createBitmap
import androidx.core.graphics.get
import androidx.core.graphics.set
import io.github.sokolcloud.rustket.RustketApp
import java.io.File
import java.io.FileInputStream
import java.net.InetSocketAddress
import java.net.Socket

/**
 * Debug builds only, for the tests on a device: a picture process that does what a word behind the
 * end of a small PNG tells it (`PictureServiceTest`), and decodes any other picture as usual. The
 * word for one that moves stands behind its end as if it were a PNG's, the number of a frame before it.
 */
internal open class ObedientPictureService : PictureService() {
    override val decoding: Decoding = object : Decoding {
        override fun bounds(from: Raw): Wire.Size? = PlatformWork.bounds(from)

        override fun picture(from: Raw, plan: Wire.Plan): Bitmap? {
            val said = word(from)
            when (said.substringBefore(' ')) {
                "die" -> {
                    // This thread takes it, as one that a decoder dies on.
                    Process.sendSignal(Process.myTid(), 11)
                    Thread.sleep(60_000)
                }
                "hang" -> while (true) Thread.sleep(1_000)
                "eat" -> {
                    val held = ArrayList<Bitmap>()
                    while (true) held += createBitmap(1024, 1024).apply { eraseColor(held.size) }
                }
                "throw" -> throw NoSuchMethodError()
                "lie" -> return createBitmap(plan.side + 1, 1)
                "tell" -> return said.split(' ', limit = 3).let { (_, port, file) -> tell(port.toInt(), File(file)) }
                "change" -> return PlatformWork.picture(from, plan)?.copy(Bitmap.Config.ARGB_8888, true)?.apply {
                    val (x, y) = width / 2 to height / 2
                    this[x, y] = this[x, y] xor 0x00101010
                }
            }
            return PlatformWork.picture(from, plan)
        }

        override fun moving(from: Raw, size: Wire.Size): Moving? {
            val plays = PlatformWork.moving(from, size) ?: return null
            val at = word(from).substringBefore(' ').toIntOrNull() ?: return plays
            val said = word(from).substringAfter(' ')
            var drawn = 0
            return object : Moving {
                override fun draw(canvas: Canvas): Wire.Frame {
                    if (++drawn == at) {
                        when (said) {
                            "die" -> {
                                Process.sendSignal(Process.myTid(), 11)
                                Thread.sleep(60_000)
                            }
                            "hang" -> while (true) Thread.sleep(1_000)
                            "throw" -> throw NoSuchMethodError()
                            "vanish" -> {
                                Process.killProcess(Process.myPid())
                                Thread.sleep(60_000)
                            }
                            "lie" -> return Wire.Frame(-1, last = false)
                        }
                    }
                    return plays.draw(canvas)
                }
            }
        }
    }

    /** Four pixels: the process's uid; whether the app's own start ran here; whether [file] can be read; whether [port] of the device answers. */
    private fun tell(port: Int, file: File): Bitmap = createBitmap(4, 1).apply {
        fun can(block: () -> Unit): Int = try {
            block()
            1
        } catch (_: Exception) {
            0
        }
        this[0, 0] = OPAQUE or Process.myUid()
        this[1, 0] = OPAQUE or if ((application as RustketApp).appSettingsOrNull() != null) 1 else 0
        this[2, 0] = OPAQUE or can { file.readBytes() }
        this[3, 0] = OPAQUE or can { Socket().use { it.connect(InetSocketAddress("127.0.0.1", port), 5_000) } }
    }

    private fun word(from: Raw): String {
        val bytes = when (from) {
            is Raw.Bytes -> from.bytes
            is Raw.Open -> {
                Os.lseek(from.file, 0, OsConstants.SEEK_SET)
                // Not closed: the descriptor is the session's.
                FileInputStream(from.file).readBytes()
            }
        }
        val end = String(bytes, Charsets.ISO_8859_1).lastIndexOf("IEND")
        return if (end < 0 || end + 8 >= bytes.size) "" else String(bytes, end + 8, bytes.size - end - 8)
    }

    private companion object {
        const val OPAQUE = 0xFF shl 24
    }
}

/** The same for what moves, which has a process of its own. */
internal class ObedientMovingService : ObedientPictureService()

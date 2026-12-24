package io.github.sokolcloud.rustket.decoder

import io.github.sokolcloud.rustket.app.SourceGuard
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Source guards: which files may name the platform's decoders, and what keeps the picture process apart. */
class DecoderGuardTest {
    private fun file(path: String): File =
        listOf(File(path), File("app/$path")).firstOrNull { it.exists() } ?: error("$path not found")

    private val base = file("src/main/kotlin/io/github/sokolcloud/rustket")
    private val sources = listOf(file("src/main/kotlin"), file("src/debug/kotlin")).flatMap { root ->
        root.walk().filter { it.isFile && it.extension == "kt" }
    }.associate { it to SourceGuard.stripComments(it.readText()) }

    private val decoders = Regex(
        """BitmapFactory|BitmapRegionDecoder|ImageDecoder|AnimatedImageDrawable|createFrom(Stream|Path|ResourceStream)""" +
            """|setImageURI|setImageViewUri|ThumbnailUtils|MediaMetadataRetriever|loadThumbnail""" +
            """|createWith(Data|ContentUri|AdaptiveBitmapContentUri|FilePath)|PdfRenderer|\bMovie\b|ExifInterface""",
    )

    private fun naming(what: Regex) = sources.filterValues { what.containsMatchIn(it) }.keys.map { it.name }.toSet()

    @Test
    fun thePlatformsDecodersAreNamedInOnePlace() {
        // The viewer and the send sheet still decode in the app.
        assertEquals(setOf("PlatformWork.kt", "ViewerScreen.kt", "SendFiles.kt"), naming(decoders))
        assertEquals(
            setOf("PlatformWork.kt", "PictureService.kt", "HeifHere.kt", "ObedientPictureService.kt"),
            naming(Regex("""\bPlatformWork\b""")),
        )
        // The picture process cannot have a hardware bitmap, which is what ImageDecoder makes by itself.
        for ((file, code) in sources) {
            if (file.parentFile?.name == "decoder" && "ImageDecoder" in code) assertTrue(file.name, "ALLOCATOR_SOFTWARE" in code)
        }
    }

    @Test
    fun theDecoderKnowsNothingOfTheApp() {
        val own = base.resolve("decoder").listFiles().orEmpty().associateWith { SourceGuard.stripComments(it.readText()) }
        assertTrue(own.size >= 7)
        for ((file, code) in own) {
            assertFalse(file.name, Regex("""rustket\.(app|ffi|ui|push|l10n)\b""").containsMatchIn(code))
            // Nothing the other side sends is built into an object.
            for (banned in listOf("readParcelable", "readException", "readBundle", "readSerializable", "readValue", "AIDL")) {
                assertFalse("$banned in ${file.name}", banned in code)
            }
        }
        assertFalse("the process logs", "Log." in own.entries.single { it.key.name == "PictureService.kt" }.value)
    }

    @Test
    fun everyPictureServiceIsIsolated() {
        for ((path, name) in listOf("src/main" to ".decoder.PictureService", "src/debug" to ".decoder.ObedientPictureService")) {
            val manifest = file("$path/AndroidManifest.xml").readText().replace(Regex("""<!--[\s\S]*?-->"""), "")
            val services = Regex("""<service\b[^>]*>""").findAll(manifest).map { it.value }.filter { ".decoder." in it }.toList()
            assertEquals(1, services.size)
            assertTrue("\"$name\"" in services.single())
            assertTrue("android:isolatedProcess=\"true\"" in services.single())
            assertTrue("android:exported=\"false\"" in services.single())
        }
    }

    @Test
    fun nothingOfTheAppStartsInThePictureProcess() {
        val start = sources.entries.single { it.key.name == "RustketApp.kt" }.value.substringAfter("override fun onCreate() {")
        val lines = start.lines().map(String::trim).filter(String::isNotEmpty)
        assertEquals(listOf("super.onCreate()", "if (!isMainProcess()) return"), lines.take(2))
    }
}

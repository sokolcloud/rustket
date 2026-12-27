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
        assertEquals(setOf("PlatformWork.kt"), naming(decoders))
        assertEquals(
            setOf("PlatformWork.kt", "PictureService.kt", "HeifHere.kt", "ObedientPictureService.kt"),
            naming(Regex("""\bPlatformWork\b""")),
        )
        // The platform's reads a whole file and every directory in it: [ExifTurn] reads the one entry.
        assertEquals(emptySet<String>(), naming(Regex("ExifInterface")))
        // The picture process cannot have a hardware bitmap, which is what ImageDecoder makes by itself.
        for ((file, code) in sources) {
            if (file.parentFile?.name == "decoder" && "ImageDecoder" in code) assertTrue(file.name, "ALLOCATOR_SOFTWARE" in code)
        }
    }

    /** Else a release build loses it at the first garbage collection, and every frame with it its time: the tests on a device run a debug build. */
    @Test
    fun whoTellsAFramesTimeIsHeldWhileItPlays() {
        val draw = sources.entries.single { it.key.name == "PlatformWork.kt" }.value.substringAfter("override fun draw(canvas: Canvas)").substringBefore("return ")
        assertTrue("drawable.callback = callback" in draw)
    }

    @Test
    fun theDecoderKnowsNothingOfTheApp() {
        val own = base.resolve("decoder").listFiles().orEmpty().associateWith { SourceGuard.stripComments(it.readText()) }
        assertTrue(own.size >= 8)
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
        for ((path, names) in listOf("src/main" to listOf("PictureService", "MovingPictureService"), "src/debug" to listOf("ObedientPictureService", "ObedientMovingService"))) {
            val manifest = file("$path/AndroidManifest.xml").readText().replace(Regex("""<!--[\s\S]*?-->"""), "")
            val services = Regex("""<service\b[^>]*>""").findAll(manifest).map { it.value }.filter { ".decoder." in it }.toList()
            assertEquals(names.map { ".decoder.$it" }, services.map { it.substringAfter("android:name=\"").substringBefore('"') })
            for (service in services) {
                assertTrue("android:isolatedProcess=\"true\"" in service)
                assertTrue("android:exported=\"false\"" in service)
            }
            // What moves neither holds up the other pictures nor is blamed for them.
            assertEquals(2, services.map { it.substringAfter("android:process=\"").substringBefore('"') }.toSet().size)
        }
    }

    @Test
    fun nothingOfTheAppStartsInThePictureProcess() {
        val start = sources.entries.single { it.key.name == "RustketApp.kt" }.value.substringAfter("override fun onCreate() {")
        val lines = start.lines().map(String::trim).filter(String::isNotEmpty)
        assertEquals(listOf("super.onCreate()", "if (!isMainProcess()) return"), lines.take(2))
    }
}

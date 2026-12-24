package io.github.sokolcloud.rustket

import android.content.ContentValues
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import androidx.core.content.FileProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ui.FileHost
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

/** Where "Save to phone" writes: into another app's document, never into a file of this app. */
@RunWith(AndroidJUnit4::class)
class SaveTargetTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as RustketApp
    private val host = FileHost(app, app.core, {}, {})
    private val source = File(app.cacheDir, "save-source.txt")

    @Test
    fun aFileAddressIsRefused() {
        val private = File(app.filesDir, "save-target.txt")
        try {
            source.writeText("downloaded")
            private.writeText("kept")
            assertEquals(text("mobile.files.save_failed"), host.keep(pending = true, file = source, target = Uri.fromFile(private)))
            assertEquals("kept", private.readText())
        } finally {
            source.delete()
            private.delete()
        }
    }

    @Test
    fun anAddressOfTheAppsOwnProviderIsRefused() {
        val shared = File(app.cacheDir, "rustket/downloads/save-target.txt")
        try {
            source.writeText("downloaded")
            shared.parentFile!!.mkdirs()
            shared.writeText("kept")
            val own = FileProvider.getUriForFile(app, app.packageName + ".files", shared)
            for (target in listOf(own, own.buildUpon().encodedAuthority("0@" + own.authority).build())) {
                assertEquals(text("mobile.files.save_failed"), host.keep(pending = true, file = source, target = target))
                assertEquals("kept", shared.readText())
            }
        } finally {
            source.delete()
            shared.delete()
        }
    }

    @Test
    fun anotherAppsDocumentGetsTheFile() {
        assumeTrue(Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q)
        val resolver = app.contentResolver
        val values = ContentValues().apply { put(MediaStore.MediaColumns.DISPLAY_NAME, "rustket-save-target.txt") }
        val target = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)!!
        try {
            source.writeText("downloaded")
            assertEquals(text("mobile.files.saved"), host.keep(pending = true, file = source, target = target))
            assertEquals("downloaded", resolver.openInputStream(target)!!.use { it.readBytes().decodeToString() })
        } finally {
            source.delete()
            resolver.delete(target, null, null)
        }
    }
}

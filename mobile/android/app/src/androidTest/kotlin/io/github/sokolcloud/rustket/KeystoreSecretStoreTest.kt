package io.github.sokolcloud.rustket

import android.content.Context
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.ffi.HostSecretStoreException
import java.util.Base64
import java.util.UUID
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class KeystoreSecretStoreTest {
    private val context: Context = InstrumentationRegistry.getInstrumentation().targetContext
    private val store = KeystoreSecretStore(context)

    // A service of its own per test run, so the app's real entries are never touched.
    private val service = "rustket-test-${UUID.randomUUID()}"

    @After
    fun cleanUp() {
        store.delete(service, "alice")
        store.delete(service, "bob")
    }

    @Test
    fun roundTrip() {
        assertNull(store.get(service, "alice"))
        store.set(service, "alice", byteArrayOf(1, 2, 3))
        assertArrayEquals(byteArrayOf(1, 2, 3), store.get(service, "alice"))
        store.set(service, "alice", byteArrayOf(4, 5))
        assertArrayEquals(byteArrayOf(4, 5), store.get(service, "alice"))
        assertTrue(store.delete(service, "alice"))
        assertNull(store.get(service, "alice"))
        assertFalse(store.delete(service, "alice"))
    }

    @Test
    fun emptyValue() {
        store.set(service, "alice", ByteArray(0))
        assertArrayEquals(ByteArray(0), store.get(service, "alice"))
    }

    @Test
    fun accountsDoNotMix() {
        store.set(service, "alice", "a".toByteArray())
        store.set(service, "bob", "b".toByteArray())
        assertArrayEquals("a".toByteArray(), store.get(service, "alice"))
        assertArrayEquals("b".toByteArray(), store.get(service, "bob"))
        assertTrue(store.delete(service, "alice"))
        assertArrayEquals("b".toByteArray(), store.get(service, "bob"))
    }

    @Test
    fun anotherInstanceReadsTheSameEntries() {
        store.set(service, "alice", "shared".toByteArray())
        assertArrayEquals("shared".toByteArray(), KeystoreSecretStore(context).get(service, "alice"))
    }

    @Test
    fun tamperedValueIsReportedAndRemoved() {
        store.set(service, "alice", MARKER.toByteArray())
        val prefs = context.getSharedPreferences(KeystoreSecretStore.PREFS_NAME, Context.MODE_PRIVATE)
        val name = KeystoreSecretStore.entryName(service, "alice")
        val blob = Base64.getDecoder().decode(prefs.getString(name, null))
        blob[blob.size - 1] = (blob[blob.size - 1].toInt() xor 1).toByte()
        assertTrue(prefs.edit().putString(name, Base64.getEncoder().encodeToString(blob)).commit())

        assertFailure { store.get(service, "alice") }
        assertFalse("the damaged entry was kept", prefs.contains(name))
        assertNull(store.get(service, "alice"))
    }

    @Test
    fun valueMovedToAnotherAccountIsRejected() {
        store.set(service, "alice", MARKER.toByteArray())
        val prefs = context.getSharedPreferences(KeystoreSecretStore.PREFS_NAME, Context.MODE_PRIVATE)
        val stored = prefs.getString(KeystoreSecretStore.entryName(service, "alice"), null)
        val bob = KeystoreSecretStore.entryName(service, "bob")
        assertTrue(prefs.edit().putString(bob, stored).commit())

        assertFailure { store.get(service, "bob") }
        assertFalse(prefs.contains(bob))
    }

    @Test
    fun garbageIsReportedAndRemoved() {
        val prefs = context.getSharedPreferences(KeystoreSecretStore.PREFS_NAME, Context.MODE_PRIVATE)
        val name = KeystoreSecretStore.entryName(service, "alice")
        assertTrue(prefs.edit().putString(name, "not base64 !").commit())
        assertFailure { store.get(service, "alice") }
        assertFalse(prefs.contains(name))
    }

    private companion object {
        const val MARKER = "VALUE-MARKER-1234"
    }

    private fun assertFailure(block: () -> Unit) {
        try {
            block()
            fail("no HostSecretStoreException.Failure")
        } catch (e: HostSecretStoreException.Failure) {
            assertFalse(e.reason, e.reason.contains(MARKER))
        }
    }

    @Test
    fun entryNamesDependOnServiceAndAccount() {
        assertEquals(
            KeystoreSecretStore.entryName("s", "a"),
            KeystoreSecretStore.entryName("s", "a"),
        )
        assertTrue(KeystoreSecretStore.entryName("s", "a") != KeystoreSecretStore.entryName("sa", ""))
        assertTrue(KeystoreSecretStore.entryName("s", "a") != KeystoreSecretStore.entryName("s", "b"))
    }
}

package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.ffi.FfiException
import io.github.sokolcloud.rustket.ffi.HostSecretStore
import io.github.sokolcloud.rustket.ffi.HostSecretStoreException
import io.github.sokolcloud.rustket.ffi.Rustket
import io.github.sokolcloud.rustket.ffi.SecretsBackend
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Before
import org.junit.Test

class SecretsTest {
    @Before
    fun needsHostLibrary() = HostLibrary.assume()

    private class MapStore : HostSecretStore {
        val entries = ConcurrentHashMap<String, ByteArray>()
        val writes = AtomicInteger()

        private fun key(service: String, account: String) = "$service\u0000$account"

        override fun get(service: String, account: String): ByteArray? =
            entries[key(service, account)]

        override fun set(service: String, account: String, value: ByteArray) {
            writes.incrementAndGet()
            entries[key(service, account)] = value
        }

        override fun delete(service: String, account: String): Boolean =
            entries.remove(key(service, account)) != null
    }

    private class LockedStore : HostSecretStore {
        override fun get(service: String, account: String): ByteArray? =
            throw HostSecretStoreException.Unavailable("test store is locked")

        override fun set(service: String, account: String, value: ByteArray): Unit =
            throw HostSecretStoreException.Unavailable("test store is locked")

        override fun delete(service: String, account: String): Boolean =
            throw HostSecretStoreException.Unavailable("test store is locked")
    }

    @Test
    fun hostStoreIsPlatformAndLeavesNothing() = runBlocking {
        val store = MapStore()
        Rustket.withHostSecrets(HostLibrary.tempDirs(), store).use { rustket ->
            assertEquals(SecretsBackend.PLATFORM, rustket.secretsStatus().backend)
            assertTrue("the probe never wrote", store.writes.get() > 0)
            assertTrue("entries left: ${store.entries.keys}", store.entries.isEmpty())
            assertEquals(SecretsBackend.PLATFORM, rustket.secretsStatus().backend)
        }
    }

    @Test
    fun failingHostStoreIsMemory() = runBlocking {
        Rustket.withHostSecrets(HostLibrary.tempDirs(), LockedStore()).use { rustket ->
            assertEquals(SecretsBackend.MEMORY, rustket.secretsStatus().backend)
        }
    }

    @Test
    fun memorySecretsAreMemory() = runBlocking {
        Rustket.withMemorySecrets(HostLibrary.tempDirs()).use { rustket ->
            assertEquals(SecretsBackend.MEMORY, rustket.secretsStatus().backend)
        }
    }

    @Test
    fun appleKeychainIsUnsupported() {
        try {
            Rustket.withAppleKeychain(HostLibrary.tempDirs(), null).close()
            fail("withAppleKeychain succeeded off iOS")
        } catch (e: FfiException.Unsupported) {
            // expected
        }
    }
}

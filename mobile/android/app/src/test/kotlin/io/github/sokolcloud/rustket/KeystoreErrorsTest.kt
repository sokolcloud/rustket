package io.github.sokolcloud.rustket

import io.github.sokolcloud.rustket.KeystoreErrors.ERROR_KEY_CORRUPTED
import io.github.sokolcloud.rustket.KeystoreErrors.ERROR_KEY_DOES_NOT_EXIST
import io.github.sokolcloud.rustket.KeystoreErrors.KeyStoreError
import io.github.sokolcloud.rustket.KeystoreErrors.MISSING_KEY_LOOKUPS
import io.github.sokolcloud.rustket.KeystoreErrors.MISSING_KEY_MILLIS
import io.github.sokolcloud.rustket.KeystoreErrors.Verdict.KEY_GONE
import io.github.sokolcloud.rustket.KeystoreErrors.Verdict.TRANSIENT
import io.github.sokolcloud.rustket.KeystoreErrors.classify
import io.github.sokolcloud.rustket.KeystoreErrors.mayGenerate
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class KeystoreErrorsTest {
    // android.security.KeyStoreException codes (API 33).
    private val internalSystemError = 4
    private val keymintFailure = 10
    private val keystoreFailure = 11

    @Test
    fun permanentlyInvalidatedKeyIsGoneOnEveryApiLevel() {
        for (api in listOf(26, 30, 31, 32, 33, 36)) {
            assertEquals("API $api", KEY_GONE, classify(api, true, null))
        }
    }

    @Test
    fun belowApi33EverythingElseIsTransient() {
        for (api in listOf(26, 30, 32)) {
            assertEquals(TRANSIENT, classify(api, false, null))
            // A KeyStoreException code is not public below API 33 and is ignored.
            assertEquals(TRANSIENT, classify(api, false, KeyStoreError(ERROR_KEY_CORRUPTED, false)))
        }
    }

    @Test
    fun api33PermanentKeyErrorsMeanTheKeyIsGone() {
        assertEquals(KEY_GONE, classify(33, false, KeyStoreError(ERROR_KEY_CORRUPTED, false)))
        assertEquals(KEY_GONE, classify(33, false, KeyStoreError(ERROR_KEY_DOES_NOT_EXIST, false)))
        assertEquals(KEY_GONE, classify(36, false, KeyStoreError(ERROR_KEY_CORRUPTED, false)))
    }

    @Test
    fun api33TransientOrOtherErrorsKeepTheKey() {
        assertEquals(TRANSIENT, classify(33, false, null))
        assertEquals(TRANSIENT, classify(33, false, KeyStoreError(ERROR_KEY_CORRUPTED, true)))
        assertEquals(TRANSIENT, classify(33, false, KeyStoreError(ERROR_KEY_DOES_NOT_EXIST, true)))
        for (code in listOf(internalSystemError, keymintFailure, keystoreFailure)) {
            assertEquals("code $code", TRANSIENT, classify(33, false, KeyStoreError(code, false)))
        }
    }

    @Test
    fun keystore2AlwaysGeneratesForAMissingKey() {
        assertTrue(mayGenerate(31, true, 1, 0))
        assertTrue(mayGenerate(36, true, 1, 0))
    }

    @Test
    fun withoutEntriesAMissingKeyIsAlwaysGenerated() {
        assertTrue(mayGenerate(26, false, 1, 0))
        assertTrue(mayGenerate(30, false, 1, 0))
    }

    @Test
    fun keystore1WithEntriesTrustsAMissingKeyOnlyWhenItLasts() {
        assertFalse(mayGenerate(30, true, 1, 0))
        assertFalse(mayGenerate(30, true, MISSING_KEY_LOOKUPS - 1, MISSING_KEY_MILLIS * 10))
        assertFalse(mayGenerate(30, true, MISSING_KEY_LOOKUPS * 10, MISSING_KEY_MILLIS - 1))
        assertTrue(mayGenerate(26, true, MISSING_KEY_LOOKUPS, MISSING_KEY_MILLIS))
    }
}

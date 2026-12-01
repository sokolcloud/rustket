package io.github.sokolcloud.rustket

/**
 * The decisions of [KeystoreSecretStore] about keystore errors, on plain inputs so they run on
 * the JVM: the store extracts these inputs from the Android exceptions.
 */
internal object KeystoreErrors {
    /** `android.security.KeyStoreException.ERROR_KEY_DOES_NOT_EXIST` (API 33). */
    const val ERROR_KEY_DOES_NOT_EXIST = 6

    /** `android.security.KeyStoreException.ERROR_KEY_CORRUPTED` (API 33). */
    const val ERROR_KEY_CORRUPTED = 7

    /** Keystore 2 (API 31) returns no key only for KEY_NOT_FOUND. */
    const val KEYSTORE2_API = 31

    /** `android.security.KeyStoreException` and its public error codes (API 33). */
    const val ERROR_CODES_API = 33

    /** Missing-key lookups, and how long they must last, before keystore 1 is believed. */
    const val MISSING_KEY_LOOKUPS = 3
    const val MISSING_KEY_MILLIS = 30_000L

    enum class Verdict {
        /** May pass (a busy or restarting keystore): keep the key and the entries. */
        TRANSIENT,

        /** The key can never be used again: drop it and the entries encrypted with it. */
        KEY_GONE,
    }

    /** What an `android.security.KeyStoreException` in the cause chain says (API 33+). */
    data class KeyStoreError(val numericErrorCode: Int, val transientFailure: Boolean)

    /**
     * Classifies an error of a key lookup or of `Cipher.init`.
     *
     * [permanentlyInvalidated]: the error is a `KeyPermanentlyInvalidatedException`. Cipher.init
     * throws it on every API level only for a key the keystore reports as invalidated or (keystore
     * 2) not found; a lookup never does (it is rethrown as a bare UnrecoverableKeyException).
     * [keyStoreError]: the `android.security.KeyStoreException` in the cause chain, read only on
     * API 33+ (below, it has no public error code and is ignored).
     */
    fun classify(
        apiLevel: Int,
        permanentlyInvalidated: Boolean,
        keyStoreError: KeyStoreError?,
    ): Verdict {
        if (permanentlyInvalidated) return Verdict.KEY_GONE
        if (apiLevel >= ERROR_CODES_API && keyStoreError != null &&
            !keyStoreError.transientFailure &&
            (keyStoreError.numericErrorCode == ERROR_KEY_CORRUPTED ||
                keyStoreError.numericErrorCode == ERROR_KEY_DOES_NOT_EXIST)
        ) {
            return Verdict.KEY_GONE
        }
        return Verdict.TRANSIENT
    }

    /**
     * Whether a key may be generated after a lookup found none.
     *
     * Keystore 1 (API below 31) also reports no key when its daemon cannot be reached, and
     * generating deletes the existing key first. So while encrypted entries exist, a missing key
     * is believed only after [missingLookups] lookups (each repeated with a fresh KeyStore) over at
     * least [missingForMillis], so a daemon restart cannot replace the real key; a key that is
     * really gone (its entries can never be decrypted) is still replaced in the end.
     */
    fun mayGenerate(
        apiLevel: Int,
        entriesStored: Boolean,
        missingLookups: Int,
        missingForMillis: Long,
    ): Boolean =
        apiLevel >= KEYSTORE2_API || !entriesStored ||
            (missingLookups >= MISSING_KEY_LOOKUPS && missingForMillis >= MISSING_KEY_MILLIS)
}

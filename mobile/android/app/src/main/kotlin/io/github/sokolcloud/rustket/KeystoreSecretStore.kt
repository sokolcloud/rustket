package io.github.sokolcloud.rustket

import android.annotation.SuppressLint
import android.content.Context
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.os.Build
import android.os.SystemClock
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import android.util.Log
import androidx.annotation.RequiresApi
import androidx.annotation.VisibleForTesting
import io.github.sokolcloud.rustket.ffi.HostSecretStore
import io.github.sokolcloud.rustket.ffi.HostSecretStoreException
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.InvalidKeyException
import java.security.KeyStore
import java.security.MessageDigest
import java.security.ProviderException
import java.security.UnrecoverableKeyException
import java.util.Base64
import javax.crypto.AEADBadTagException
import javax.crypto.BadPaddingException
import javax.crypto.Cipher
import javax.crypto.IllegalBlockSizeException
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * The host secret store of the Rust core: values encrypted with one AES-256-GCM key of the
 * AndroidKeyStore, kept in a private SharedPreferences file.
 *
 * The key needs no user authentication, so a push notification can be decrypted while the user
 * is away. Entries are stored as Base64(IV || ciphertext) under a name derived from service and
 * account, with service + 0x00 + account as the additional authenticated data, so an entry
 * copied under another name does not decrypt.
 *
 * The file must never be backed up (the app's backup rules exclude every domain): the key cannot
 * leave the device, so a restored copy could not be decrypted anywhere.
 *
 * Keystore errors that may pass (a busy or restarting keystore daemon) are reported as
 * Unavailable and leave the key and the entries alone. An entry that fails its authentication
 * check, or a damaged one, is removed. A key the keystore reports as permanently unusable
 * ([KeystoreErrors.classify]) is deleted together with every entry (none can be decrypted any
 * more) and reported as Failure; the next write creates a new key. A key lookup that finds no
 * key is not trusted on API 26 to 30 while entries exist (see [KeystoreErrors.mayGenerate]).
 * Every instance shares one lock and one key cache, because the key alias and the file are the
 * same for the whole process.
 *
 * Values never reach a log line or an exception text.
 */
class KeystoreSecretStore(context: Context) : HostSecretStore {
    private val appContext = context.applicationContext
    private val prefs: SharedPreferences =
        appContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    override fun get(service: String, account: String): ByteArray? = synchronized(lock) {
        val name = entryName(service, account)
        val stored = prefs.getString(name, null) ?: return null
        val blob = decodeOrNull(stored)
        if (blob == null || blob.size < IV_BYTES + TAG_BYTES) {
            remove(name)
            throw HostSecretStoreException.Failure("a stored entry is damaged and was removed")
        }
        // No key is not proof that the key is gone (keystore 1 says so when its daemon cannot be
        // reached): keep the entry. If the key is really gone, the next set creates one and this
        // entry is removed when it fails its authentication check.
        val key = key(create = false)
            ?: throw HostSecretStoreException.Unavailable("no keystore key for a stored entry")
        val cipher = try {
            Cipher.getInstance(TRANSFORMATION).apply {
                init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BYTES * 8, blob, 0, IV_BYTES))
            }
        } catch (e: InvalidKeyException) {
            // Includes KeyPermanentlyInvalidatedException.
            throw keyError("cipher init", e)
        } catch (e: GeneralSecurityException) {
            throw unavailable("cipher init", e)
        } catch (e: ProviderException) {
            throw unavailable("cipher init", e)
        }
        try {
            cipher.updateAAD(aad(service, account))
            cipher.doFinal(blob, IV_BYTES, blob.size - IV_BYTES)
        } catch (e: AEADBadTagException) {
            // Tampered data or a different key.
            remove(name)
            throw HostSecretStoreException.Failure(
                "a stored entry cannot be decrypted and was removed",
            )
        } catch (e: BadPaddingException) {
            // AndroidKeyStore reports other keystore errors at doFinal as BadPaddingException
            // (INVALID_ARGUMENT) or IllegalBlockSizeException: the entry may be intact.
            throw unavailable("decrypt", e)
        } catch (e: IllegalBlockSizeException) {
            throw unavailable("decrypt", e)
        } catch (e: ProviderException) {
            throw unavailable("decrypt", e)
        }
    }

    override fun set(service: String, account: String, value: ByteArray): Unit = synchronized(lock) {
        val blob = encrypt(service, account, value)
        val ok = prefs.edit()
            .putString(entryName(service, account), Base64.getEncoder().encodeToString(blob))
            .commit()
        if (!ok) {
            throw HostSecretStoreException.Failure("the secrets file could not be written")
        }
    }

    override fun delete(service: String, account: String): Boolean = synchronized(lock) {
        val name = entryName(service, account)
        if (!prefs.contains(name)) return false
        remove(name)
        true
    }

    /** IV || ciphertext; the cipher picks the IV. Called with [lock] held. */
    private fun encrypt(service: String, account: String, value: ByteArray): ByteArray {
        val key = key(create = true)
            ?: throw HostSecretStoreException.Unavailable("no keystore key")
        val cipher = try {
            Cipher.getInstance(TRANSFORMATION).apply { init(Cipher.ENCRYPT_MODE, key) }
        } catch (e: InvalidKeyException) {
            throw keyError("cipher init", e)
        } catch (e: GeneralSecurityException) {
            throw unavailable("cipher init", e)
        } catch (e: ProviderException) {
            throw unavailable("cipher init", e)
        }
        try {
            cipher.updateAAD(aad(service, account))
            val ciphertext = cipher.doFinal(value)
            val iv = cipher.iv
            if (iv == null || iv.size != IV_BYTES) {
                throw HostSecretStoreException.Failure("unexpected IV length from the keystore")
            }
            return iv + ciphertext
        } catch (e: GeneralSecurityException) {
            throw unavailable("encrypt", e)
        } catch (e: ProviderException) {
            throw unavailable("encrypt", e)
        }
    }

    /**
     * The keystore key, generated on first use when [create] (and [KeystoreErrors.mayGenerate]
     * allows it, otherwise Unavailable); null when none is found and not [create]. Called with
     * [lock] held.
     */
    private fun key(create: Boolean): SecretKey? {
        cachedKey?.let { return it }
        // On API 31+ (keystore 2) null means KEY_NOT_FOUND. On API 26 to 30 (keystore 1) it also
        // means that the keystore daemon could not be reached.
        var existing = lookUpKey()
        val oldKeystore = Build.VERSION.SDK_INT < Build.VERSION_CODES.S
        val entriesStored = create && oldKeystore && entriesStored()
        if (existing == null && entriesStored) existing = lookUpKey()
        if (existing != null) {
            missingLookups = 0
            cachedKey = existing
            return existing
        }
        if (!create) return null
        if (entriesStored) {
            val now = SystemClock.elapsedRealtime()
            if (missingLookups == 0) missingSince = now
            missingLookups++
            if (!KeystoreErrors.mayGenerate(
                    Build.VERSION.SDK_INT, true, missingLookups, now - missingSince,
                )
            ) {
                throw HostSecretStoreException.Unavailable(
                    "no keystore key found while entries exist; not replacing it yet",
                )
            }
            Log.w(TAG, "keystore key still missing with entries stored, creating a new one")
        }
        val key = generateKey()
        missingLookups = 0
        cachedKey = key
        return key
    }

    /** One lookup with a freshly loaded KeyStore. Called with [lock] held. */
    private fun lookUpKey(): SecretKey? = try {
        androidKeyStore().getKey(KEY_ALIAS, null) as? SecretKey
    } catch (e: UnrecoverableKeyException) {
        // A keystore error while reading the key, or (bare, without a cause) an invalidated key.
        throw keyError("key lookup", e)
    } catch (e: GeneralSecurityException) {
        throw unavailable("key lookup", e)
    } catch (e: ProviderException) {
        throw unavailable("key lookup", e)
    }

    /**
     * The exception for a key-related error: Unavailable when it may pass (the key and the
     * entries stay; the cached key is looked up again next time), Failure after deleting the key
     * and every entry when the key is permanently gone. Called with [lock] held.
     */
    private fun keyError(what: String, e: GeneralSecurityException): HostSecretStoreException =
        when (verdict(e)) {
            KeystoreErrors.Verdict.TRANSIENT -> {
                cachedKey = null
                unavailable(what, e)
            }
            KeystoreErrors.Verdict.KEY_GONE -> {
                Log.w(TAG, "keystore key permanently unusable ($what: ${e.javaClass.simpleName}), removing it and the entries")
                dropKeyAndEntries()
                HostSecretStoreException.Failure(
                    "the keystore key is permanently unusable; it and the stored entries were removed",
                )
            }
        }

    private fun verdict(e: Exception): KeystoreErrors.Verdict = KeystoreErrors.classify(
        Build.VERSION.SDK_INT,
        e is KeyPermanentlyInvalidatedException,
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) keyStoreError(e) else null,
    )

    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    private fun keyStoreError(e: Exception): KeystoreErrors.KeyStoreError? =
        generateSequence(e.cause) { it.cause }
            .take(MAX_CAUSES)
            .filterIsInstance<android.security.KeyStoreException>()
            .firstOrNull()
            ?.let { KeystoreErrors.KeyStoreError(it.numericErrorCode, it.isTransientFailure) }

    private fun entriesStored(): Boolean = prefs.all.keys.any { it.startsWith(ENTRY_PREFIX) }

    private fun generateKey(): SecretKey {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P &&
            appContext.packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)
        ) {
            try {
                return generateStrongBoxKey()
            } catch (e: StrongBoxUnavailableException) {
                Log.i(TAG, "StrongBox unavailable, using the TEE keystore")
            } catch (e: GeneralSecurityException) {
                Log.i(TAG, "StrongBox key generation failed (${e.javaClass.simpleName}), using the TEE keystore")
            } catch (e: ProviderException) {
                Log.i(TAG, "StrongBox key generation failed (${e.javaClass.simpleName}), using the TEE keystore")
            }
        }
        return try {
            generate(keySpec().build())
        } catch (e: GeneralSecurityException) {
            throw unavailable("key generation", e)
        } catch (e: ProviderException) {
            throw unavailable("key generation", e)
        }
    }

    @RequiresApi(Build.VERSION_CODES.P)
    private fun generateStrongBoxKey(): SecretKey =
        generate(keySpec().setIsStrongBoxBacked(true).build())

    private fun keySpec(): KeyGenParameterSpec.Builder =
        KeyGenParameterSpec.Builder(
            KEY_ALIAS,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setRandomizedEncryptionRequired(true)
            .setUserAuthenticationRequired(false)

    private fun generate(spec: KeyGenParameterSpec): SecretKey {
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE)
        generator.init(spec)
        return generator.generateKey()
    }

    /**
     * Removes every entry, then the key. In this order a failure to delete the key leaves no
     * entries behind that would make keystore 1 lookups distrust a missing key; the unusable key
     * is then classified again at its next use.
     */
    @SuppressLint("UseKtx")
    private fun dropKeyAndEntries() {
        val names = prefs.all.keys.filter { it.startsWith(ENTRY_PREFIX) }
        if (names.isNotEmpty()) {
            val editor = prefs.edit()
            names.forEach { editor.remove(it) }
            if (!editor.commit()) {
                throw HostSecretStoreException.Failure("the secrets file could not be written")
            }
        }
        cachedKey = null
        missingLookups = 0
        try {
            androidKeyStore().deleteEntry(KEY_ALIAS)
        } catch (e: GeneralSecurityException) {
            throw unavailable("key removal", e)
        } catch (e: ProviderException) {
            throw unavailable("key removal", e)
        }
    }

    private fun androidKeyStore(): KeyStore = try {
        KeyStore.getInstance(KEYSTORE).apply { load(null) }
    } catch (e: GeneralSecurityException) {
        throw unavailable("keystore", e)
    } catch (e: IOException) {
        throw unavailable("keystore", e)
    } catch (e: ProviderException) {
        throw unavailable("keystore", e)
    }

    // The KTX edit {} discards the result of commit(), which is checked here.
    @SuppressLint("UseKtx")
    private fun remove(name: String) {
        if (!prefs.edit().remove(name).commit()) {
            throw HostSecretStoreException.Failure("the secrets file could not be written")
        }
    }

    companion object {
        /** Guards the file, the key and [cachedKey] for every instance in the process. */
        private val lock = Any()

        // Guarded by lock.
        private var cachedKey: SecretKey? = null

        // Guarded by lock: keystore 1 lookups in a row that found no key while entries exist,
        // and the elapsedRealtime of the first of them.
        private var missingLookups = 0
        private var missingSince = 0L

        private const val MAX_CAUSES = 8
        private const val ENTRY_PREFIX = "v1."

        private const val TAG = "KeystoreSecretStore"
        private const val KEYSTORE = "AndroidKeyStore"
        private const val KEY_ALIAS = "rustket.secrets.v1"
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val IV_BYTES = 12
        private const val TAG_BYTES = 16

        @VisibleForTesting
        internal const val PREFS_NAME = "rustket_secrets"

        /** The SharedPreferences key of an entry: a SHA-256 of service and account. */
        @VisibleForTesting
        internal fun entryName(service: String, account: String): String {
            val digest = MessageDigest.getInstance("SHA-256").digest(aad(service, account))
            return ENTRY_PREFIX + Base64.getUrlEncoder().withoutPadding().encodeToString(digest)
        }

        private fun aad(service: String, account: String): ByteArray =
            service.toByteArray(Charsets.UTF_8) + 0.toByte() + account.toByteArray(Charsets.UTF_8)

        private fun decodeOrNull(stored: String): ByteArray? = try {
            Base64.getDecoder().decode(stored)
        } catch (e: IllegalArgumentException) {
            null
        }

        // Keystore exception texts name the operation and the keystore error, never data.
        private fun unavailable(what: String, e: Exception) = HostSecretStoreException.Unavailable(
            "$what: ${e.javaClass.simpleName}${e.message?.let { ": $it" } ?: ""}",
        )
    }
}

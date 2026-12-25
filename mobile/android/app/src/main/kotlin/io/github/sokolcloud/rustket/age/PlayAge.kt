package io.github.sokolcloud.rustket.age

import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import com.google.android.play.agesignals.AgeSignalsAccessRequest
import com.google.android.play.agesignals.AgeSignalsException
import com.google.android.play.agesignals.AgeSignalsManager
import com.google.android.play.agesignals.AgeSignalsManagerFactory
import com.google.android.play.agesignals.AgeSignalsRequest
import com.google.android.play.agesignals.ApplicableAgeFeaturesRequest
import com.google.android.play.agesignals.model.AgeSignalsErrorCode
import com.google.android.play.agesignals.model.AgeSignalsStatus
import com.google.android.play.agesignals.model.ApplicableAgeFeature
import io.github.sokolcloud.rustket.app.AgeAccess
import io.github.sokolcloud.rustket.app.AgeCalls
import io.github.sokolcloud.rustket.app.AgeFailure
import io.github.sokolcloud.rustket.await

/** Google Play as the person sees it: its package and its name (the same in every language). */
object PlayStore {
    const val PACKAGE = "com.android.vending"
    const val NAME = "Google Play"

    fun page(packageName: String): String = "https://play.google.com/store/apps/details?id=$packageName"
}

/**
 * The Play Age Signals library: the one place that names it. [activity] is the app's started
 * activity now, read for the one call that needs it and never kept.
 */
class PlayAge(
    private val installer: () -> String?,
    private val activity: () -> Activity?,
    manager: () -> AgeSignalsManager,
) : AgeCalls {
    private val manager by lazy(manager)

    constructor(context: Context, activity: () -> Activity?) :
        this({ installerOf(context) }, activity, { AgeSignalsManagerFactory.create(context.applicationContext) })

    override fun fromStore(): Boolean = installer() == PlayStore.PACKAGE

    override suspend fun mandatory(): Boolean = named {
        val result = manager.getApplicableAgeFeatures(ApplicableAgeFeaturesRequest.builder().build()).await()
        ApplicableAgeFeature.MANDATORY_SHARING in result.features()
    }

    override suspend fun access(): AgeAccess = named {
        val result = manager.requestAgeSignalsAccess(accessRequest()).await()
        when (result.ageSignalsStatus()) {
            AgeSignalsStatus.SHARED -> AgeAccess.SHARED
            AgeSignalsStatus.VERIFICATION_REQUIRED -> AgeAccess.VERIFICATION_REQUIRED
            else -> AgeAccess.OTHER
        }
    }

    /** With none started (a rotation, or the app was left) the call fails and is made again. */
    private fun accessRequest(): AgeSignalsAccessRequest =
        AgeSignalsAccessRequest.builder().setActivity(activity() ?: throw AgeFailure(null, retryable = true)).build()

    override suspend fun upper(): Int? = named {
        manager.checkAgeSignals(AgeSignalsRequest.builder().build()).await().ageUpper()
    }

    private inline fun <T> named(call: () -> T): T = try {
        call()
    } catch (e: AgeSignalsException) {
        throw failure(e.errorCode)
    }

    companion object {
        /** The names of the library's error codes, and which of them Google calls retryable. */
        private val CODES = mapOf(
            AgeSignalsErrorCode.API_NOT_AVAILABLE to ("API_NOT_AVAILABLE" to true),
            AgeSignalsErrorCode.PLAY_STORE_NOT_FOUND to ("PLAY_STORE_NOT_FOUND" to true),
            AgeSignalsErrorCode.NETWORK_ERROR to ("NETWORK_ERROR" to true),
            AgeSignalsErrorCode.PLAY_SERVICES_NOT_FOUND to ("PLAY_SERVICES_NOT_FOUND" to true),
            AgeSignalsErrorCode.CANNOT_BIND_TO_SERVICE to ("CANNOT_BIND_TO_SERVICE" to true),
            AgeSignalsErrorCode.PLAY_STORE_VERSION_OUTDATED to ("PLAY_STORE_VERSION_OUTDATED" to true),
            AgeSignalsErrorCode.PLAY_SERVICES_VERSION_OUTDATED to ("PLAY_SERVICES_VERSION_OUTDATED" to true),
            AgeSignalsErrorCode.CLIENT_TRANSIENT_ERROR to ("CLIENT_TRANSIENT_ERROR" to true),
            AgeSignalsErrorCode.APP_NOT_OWNED to ("APP_NOT_OWNED" to false),
            AgeSignalsErrorCode.SDK_VERSION_OUTDATED to ("SDK_VERSION_OUTDATED" to false),
            AgeSignalsErrorCode.DEVICE_NOT_SUPPORTED to ("DEVICE_NOT_SUPPORTED" to false),
            AgeSignalsErrorCode.INTERNAL_ERROR to ("INTERNAL_ERROR" to false),
        )

        private fun failure(code: Int): AgeFailure {
            val (name, retryable) = CODES[code] ?: (null to false)
            return AgeFailure(name, retryable)
        }

        private fun installerOf(context: Context): String? = try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                context.packageManager.getInstallSourceInfo(context.packageName).installingPackageName
            } else {
                @Suppress("DEPRECATION")
                context.packageManager.getInstallerPackageName(context.packageName)
            }
        } catch (_: PackageManager.NameNotFoundException) {
            null
        }
    }
}

package io.github.sokolcloud.rustket.push

import android.content.Context
import com.google.firebase.FirebaseApp
import com.google.firebase.FirebaseOptions
import com.google.firebase.installations.FirebaseInstallations
import com.google.firebase.messaging.FirebaseMessaging
import io.github.sokolcloud.rustket.BuildConfig
import io.github.sokolcloud.rustket.app.PushConfig
import io.github.sokolcloud.rustket.app.PushMessaging
import io.github.sokolcloud.rustket.await

/**
 * Firebase's token and installation calls, and Firebase's set-up: the one place that names
 * `FirebaseMessaging` and `FirebaseInstallations`. Firebase is set up by the app itself
 * ([ensureApp]) from the build's four values, only when they are all there and only when it is
 * first needed (a token wanted or to be deleted, [io.github.sokolcloud.rustket.app.PushTokens], or
 * a message delivered for a token asked before): the manifest removes Firebase's start-up provider
 * and turns its automatic token off.
 */
class FirebasePush(private val context: Context) : PushMessaging {
    override suspend fun token(): String {
        check(ensureApp(context)) { "no Firebase project in this build" }
        return FirebaseMessaging.getInstance().token.await()
    }

    override suspend fun deleteToken() {
        check(ensureApp(context)) { "no Firebase project in this build" }
        FirebaseMessaging.getInstance().deleteToken().await()
    }

    override suspend fun deleteInstallation() {
        check(ensureApp(context)) { "no Firebase project in this build" }
        FirebaseInstallations.getInstance().delete().await()
    }

    companion object {
        /** The build's Firebase project (empty values: none). */
        val config = PushConfig(
            appId = BuildConfig.RUSTKET_FCM_APP_ID,
            apiKey = BuildConfig.RUSTKET_FCM_API_KEY,
            projectId = BuildConfig.RUSTKET_FCM_PROJECT_ID,
            senderId = BuildConfig.RUSTKET_FCM_SENDER_ID,
        )

        private val lock = Any()

        /** Sets up Firebase's default app once, when the build has a project; whether it is set up. */
        fun ensureApp(context: Context): Boolean {
            if (!config.configured) return false
            synchronized(lock) {
                if (FirebaseApp.getApps(context).none { it.name == FirebaseApp.DEFAULT_APP_NAME }) {
                    val options = FirebaseOptions.Builder()
                        .setApplicationId(config.appId)
                        .setApiKey(config.apiKey)
                        .setProjectId(config.projectId)
                        .setGcmSenderId(config.senderId)
                        .build()
                    FirebaseApp.initializeApp(context.applicationContext, options)
                }
            }
            return true
        }
    }
}

package io.github.sokolcloud.rustket.push

import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import io.github.sokolcloud.rustket.RustketApp
import kotlinx.coroutines.runBlocking

/**
 * Firebase's delivery of a data message (Rustket's gateway sends data-only messages) and of a
 * new device token. Not exported. A message is read by the facade (`push_note`) and shown by the
 * app's rules ([io.github.sokolcloud.rustket.app.AppCore.pushArrived]); nothing is recorded and
 * no network is used here. Firebase calls [onMessageReceived] and [onDeletedMessages] on a thread
 * of its own, so a wait for the core's start (at most 15 s after the process's) blocks no screen.
 */
class PushService : FirebaseMessagingService() {
    override fun onCreate() {
        // Firebase is set up by the app, not by a start-up provider: before the service's own
        // set-up reads it.
        FirebasePush.ensureApp(this)
        super.onCreate()
        (application as RustketApp).ranBefore = true
    }

    override fun onMessageReceived(message: RemoteMessage) {
        val app = application as RustketApp
        runBlocking { app.core.pushArrived(message.data, message.sentTime) }
    }

    /** Firebase dropped the messages it kept for this phone. */
    override fun onDeletedMessages() {
        val app = application as RustketApp
        runBlocking { app.core.pushesDropped() }
    }

    override fun onNewToken(token: String) {
        (application as RustketApp).core.pushTokenRenewed()
    }
}

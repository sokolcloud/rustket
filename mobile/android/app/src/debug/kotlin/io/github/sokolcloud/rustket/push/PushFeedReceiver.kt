package io.github.sokolcloud.rustket.push

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import io.github.sokolcloud.rustket.RustketApp
import kotlin.concurrent.thread
import kotlinx.coroutines.runBlocking

/**
 * Debug builds only (src/debug): hands a broadcast's string extras to the same path as a push
 * that Firebase delivers ([PushService]), sent at its long extra `sent` (without it: not known),
 * for the emulator, which has no Google services. Only
 * the shell can send it (the manifest guards it with DUMP). Runs off the main thread, since the
 * path waits for the core's start.
 */
class PushFeedReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val extras = intent.extras ?: return
        val data = extras.keySet().mapNotNull { key -> extras.getString(key)?.let { key to it } }.toMap()
        val app = context.applicationContext as RustketApp
        val pending = goAsync()
        thread(name = "rustket-push-feed") {
            try {
                runBlocking { app.core.pushArrived(data, extras.getLong("sent")) }
            } finally {
                pending.finish()
            }
        }
    }
}

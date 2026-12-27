package io.github.sokolcloud.rustket.push

import android.app.KeyguardManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Process
import android.os.SystemClock
import androidx.core.app.RemoteInput
import io.github.sokolcloud.rustket.RustketApp
import io.github.sokolcloud.rustket.app.ActionExtras
import io.github.sokolcloud.rustket.app.ActionRules
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/**
 * "Reply" and "Mark as read" of a notification ([ActionIntents]). Not exported. The work is the
 * app's ([io.github.sokolcloud.rustket.app.NotificationActions]); the broadcast is held until it
 * ended, so that the process is not frozen before.
 */
class ActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val act = ActionExtras.read(intent::getStringExtra) ?: return
        val app = context.applicationContext as RustketApp
        val actions = app.core.notificationActions
        val now = SystemClock.elapsedRealtime()
        val age = ActionRules.age(app.ranBefore, now - Process.getStartElapsedRealtime(), now - app.madeAt)
        app.ranBefore = true
        val bound = ActionRules.bound(age)
        val run: suspend () -> Unit = when (intent.action) {
            ActionExtras.REPLY -> {
                val text = RemoteInput.getResultsFromIntent(intent)?.getCharSequence(ActionExtras.TEXT)?.toString() ?: return
                // Read here, at the press.
                val locked = context.getSystemService(KeyguardManager::class.java).isDeviceLocked
                suspend { actions.reply(act, text, locked, bound) }
            }
            ActionExtras.READ -> suspend { actions.read(act, bound) }
            else -> return
        }
        val pending = goAsync()
        CoroutineScope(Dispatchers.Default).launch {
            try {
                withTimeoutOrNull(ActionRules.hold(age)) { run() }
            } finally {
                pending.finish()
            }
        }
    }
}

package io.github.sokolcloud.rustket.uploads

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import io.github.sokolcloud.rustket.RustketApp

/** "Cancel" of the notification that shows the files being sent. Not exported. */
class UploadCancelReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) =
        (context.applicationContext as RustketApp).core.uploads.cancelAll()
}

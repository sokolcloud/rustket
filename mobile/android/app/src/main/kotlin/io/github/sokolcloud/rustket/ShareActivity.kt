package io.github.sokolcloud.rustket

import android.app.ActivityManager
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.lifecycle.lifecycleScope
import io.github.sokolcloud.rustket.app.PickedRules
import io.github.sokolcloud.rustket.app.ShareRules
import io.github.sokolcloud.rustket.app.SharedContent
import io.github.sokolcloud.rustket.ui.ContentPicked
import kotlinx.coroutines.launch

/**
 * The way in from another app's "Share". An activity of its own, which shows nothing and stands in the task of the
 * app that shares: so Back leads there, what was shared never becomes the intent of the app's own task (which
 * Recents keeps and gives again), and the app's one activity keeps the room and the text it shows. It hands the
 * content to the core in memory, brings the app to the front and stays, out of sight, only while the files are
 * copied: the permission to read them ends with it.
 *
 * An app that runs in the app's own task (a viewer that a room's file was opened in) leaves it no task of its own:
 * bringing the app to the front would end it there. It then starts once more, in one ([movedToTaskOfItsOwn]).
 */
class ShareActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Nothing is seen of it: in a split window the app under it goes on taking touches (Android 8; later versions let none through).
        window.addFlags(WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE)
        val core = (application as RustketApp).core
        val takes = ShareRules.takes(intent.action, intent.flags, restored = savedInstanceState != null)
        val within = inOwnTask()
        if (takes && within && movedToTaskOfItsOwn()) return finish()
        if (takes) {
            core.takeShare(
                content().map { ContentPicked(applicationContext.contentResolver, it, "$packageName.files") },
                within || intent.getBooleanExtra(EXTRA_WITHIN, false),
            )
            if (!within) toFront()
        }
        lifecycleScope.launch {
            core.shareCopied()
            // In the app's own task this one ends with it: not before the copies are made.
            if (takes && within) toFront()
            finish()
        }
    }

    /** As the launcher starts it: the app's task gets no other intent than that. */
    private fun toFront() = startActivity(
        Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)
            .setClass(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
    )

    /** Whether an app shares that runs in the main activity's task. */
    private fun inOwnTask(): Boolean = getSystemService(ActivityManager::class.java).appTasks.any { task ->
        try {
            // `persistentId`: the successor `taskId` came with Android 10.
            @Suppress("DEPRECATION")
            task.taskInfo?.let { it.persistentId == taskId && it.baseIntent.component?.className == MainActivity::class.java.name } == true
        } catch (_: IllegalArgumentException) {
            // Gone meanwhile.
            false
        }
    }

    /** Starts it again with what was shared and the permission to read it, in a task of its own; false where that cannot be passed on. */
    private fun movedToTaskOfItsOwn(): Boolean = try {
        startActivity(
            Intent(intent).setClass(this, ShareActivity::class.java)
                .setFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_MULTIPLE_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
                .putExtra(EXTRA_WITHIN, true),
        )
        true
    } catch (_: RuntimeException) {
        // An address this app may not pass on, or extras that cannot be unpacked.
        false
    }

    /** The person came back to the other app: nothing unseen may lie over it. */
    override fun onRestart() {
        super.onRestart()
        finish()
    }

    private fun content(): SharedContent<Uri> = ShareRules.read(
        extra = { key ->
            try {
                // Of any type, whatever the other app put there: the rules look at it.
                @Suppress("DEPRECATION")
                intent.extras?.get(key)
            } catch (_: RuntimeException) {
                // Extras that cannot be unpacked.
                null
            }
        },
        address = { it as? Uri },
        readable = {
            PickedRules.readable(it.scheme, it.authority, "$packageName.files") &&
                !ShareRules.own(it.authority, packageName) && !ShareRules.own(it.host, packageName)
        },
    )

    private companion object {
        /** Set by itself alone ([movedToTaskOfItsOwn]); from another app it only keeps Rustket in front on Back. */
        const val EXTRA_WITHIN = "io.github.sokolcloud.rustket.WITHIN"
    }
}

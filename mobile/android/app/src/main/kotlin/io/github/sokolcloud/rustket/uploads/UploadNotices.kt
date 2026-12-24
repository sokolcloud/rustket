package io.github.sokolcloud.rustket.uploads

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.annotation.RequiresApi
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.UploadHold
import io.github.sokolcloud.rustket.app.UploadShown
import io.github.sokolcloud.rustket.app.UploadTexts
import io.github.sokolcloud.rustket.app.UploadsFailed
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.AppLanguage
import io.github.sokolcloud.rustket.l10n.inLanguage
import io.github.sokolcloud.rustket.l10n.textResolver
import io.github.sokolcloud.rustket.push.TapIntents

/** The platform's [UploadHold]. */
object UploadNotices {
    /** The job where the system has it ([JobNotices]); below Android 14 none ([UploadHold.NONE]). */
    fun of(context: Context, language: () -> AppLanguage): UploadHold =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) JobNotices(context.applicationContext, language) else UploadHold.NONE
}

/** A job the system started. */
class StartedJob(val service: UploadJob, val params: JobParameters)

/** The [UploadHold] from Android 14 on: one user-initiated data transfer job ([UploadJob]), as [run] decides. */
@RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
class JobNotices private constructor(val run: JobRun<StartedJob>) : UploadHold by run {
    internal constructor(context: Context, language: () -> AppLanguage) : this(JobRun(AndroidJobs(context, language)))
}

/**
 * The job and its two notifications. They say numbers only: no name of a file, a room or a
 * person, no address. The line of a running job comes after [QUIET_MS]: a small file shows none.
 */
@RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
private class AndroidJobs(
    private val context: Context,
    private val language: () -> AppLanguage,
) : JobSystem<StartedJob> {
    private val manager = context.getSystemService(NotificationManager::class.java)
    private val scheduler = context.getSystemService(JobScheduler::class.java)
    private val main = Handler(Looper.getMainLooper())

    override fun schedule(hold: Int): Boolean = try {
        val result = scheduler.schedule(UploadJob.info(context, hold))
        if (result != JobScheduler.RESULT_SUCCESS) Log.i(TAG, "the upload job was refused")
        result == JobScheduler.RESULT_SUCCESS
    } catch (e: RuntimeException) {
        // Not allowed now, or too many jobs.
        Log.w(TAG, "no upload job: ${e.javaClass.simpleName}")
        false
    }

    override fun unschedule() = scheduler.cancel(UploadJob.JOB_ID)

    override fun finish(job: StartedJob) = job.service.jobFinished(job.params, false)

    override fun line(job: StartedJob, shown: UploadShown) =
        job.service.setNotification(job.params, NOTE_SENDING, sending(shown), UploadJob.LINE_GOES_WITH_JOB)

    override fun afterQuiet(then: () -> Unit) {
        main.postDelayed(then, QUIET_MS)
    }

    override fun mayNotify(): Boolean =
        ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    override fun failureStands(): Boolean = manager.activeNotifications.any { it.id == NOTE_NOT_SENT }

    private fun sending(shown: UploadShown): Notification {
        val local = context.inLanguage(language())
        val texts = textResolver(local)
        ensureChannel(texts.resolve(text("mobile.uploads.title")))
        val cancel = PendingIntent.getBroadcast(
            context,
            0,
            Intent(context, UploadCancelReceiver::class.java),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return builder()
            .setContentTitle(texts.resolve(UploadTexts.sending(shown.count)))
            .setProgress(100, shown.percent ?: 0, shown.percent == null)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
            .setOngoing(true)
            .setContentIntent(TapIntents.app(context))
            .addAction(0, texts.resolve(text("app.cancel")), cancel)
            .build()
    }

    override fun postFailure(failed: UploadsFailed) {
        val local = context.inLanguage(language())
        val texts = textResolver(local)
        ensureChannel(texts.resolve(text("mobile.uploads.title")))
        val target = failed.target
        val notification = builder()
            .setContentTitle(texts.resolve(UploadTexts.failed(failed.count)))
            .setContentText(texts.resolve(text("mobile.uploads.not_sent_hint")))
            .setCategory(NotificationCompat.CATEGORY_ERROR)
            .setAutoCancel(true)
            .setContentIntent(if (target != null) TapIntents.room(context, TAP_TAG, target) else TapIntents.app(context))
            .build()
        manager.notify(NOTE_NOT_SENT, notification)
    }

    override fun clearFailure() = manager.cancel(NOTE_NOT_SENT)

    private fun builder() = NotificationCompat.Builder(context, CHANNEL)
        .setSmallIcon(R.drawable.ic_stat_notify)
        .setOnlyAlertOnce(true)
        .setShowWhen(false)
        .setLocalOnly(true)
        .setVisibility(NotificationCompat.VISIBILITY_PUBLIC)

    /** Quiet and without a mark on the app's icon; again only renames it (the system keeps the person's choices). */
    private fun ensureChannel(name: String) {
        val channel = NotificationChannel(CHANNEL, name, NotificationManager.IMPORTANCE_LOW)
        channel.setShowBadge(false)
        manager.createNotificationChannel(channel)
    }

    private companion object {
        const val TAG = "UploadNotices"
        const val CHANNEL = "uploads"

        /** The notifications' ids; 0 is every push's (`AndroidPush`), which clears by it. */
        const val NOTE_SENDING = 1
        const val NOTE_NOT_SENT = 2

        /** Tells the failure's tap from the taps of a room's messages ([TapIntents.room]). */
        const val TAP_TAG = "upload"

        /** The system gives a started job 10 s for its line. */
        const val QUIET_MS = 3000L
    }
}

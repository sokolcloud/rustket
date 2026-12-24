package io.github.sokolcloud.rustket.uploads

import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Build
import android.os.PersistableBundle
import androidx.annotation.RequiresApi
import io.github.sokolcloud.rustket.RustketApp
import java.util.UUID

/**
 * The user-initiated data transfer job that keeps the process while files are sent. It sends
 * nothing itself: the core's uploads go on, and [io.github.sokolcloud.rustket.app.UploadKeeper]
 * says when it ends.
 */
@RequiresApi(Build.VERSION_CODES.UPSIDE_DOWN_CAKE)
class UploadJob : JobService() {
    private val core get() = (application as RustketApp).core

    override fun onStartJob(params: JobParameters): Boolean {
        val run = (core.uploadHold as? JobNotices)?.run ?: return false
        return run.started(core.uploads, StartedJob(this, params), hold(params), ownProcess = params.extras.getString(EXTRA_PROCESS) == PROCESS_ID)
    }

    /** No network, too long, too hot: the uploads are not stopped; while there are any the job comes back. */
    override fun onStopJob(params: JobParameters): Boolean {
        val run = (core.uploadHold as? JobNotices)?.run ?: return false
        return run.stopped(core.uploads, hold(params))
    }

    /** The core's connections are its own; the job is not bound to a network. */
    override fun onNetworkChanged(params: JobParameters) = Unit

    companion object {
        const val JOB_ID = 1
        const val LINE_GOES_WITH_JOB = JOB_END_NOTIFICATION_POLICY_REMOVE

        private const val EXTRA_PROCESS = "process"
        private const val EXTRA_HOLD = "hold"

        /** This process: a job that names another was scheduled by one that is gone. */
        private val PROCESS_ID = UUID.randomUUID().toString()

        /** Which hold scheduled the job of [params]. */
        private fun hold(params: JobParameters): Int = params.extras.getInt(EXTRA_HOLD)

        /**
         * Any network, also a VPN and one without the Internet (a workspace in a local network).
         * No estimate of the size: it can keep the job from starting on a slow network.
         */
        fun info(context: Context, hold: Int): JobInfo {
            val extras = PersistableBundle()
            extras.putString(EXTRA_PROCESS, PROCESS_ID)
            extras.putInt(EXTRA_HOLD, hold)
            val network = NetworkRequest.Builder()
                .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                .build()
            return JobInfo.Builder(JOB_ID, ComponentName(context, UploadJob::class.java))
                .setUserInitiated(true)
                .setRequiredNetwork(network)
                .setExtras(extras)
                .build()
        }
    }
}

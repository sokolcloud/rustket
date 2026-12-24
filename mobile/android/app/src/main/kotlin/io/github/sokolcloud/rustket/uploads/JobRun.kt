package io.github.sokolcloud.rustket.uploads

import io.github.sokolcloud.rustket.app.UploadHold
import io.github.sokolcloud.rustket.app.UploadKeeper
import io.github.sokolcloud.rustket.app.UploadShown
import io.github.sokolcloud.rustket.app.UploadsFailed

/**
 * What [JobRun] asks of the system, each a plain call. [J] is a job the system started. Called
 * with the run's lock held: nothing here calls the run or the keeper.
 */
interface JobSystem<J> {
    /** Schedules the job for hold [hold] (one that is scheduled is replaced); false when refused. */
    fun schedule(hold: Int): Boolean

    /** Takes back the job that was scheduled. */
    fun unschedule()

    /** [job] is done and does not come again; its line goes with it. */
    fun finish(job: J)

    /** The line of [job] shows [shown]. */
    fun line(job: J, shown: UploadShown)

    /** Runs [then] once a started job has been quiet for long enough to show its line. */
    fun afterQuiet(then: () -> Unit)

    /** The person allows the app's notifications. */
    fun mayNotify(): Boolean

    /** A line about files not sent is on the screen's list, whichever process posted it. */
    fun failureStands(): Boolean

    /** Posts the line about files not sent, in place of the one that stands. */
    fun postFailure(failed: UploadsFailed)

    fun clearFailure()
}

/** The [UploadHold] over one job of the system: which job runs, when its line shows, and what becomes of the line about files not sent. */
class JobRun<J : Any>(private val system: JobSystem<J>) : UploadHold {
    /** A job the system started for hold [hold], and whether its line is shown. */
    private class Run<J>(val job: J, val hold: Int) {
        var line = false
    }

    /** Guards what follows; no call to the keeper is made under it. */
    private val lock = Any()
    private var holds = 0
    private var run: Run<J>? = null
    private var shown = UploadShown(1, null)

    /** The line about files not sent is all this process's own: the return to the app takes it away. */
    private var ownFailure = false

    override fun begin(): Boolean = synchronized(lock) {
        shown = UploadShown(1, null)
        system.schedule(++holds)
    }

    override fun update(shown: UploadShown) = synchronized(lock) {
        this.shown = shown
        val now = run
        if (now != null && now.line) system.line(now.job, shown)
    }

    override fun end() = synchronized(lock) {
        val ended = run
        run = null
        if (ended != null) system.finish(ended.job) else system.unschedule()
    }

    /** The system started [job] for hold [hold]; whether it goes on until [end]. [ownProcess]: this process scheduled it. */
    fun started(keeper: UploadKeeper, job: J, hold: Int, ownProcess: Boolean): Boolean {
        val start = keeper.jobStarted(ownProcess)
        // The process that sent the files died, and its uploads with it: the system started the job again.
        if (start.sayMaybe) showFailed(UploadsFailed(null, null))
        if (!start.run) return false
        val started = Run(job, hold)
        synchronized(lock) {
            run = started
            system.afterQuiet {
                synchronized(lock) {
                    if (run === started) {
                        started.line = true
                        system.line(job, shown)
                    }
                }
            }
        }
        return true
    }

    /** The system stopped the job of hold [hold], its line is gone; whether it is to start it again. */
    fun stopped(keeper: UploadKeeper, hold: Int): Boolean {
        synchronized(lock) { if (run?.hold == hold) run = null }
        return keeper.jobStopped()
    }

    override fun showFailed(failed: UploadsFailed): Unit = synchronized(lock) {
        if (!system.mayNotify()) return
        val stands = system.failureStands()
        if (!says(failed, stands)) return
        // Over an earlier process's line it is the only trace of that one's files too.
        ownFailure = failed.count != null && (ownFailure || !stands)
        system.postFailure(failed)
    }

    /**
     * What this process said goes: the rooms show the files. What an earlier process said is the
     * only trace of them: it stays until it is tapped or wiped away.
     */
    override fun clearFailed(): Unit = synchronized(lock) {
        if (!ownFailure) return
        ownFailure = false
        system.clearFailure()
    }

    internal companion object {
        /** Whether [failed] is posted: "may not have been sent" never takes the place of a line that [stands] (it may say so for sure). */
        fun says(failed: UploadsFailed, stands: Boolean): Boolean = failed.count != null || !stands
    }
}

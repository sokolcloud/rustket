package io.github.sokolcloud.rustket

import android.app.Activity
import android.app.Application
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.ParcelFileDescriptor
import androidx.browser.customtabs.CustomTabsClient
import androidx.core.net.toUri
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import io.github.sokolcloud.rustket.app.text
import java.util.concurrent.atomic.AtomicInteger
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith

/** A browser login in the Auth Tab of the default browser, for which the test package stands in ([StandInBrowser]). */
@RunWith(AndroidJUnit4::class)
class SignInTabTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val app = instrumentation.targetContext.applicationContext as RustketApp
    private val standIn = instrumentation.context.packageName
    private var browser = ""

    /** How often [MainActivity] was resumed: once at its start, once more after each tab. */
    private val resumes = AtomicInteger()
    private val counter = object : Application.ActivityLifecycleCallbacks {
        override fun onActivityResumed(activity: Activity) {
            if (activity is MainActivity) resumes.incrementAndGet()
        }

        override fun onActivityCreated(activity: Activity, state: Bundle?) = Unit
        override fun onActivityStarted(activity: Activity) = Unit
        override fun onActivityPaused(activity: Activity) = Unit
        override fun onActivityStopped(activity: Activity) = Unit
        override fun onActivitySaveInstanceState(activity: Activity, state: Bundle) = Unit
        override fun onActivityDestroyed(activity: Activity) = Unit
    }

    private fun shell(command: String): String =
        ParcelFileDescriptor.AutoCloseInputStream(instrumentation.uiAutomation.executeShellCommand(command))
            .use { it.readBytes().decodeToString().trim() }

    private fun await(what: String, holds: () -> Boolean) {
        val deadline = System.nanoTime() + 30_000_000_000L
        while (!holds()) {
            check(System.nanoTime() < deadline) { "$what: not within 30 s" }
            Thread.sleep(20)
        }
    }

    @Before
    fun standInAsTheBrowser() {
        assumeTrue("the browser role came with Android 10", Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q)
        app.acceptTermsForTest()
        browser = shell("cmd role get-role-holders $ROLE")
        shell("cmd role add-role-holder $ROLE $standIn")
        await("the stand-in as the default browser") {
            app.packageManager.resolveActivity(Intent(Intent.ACTION_VIEW, "https://signin.invalid/".toUri()), PackageManager.MATCH_DEFAULT_ONLY)
                ?.activityInfo?.packageName == standIn
        }
        app.registerActivityLifecycleCallbacks(counter)
    }

    @After
    fun giveTheBrowserBack() {
        app.unregisterActivityLifecycleCallbacks(counter)
        if (browser == standIn) return
        if (browser.isNotEmpty()) shell("cmd role add-role-holder $ROLE $browser") else shell("cmd role remove-role-holder $ROLE $standIn")
    }

    @Test
    fun aLoginComesBackAsTheTabsResultAndAClosedTabBringsNothing() {
        assertTrue(CustomTabsClient.isAuthTabSupported(app, standIn))
        // Another app that opens http addresses does not take the tab away.
        val others = app.packageManager.queryIntentActivities(Intent(Intent.ACTION_VIEW, "http://".toUri()), 0)
        assertTrue(others.any { it.activityInfo.name.endsWith(".OtherApp") })
        val before = app.core.linksTaken.get()
        val activity = instrumentation.startActivitySync(
            Intent(app, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        ) as MainActivity
        try {
            await("the activity") { resumes.get() == 1 }
            instrumentation.runOnMainSync { activity.openInBrowser("https://signin.invalid/closed") }
            await("the return from the closed tab") { resumes.get() == 2 }
            assertEquals(before, app.core.linksTaken.get())

            // A made-up login link nothing waits for: the core answers `Ignored`.
            val link = Uri.encode("rocketchat://auth?host=https://madeup.invalid&userId=madeupUSER&token=madeupTOKEN")
            instrumentation.runOnMainSync { activity.openInBrowser("https://signin.invalid/?return=$link") }
            await("the return from the login") { resumes.get() == 3 }
            assertEquals("the login's link", before + 1, app.core.linksTaken.get())

            // Two taps at once open one tab, which brings one link.
            instrumentation.runOnMainSync {
                activity.openInBrowser("https://signin.invalid/?return=$link")
                activity.openInBrowser("https://signin.invalid/?return=$link")
            }
            await("the return from the login") { resumes.get() == 4 }
            assertEquals("one link for two taps", before + 2, app.core.linksTaken.get())

            // An address that is no web page opens nothing, and the user is told.
            instrumentation.runOnMainSync { activity.openInBrowser("file:///sdcard/page.html") }
            assertTrue(app.core.messages.value.any { it.text == text("app.url_refused") })
        } finally {
            instrumentation.runOnMainSync { activity.finish() }
        }
    }

    private companion object {
        const val ROLE = "android.app.role.BROWSER"
    }
}

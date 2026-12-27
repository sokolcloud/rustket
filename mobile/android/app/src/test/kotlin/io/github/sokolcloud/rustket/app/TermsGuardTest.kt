package io.github.sokolcloud.rustket.app

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Source guards of the terms' gate: every way into the app from outside goes through the one
 * check ([AppCore.fromOutside]), no new way in exists unnoticed, the core's resume asks the
 * rule, and the screen keeps its accessibility and its insets.
 *
 * The entries from outside, by name:
 * - `MainActivity.takeLink` (a `VIEW` of a `rocketchat://` link, in `onCreate` and `onNewIntent`)
 *   → `AppCore.handleLink`;
 * - `MainActivity.takeSignIn` (the link a browser login's Auth Tab ended with) → `AppCore.handleLink`;
 * - `MainActivity.takePush` (a notification's tap, likewise) → `AppCore.openPush`;
 * - `ShareActivity` (a `SEND` or `SEND_MULTIPLE` of another app) → `AppCore.takeShare`;
 * - `ActionReceiver` (a notification's button) → `NotificationActions`, which asks the same check.
 * A push that arrives (Firebase's service, the debug receiver) is receiving, not an entry: it
 * is not gated (only its tap is).
 */
class TermsGuardTest {
    private fun file(path: String): File =
        listOf(File(path), File("app/$path")).firstOrNull { it.exists() } ?: error("$path not found")

    private fun source(path: String) = SourceGuard.stripComments(file(path).readText())

    private val main = "src/main/kotlin/io/github/sokolcloud/rustket/"

    @Test
    fun theManifestsOfferNoOtherWayIn() {
        val actions = Regex("""<action android:name="([^"]+)"""")
        val filters = Regex("""<intent-filter>([\s\S]*?)</intent-filter>""")
        val manifest = file("src/main/AndroidManifest.xml").readText()
        // What the app answers (not the <queries> it asks the system).
        assertEquals(
            listOf(
                listOf("com.google.firebase.MESSAGING_EVENT"),
                listOf("android.intent.action.MAIN"),
                listOf("android.intent.action.VIEW"),
                listOf("android.intent.action.SEND", "android.intent.action.SEND_MULTIPLE"),
            ),
            filters.findAll(manifest).map { f -> actions.findAll(f.groupValues[1]).map { it.groupValues[1] }.toList() }.toList(),
        )
        // The VIEW filter takes only rocketchat:// links.
        assertEquals(listOf("rocketchat"), Regex("""android:scheme="([^"]+)"""").findAll(manifest).map { it.groupValues[1] }.toList())
        // Two exported activities, the second only for shares; the debug receiver only for the shell, with no filter.
        assertEquals(2, Regex("""<activity\b""").findAll(manifest).count())
        val debug = file("src/debug/AndroidManifest.xml").readText()
        assertFalse(debug.contains("<intent-filter"))
        assertTrue(debug.contains("android:permission=\"android.permission.DUMP\""))
        assertFalse(debug.contains("android.intent.action.SEND"))
    }

    /** What another app shares is read in one place, handed on in memory, and never in the intent of the app's own task. */
    @Test
    fun aShareIsHandedOnWithoutItsIntent() {
        val share = source("${main}ShareActivity.kt")
        assertEquals(1, Regex("""core\.takeShare\(""").findAll(share).count())
        assertTrue(share.contains("val takes = ShareRules.takes(intent.action, intent.flags, restored = savedInstanceState != null)\n"))
        assertTrue(share.contains("        if (takes) {\n            core.takeShare("))
        // What starts the app carries nothing of it.
        val start = share.substringAfter("private fun toFront() = startActivity(").substringBefore("\n    )\n")
        assertEquals("the other start is its own", 2, Regex("startActivity\\(").findAll(share).count())
        assertTrue(share.contains("Intent(intent).setClass(this, ShareActivity::class.java)"))
        assertTrue(start.contains("Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER)"))
        for (absent in listOf("putExtra", "clipData", "GRANT", "setData", "Intent(intent")) assertFalse(absent, start.contains(absent))
        assertFalse(share.contains("Log."))
        assertFalse(share.contains("onSaveInstanceState"))
        // Unseen over the other app it stays no longer than out of sight.
        assertTrue(share.contains("override fun onRestart() {\n        super.onRestart()\n        finish()\n    }"))
        assertTrue(share.contains("PickedRules.readable(it.scheme, it.authority, \"$" + "packageName.files\") &&"))
        assertTrue(share.contains("!ShareRules.own(it.authority, packageName) && !ShareRules.own(it.host, packageName)"))
        val activity = Regex("""<activity\b[^>]*\.ShareActivity"[^>]*>""").find(file("src/main/AndroidManifest.xml").readText())!!.value
        for (needed in listOf("android:excludeFromRecents=\"true\"", "android:taskAffinity=\"\"")) assertTrue(needed, activity.contains(needed))
        assertFalse("in the task of the app that shares", activity.contains("launchMode"))
        val app = source("${main}RustketApp.kt")
        assertEquals("no start of the app by itself", 2, Regex("if \\(activity is ShareActivity\\) return").findAll(app).count())
        assertTrue(source("${main}MainActivity.kt").contains("if (info.baseIntent.component?.className == ShareActivity::class.java.name) continue"))
        // Rustket is not among the targets of its own "Share".
        assertTrue(source("${main}ui/Files.kt").contains("putExtra(Intent.EXTRA_EXCLUDE_COMPONENTS, arrayOf(ComponentName(context, ShareActivity::class.java)))"))
        assertTrue(source("${main}ui/Admin.kt").contains("putExtra(Intent.EXTRA_EXCLUDE_COMPONENTS, arrayOf(ComponentName(context, ShareActivity::class.java)))"))
        // Shared from the app's own task: to the front, which ends it there, only once the files are copied.
        assertTrue(share.contains("if (takes && within && movedToTaskOfItsOwn()) return finish()"))
        assertTrue(share.contains("            if (!within) toFront()\n"))
        assertTrue(Regex("core\\.shareCopied\\(\\)\\s+if \\(takes && within\\) toFront\\(\\)\\s+finish\\(\\)").containsMatchIn(share))
        assertTrue(share.contains("FLAG_NOT_TOUCHABLE or WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE"))
        val core = source("${main}app/AppCore.kt")
        assertTrue(core.contains("    fun takeShare(content: SharedContent<PickedItem>, within: Boolean = false) {\n        if (!fromOutside(\"share\")) {\n"))
    }

    /** No other app's screen can be placed in the app's task. */
    @Test
    fun theActivityHasNoTaskAffinity() {
        val manifest = file("src/main/AndroidManifest.xml").readText()
        val activity = Regex("""<activity\b[^>]*>""").find(manifest)!!.value
        assertTrue(activity.contains("android:taskAffinity=\"\""))
    }

    @Test
    fun authTabWhereThereIsOne() {
        val open = source("${main}MainActivity.kt").substringAfter("internal fun openInBrowser(").substringBefore("\n}\n")
        // The user's own browser, asked whether it has Auth Tabs, and the tab pinned to it.
        assertTrue(open.contains("packageManager.resolveActivity(Intent(Intent.ACTION_VIEW, ANY_PAGE.toUri()), PackageManager.MATCH_DEFAULT_ONLY)"))
        assertTrue(open.contains("?.takeIf { CustomTabsClient.isAuthTabSupported(this, it) }"))
        assertTrue(file("${main}MainActivity.kt").readText().contains("const val ANY_PAGE = \"https://www.example.com\""))
        // Only a web page is opened at all.
        assertTrue(open.contains("if (!LinkGate.isPage(page.scheme)) return core.post(text(\"app.url_refused\"))"))
        assertTrue(Regex("""if \(browser != null\) \{[\s\S]*tab\.intent\.setPackage\(browser\)\s+tab\.launch\(signInTab, page, LinkGate\.SCHEME\)\s+pageInTab = url\s+\} else \{\s+CustomTabsIntent""").containsMatchIn(open))
        assertTrue(open.contains("catch (_: ActivityNotFoundException)"))
        assertTrue(open.contains("catch (_: SecurityException)"))
    }

    @Test
    fun theActivityHandsEveryIntentToTheTwoEntriesOnly() {
        val activity = source("${main}MainActivity.kt")
        // What reads an intent's content: the two entries' functions only.
        assertEquals(3, Regex("""getStringExtra\(PushTap\.EXTRA_""").findAll(activity).count())
        assertEquals(3, Regex("""getStringExtra\(""").findAll(activity).count())
        for (absent in listOf("getParcelableExtra", "getSerializableExtra", "clipData", "EXTRA_STREAM", "EXTRA_TEXT", "ACTION_SEND", "getBundleExtra")) {
            assertFalse(absent, activity.contains(absent))
        }
        assertEquals(2, Regex("""handleLink""").findAll(activity).count())
        assertEquals(1, Regex("""core\.openPush\(""").findAll(activity).count())
        assertEquals(2, Regex("""if \(link != null\) core\.handleLink\(link\)""").findAll(activity).count())
        // A tab's result is read in its one entry only.
        assertEquals(1, Regex("""registerActivityResultLauncher\(this, ::takeSignIn\)""").findAll(activity).count())
        assertEquals(2, Regex("""takeSignIn""").findAll(activity).count())
        assertEquals(1, Regex("""linkOfTab\(""").findAll(activity).count())
        // Both in onCreate and onNewIntent, nowhere else.
        assertEquals(3, Regex("""takeLink\(""").findAll(activity).count())
        assertEquals(3, Regex("""takePush\(""").findAll(activity).count())
        // Neither keeps what it took: the activity's intent is replaced either way.
        assertTrue(activity.contains("setIntent(Intent(intent).setData(null).putExtra(LinkGate.EXTRA_HANDLED, true))"))
        assertTrue(activity.contains("setIntent(Intent(this, MainActivity::class.java))"))
    }

    @Test
    fun theEntriesAskTheCheckFirst() {
        val core = source("${main}app/AppCore.kt")
        assertTrue(core.contains("    fun handleLink(url: String) {\n        if (!fromOutside(\"link\")) return\n"))
        assertTrue(
            core.contains(
                "    fun openPush(action: String?, account: String?, room: String?, thread: String?) {\n" +
                    "        if (action != PushTap.ACTION) return\n" +
                    "        if (!fromOutside(\"notification tap\")) return\n",
            ),
        )
        assertTrue(core.contains("if (TermsRules.takesFromOutside(pending) && !ageModel.closed) return true"))
        // The facade's link call has one caller: behind the check.
        var count = 0
        file(main).walk().filter { it.isFile && it.extension == "kt" }.forEach { f ->
            count += Regex("""\.handleUrl\(""").findAll(SourceGuard.stripComments(f.readText())).count()
        }
        assertEquals(1, count)
    }

    @Test
    fun theResumeAsksTheRule() {
        val core = source("${main}app/AppCore.kt")
        assertTrue(core.contains("gated = { termsModel.pending || ageModel.closed },"))
        assertTrue(core.contains("accepted = { lifecycle.released() },"))
        val lifecycle = source("${main}app/Lifecycle.kt")
        // The only resume of the driver follows the hold's answer.
        assertEquals(1, Regex("""core\.resumeAll\(\)""").findAll(lifecycle).count())
        assertTrue(lifecycle.contains("                if (resumes) {\n                    guarded(\"resume\") { core.resumeAll() }"))
        // The facade's resume has two callers in the app's sources: the real LifeCalls and the
        // driver's CoreLifecycle in AppCore, which only the line above reaches.
        val resumes = mutableMapOf<String, Int>()
        file(main).walk().filter { it.isFile && it.extension == "kt" }.forEach { f ->
            val n = Regex("""\.resume\(\)""").findAll(SourceGuard.stripComments(f.readText())).count()
            if (n > 0) resumes[f.name] = n
        }
        assertEquals(mapOf("AppCore.kt" to 1, "Lifecycle.kt" to 1), resumes)
        assertTrue(core.contains("override fun resumeAll() {\n                lifeCalls.resume()\n            }"))
        assertTrue(lifecycle.contains("override fun resume() = rustket.resume()"))
        // The app makes its core with the facade's own answer, not a stand-in.
        val app = source("${main}RustketApp.kt")
        assertFalse(app.contains("termsCalls"))
        assertTrue(core.contains("private val termsCalls: TermsCalls = TermsCalls.of(rustket),"))
    }

    @Test
    fun theScreenKeepsItsInsetsAndItsAccessibility() {
        val terms = source("${main}ui/TermsScreen.kt")
        assertTrue(terms.contains("contentWindowInsets = WindowInsets.safeDrawing,"))
        // The forms' column: the form width, centred, scrolling, above the keyboard.
        assertTrue(terms.contains("ScreenColumn(padding, scroll) {"))
        assertTrue(terms.contains("modifier = Modifier.semantics { heading() },"))
        assertTrue(terms.contains("contentDescription = null,"))
        assertFalse(terms.contains("contentDescription = str"))
        // Links and the button are buttons with their texts; no Quit.
        assertEquals(2, Regex("""TextButton\(onClick = \{ opener\.open\(links\.""").findAll(terms).count())
        assertTrue(terms.contains("busy = state.saving,"))
        assertFalse(terms.contains("terms_quit"))
        val shell = source("${main}ui/AppShell.kt")
        assertTrue(shell.contains("if (screen == Screen.Terms) {\n            TermsWindow(core) { snackbar -> Messages(core, snackbar) }\n            return@run\n        }"))
        // The settings link to all three addresses from the facade; no literal address.
        val settings = source("${main}ui/AppSettingsScreen.kt")
        assertTrue(settings.contains("opener.open(links.terms)"))
        assertTrue(settings.contains("opener.open(links.privacy)"))
        assertTrue(settings.contains("opener.open(links.support)"))
        assertFalse(settings.contains("https://"))
    }
}

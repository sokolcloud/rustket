package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.AccountPhase
import io.github.sokolcloud.rustket.ffi.ErrorInfo
import io.github.sokolcloud.rustket.ffi.ErrorKind
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The closed app's place among the screens, and source guards of the age check. */
class AgeGuardTest {
    private val main = listOf(File(MAIN), File("app/$MAIN")).first { it.exists() }

    private fun source(path: String) = SourceGuard.stripComments(File(main, path).readText())

    private val sources by lazy { main.walk().filter { it.isFile && it.extension == "kt" }.toList() }

    private val phases = listOf(
        null, AccountPhase.SignedOut(null), AccountPhase.Restoring, AccountPhase.WaitingForSecrets, AccountPhase.SignedIn,
        AccountPhase.Suspended, AccountPhase.Failed(ErrorInfo(ErrorKind.Internal, "x")),
    )

    @Test
    fun aClosedAppShowsOnlyItsScreen() {
        val navs = listOf(
            NavState(),
            NavState(selected = "a", room = OpenRoom("a", "R1"), thread = OpenThread("a", "R1", "T1")),
            NavState(selected = "a", accountScreen = "a", appSettings = "a"),
            NavState(addServer = AddServerRequest(7, "https://chat.example.com", fromLink = true)),
            NavState(selected = "a", diagnostics = true),
        )
        for (why in AgeReason.entries) {
            for (terms in listOf(true, false)) for (phase in phases) for (nav in navs) {
                val decided = ScreenRules.decide(StartState.Started, nav, listOf("a", "b"), phase, true, terms, why)
                assertTrue(decided is Screen.AgeClosed && decided.why === why)
                assertNull(ScreenRules.back(nav, decided))
                assertFalse(LayoutRules.listVisible(decided, twoPanes = true) || LayoutRules.twoPanes(1280, 800, decided))
            }
            assertEquals(Screen.Starting, ScreenRules.decide(StartState.Starting, NavState(), emptyList(), null, false, false, why))
            val failed = StartState.Failed(text("app.error"))
            assertEquals(Screen.StartFailed(failed.error), ScreenRules.decide(failed, NavState(), emptyList(), null, false, false, why))
        }
    }

    @Test
    fun oneFileNamesTheLibrary() {
        val naming = sources.filter { "com.google.android.play.agesignals" in it.readText() }.map { it.relativeTo(main).invariantSeparatorsPath }
        assertEquals(listOf("age/PlayAge.kt"), naming)
        for (word in listOf("import android", "com.google", "androidx.")) assertFalse(word, word in source("app/Age.kt"))
    }

    /** The answer is in memory only: no preference, no file, no saved state, no log line, no crash text. */
    @Test
    fun theAnswerIsNotKept() {
        for (path in listOf("app/Age.kt", "age/PlayAge.kt", "ui/AgeScreen.kt")) {
            for (word in listOf("SharedPreferences", "Prefs", "rememberSaveable", "rememberScrollState", "Saver", "Parcel", "Serializable", "File(", "Log.", "println")) {
                assertFalse("$path $word", word in source(path))
            }
        }
        // The one log line of the model, and none about its answer elsewhere.
        assertEquals(listOf("log(listOfNotNull(\"age check failed\", failure?.code).joinToString(\": \"))"), source("app/Age.kt").lines().map(String::trim).filter { it.startsWith("log(") })
        // Who reads the answer: the core, the shell, the dialog that may lie over the shell, and its screen.
        val readers = sources.filter { Regex("""\bageModel\b|\bcore\.age\b|\bAgeState\b""").containsMatchIn(SourceGuard.stripComments(it.readText())) }.map { it.name }.toSet()
        assertEquals(setOf("Age.kt", "AgeScreen.kt", "AppCore.kt", "AppShell.kt", "Files.kt"), readers)
    }

    @Test
    fun nothingIsShownOverTheClosedApp() {
        val shell = source("ui/AppShell.kt")
        assertTrue(shell.contains("if (screen is Screen.AgeClosed) {\n            AgeWindow(core, screen.why)\n            return@run\n        }"))
        assertTrue(shell.indexOf("screen is Screen.AgeClosed") < shell.indexOf("Messages(core, snackbar"))
        assertTrue(source("ui/Files.kt").contains("noApp?.takeIf { age.closed == null }?.let { ref ->"))
        // A sound, a page and a call's page wait or end.
        val core = source("app/AppCore.kt")
        assertTrue(core.substringAfter("private fun ageChanged(").substringBefore("\n    }").contains("audio?.stop()"))
        assertTrue(core.contains("val browserOpens: Flow<BrowserOpen> = whileOpen(browserOpenChannel)"))
        assertTrue(source("MainActivity.kt").contains("core.awaitAgeOpen(); core.takeCall(open)"))
    }

    @Test
    fun theActivityComesFromTheAppAndIsNotKept() {
        val app = source("RustketApp.kt")
        assertTrue(app.contains("ageCalls = PlayAge(this, startedActivity::get),"))
        assertTrue(app.contains("if (activity is MainActivity) startedActivity.started(activity)\n                tracker.activityStarted()"))
        assertTrue(app.contains("startedActivity.stopped(activity)"))
        assertFalse(Regex("""va[lr] \w+: Activity""").containsMatchIn(source("age/PlayAge.kt")))
    }

    @Test
    fun theScreenKeepsItsInsetsAndItsAccessibility() {
        val age = source("ui/AgeScreen.kt")
        assertTrue(age.contains("modifier = Modifier.namedPane(tr(AgeTexts.title(why))),"))
        assertTrue(age.contains("contentWindowInsets = WindowInsets.safeDrawing,"))
        assertTrue(age.contains("ScreenColumn(padding, scroll) {"))
        assertTrue(age.contains("modifier = Modifier.semantics { heading() },"))
        assertEquals(1, Regex("liveRegion = LiveRegionMode.Polite").findAll(age).count())
        assertEquals(2, Regex("""TextButton\(onClick = \{ opener\.open\(links\.""").findAll(age).count())
        assertTrue(age.contains("busy = state.checking,"))
    }

    private companion object {
        const val MAIN = "src/main/kotlin/io/github/sokolcloud/rustket"
    }
}

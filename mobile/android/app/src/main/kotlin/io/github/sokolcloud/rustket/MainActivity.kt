package io.github.sokolcloud.rustket

import android.Manifest
import android.app.ActivityManager
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.os.Build
import android.os.Bundle
import android.os.LocaleList
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.annotation.VisibleForTesting
import androidx.browser.auth.AuthTabIntent
import androidx.browser.customtabs.CustomTabsClient
import androidx.browser.customtabs.CustomTabsIntent
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.dp
import androidx.core.graphics.drawable.toDrawable
import androidx.core.net.toUri
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import io.github.sokolcloud.rustket.app.AppCore
import io.github.sokolcloud.rustket.app.BuildLine
import io.github.sokolcloud.rustket.app.Chosen
import io.github.sokolcloud.rustket.app.DraftRules
import io.github.sokolcloud.rustket.app.FormFields
import io.github.sokolcloud.rustket.app.FormWords
import io.github.sokolcloud.rustket.app.LanguageRules
import io.github.sokolcloud.rustket.app.LinkGate
import io.github.sokolcloud.rustket.app.NewKind
import io.github.sokolcloud.rustket.app.OldAndroidRules
import io.github.sokolcloud.rustket.app.OpenNew
import io.github.sokolcloud.rustket.app.OpenRoom
import io.github.sokolcloud.rustket.app.DiscussionFields
import io.github.sokolcloud.rustket.app.OpenPanels
import io.github.sokolcloud.rustket.app.OpenSearch
import io.github.sokolcloud.rustket.app.PanelKind
import io.github.sokolcloud.rustket.app.PushTap
import io.github.sokolcloud.rustket.app.SavedLayer
import io.github.sokolcloud.rustket.app.OpenThread
import io.github.sokolcloud.rustket.app.OpenThreadList
import io.github.sokolcloud.rustket.app.QuoteDraft
import io.github.sokolcloud.rustket.app.SavedEdit
import io.github.sokolcloud.rustket.app.SavedNav
import io.github.sokolcloud.rustket.app.SavedPicture
import io.github.sokolcloud.rustket.app.PictureFrom
import io.github.sokolcloud.rustket.app.SettingsEdits
import io.github.sokolcloud.rustket.app.ThemeRules
import io.github.sokolcloud.rustket.app.ThreadQuery
import io.github.sokolcloud.rustket.app.text
import io.github.sokolcloud.rustket.ffi.AppLanguage
import io.github.sokolcloud.rustket.ffi.ConnectionState
import io.github.sokolcloud.rustket.ffi.ThreadFilter
import io.github.sokolcloud.rustket.ui.AppShell
import io.github.sokolcloud.rustket.ui.LocalBlackBars
import io.github.sokolcloud.rustket.ui.LocalPictureDecoder
import io.github.sokolcloud.rustket.ui.LocalPictures
import io.github.sokolcloud.rustket.ui.ProvideClock
import io.github.sokolcloud.rustket.ui.RustketTheme
import io.github.sokolcloud.rustket.ui.openCall
import io.github.sokolcloud.rustket.ui.rustketColors
import java.util.Locale
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.launch

class MainActivity : ComponentActivity() {
    private val app get() = application as RustketApp
    private val core get() = app.core

    /** The language this activity's resources were made in ([attachBaseContext]). */
    private var madeIn: AppLanguage = AppLanguage.SYSTEM
    private var remaking = false

    /** The Auth Tabs of browser logins; also takes the result of one opened before the activity was made again. */
    private val signInTab = AuthTabIntent.registerActivityResultLauncher(this, ::takeSignIn)

    /** The page whose Auth Tab was opened since the activity was last in front: a second tap opens no second tab over it. */
    private var pageInTab: String? = null

    /**
     * The app's language over the system's: the activity's resources (its strings, plurals, the
     * text resolver's, `LocalConfiguration`'s locale for the date formats) are made in it. Read
     * from the settings the core gave at application start; nothing is put over "System".
     */
    override fun attachBaseContext(newBase: Context) {
        super.attachBaseContext(newBase)
        madeIn = (newBase.applicationContext as? RustketApp)?.appSettingsOrNull()?.language ?: AppLanguage.SYSTEM
        LanguageRules.tag(madeIn)?.let { tag ->
            // Only the locale: everything else keeps following the system (orientation, night mode, font scale).
            applyOverrideConfiguration(Configuration().apply { setLocales(LocaleList(Locale.forLanguageTag(tag))) })
        }
    }

    private fun systemIsDark(): Boolean =
        resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES

    /** What [applyBars] set last. */
    private var barsDark = false

    /** The navigation bar is black whatever the look ([OldAndroidRules.blackBar]). */
    private var blackBar = false

    /**
     * The system bars' icons and grounds: dark icons over a light screen, light ones over a dark
     * one, whatever the system's mode. The only place that sets them.
     */
    private fun applyBars(dark: Boolean) {
        barsDark = dark
        enableEdgeToEdge(
            statusBarStyle = if (dark) SystemBarStyle.dark(TRANSPARENT) else SystemBarStyle.light(TRANSPARENT, TRANSPARENT),
            navigationBarStyle = when {
                blackBar -> SystemBarStyle.dark(BLACK)
                dark -> SystemBarStyle.dark(DARK_SCRIM)
                else -> SystemBarStyle.light(LIGHT_SCRIM, DARK_SCRIM)
            },
        )
    }

    /** Before Android 9: keeps [blackBar] as the keyboard and the bar's side ask for it. */
    @Composable
    private fun BlackBarUnderKeyboard() {
        val density = LocalDensity.current
        val direction = LocalLayoutDirection.current
        val ime = WindowInsets.ime
        val bars = WindowInsets.navigationBars
        val black by remember(density, direction, ime, bars) {
            derivedStateOf {
                OldAndroidRules.blackBar(
                    Build.VERSION.SDK_INT,
                    keyboard = ime.getBottom(density) > 0,
                    side = bars.getLeft(density, direction) > 0 || bars.getRight(density, direction) > 0,
                )
            }
        }
        DisposableEffect(black) {
            if (black != blackBar) {
                blackBar = black
                applyBars(barsDark)
            }
            onDispose {}
        }
    }

    /**
     * Before Android 9 a window without a focus gives it to the first view that takes one, in touch
     * mode too, each time it comes to the front: the message field, whose keyboard then opened by
     * itself. The content takes it instead, with no word to a screen reader. Not for the keyboard's
     * own mode, where the focus goes to the first control as before.
     */
    private fun contentTakesFocus() {
        if (!OldAndroidRules.contentTakesFocus(Build.VERSION.SDK_INT)) return
        val content = findViewById<View>(android.R.id.content)
        fun take(touch: Boolean) {
            content.isFocusable = touch
            content.isFocusableInTouchMode = touch
        }
        content.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        take(content.isInTouchMode)
        content.viewTreeObserver.addOnTouchModeChangeListener(::take)
    }

    /**
     * `enableEdgeToEdge` leaves a hidden view in the window that sets the bars as its first call had
     * them at each change of the configuration the activity lives through (half a turn: from one
     * side to the other). This one, added after it and so told after it, sets them as they are.
     */
    private fun keepBars() {
        val keeper = object : View(this) {
            override fun onConfigurationChanged(newConfig: Configuration) = applyBars(barsDark)
        }
        keeper.visibility = View.GONE
        (window.decorView as ViewGroup).addView(keeper)
    }

    /** The system bars and the window's background for the app's light or dark look. */
    private fun applyLook(dark: Boolean) {
        applyBars(dark)
        // What shows before the first frame and behind a recreation: the scheme's background.
        window.setBackgroundDrawable(rustketColors(this, dark).background.toArgb().toDrawable())
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        applyLook(ThemeRules.dark(core.appSettings.value.theme, systemIsDark()))
        keepBars()
        super.onCreate(savedInstanceState)
        if (movedToOwnTask()) return
        contentTakesFocus()
        removeOtherTasks()
        // After the process was killed in the background: back to the screen the user left.
        savedInstanceState?.let { state ->
            val nav = readNav(state)
            core.restoreNav(nav)
            // The text typed in the room that was open (kept over the process's death), its
            // quotes, then a message being edited there (they go aside). Only its own user's.
            val mine = nav.room != null && core.restoresDrafts(nav.room.serverId, nav.user)
            if (nav.room != null && mine) {
                val room = nav.room
                state.getString(KEY_DRAFT)?.let { core.restoreDraft(room, it, state.getBoolean(KEY_DRAFT_TOLD)) }
                core.restoreQuotes(room, readQuotes(state, ROOM))
                readEdit(state, ROOM)?.let { core.restoreEdit(room, it) }
            }
            // The same of the thread over it.
            nav.thread?.takeIf { mine }?.let { t ->
                core.restoreThread(t, state.getString(KEY_THREAD_DRAFT), readQuotes(state, THREAD), readEdit(state, THREAD), state.getBoolean(KEY_THREAD_DRAFT_TOLD))
            }
        }
        takeLink(intent, restored = savedInstanceState != null)
        takePush(intent, restored = savedInstanceState != null)
        lifecycleScope.launch {
            // Another language: the activity is made again in it (the navigation is the core's).
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                core.appSettings.collect { settings ->
                    if (settings.language != madeIn && !remaking) {
                        remaking = true
                        recreate()
                    }
                }
            }
        }
        lifecycleScope.launch {
            // Resumed, not only started: a launch while the app is on its way to the background
            // is blocked by Android and would use the URL up; it waits for the return instead.
            repeatOnLifecycle(Lifecycle.State.RESUMED) {
                core.browserOpens.collect { open ->
                    // A URL that waited while the app was in the background opens only if its
                    // login is still pending.
                    if (core.stillOpens(open)) openInBrowser(open.url)
                }
            }
        }
        lifecycleScope.launch {
            // A joined call's address, resumed only as above; it is taken once and not kept.
            repeatOnLifecycle(Lifecycle.State.RESUMED) {
                core.callOpen.filterNotNull().collect { open -> core.awaitAgeOpen(); core.takeCall(open)?.let { openCall(core, it) } }
            }
        }
        lifecycleScope.launch {
            // Behind it stands the app that shared something, or the home screen.
            repeatOnLifecycle(Lifecycle.State.STARTED) { core.leaves.collect { moveTaskToBack(true) } }
        }
        setContent {
            val settings by core.appSettings.collectAsStateWithLifecycle()
            val dark = ThemeRules.dark(settings.theme, isSystemInDarkTheme())
            // Not a LaunchedEffect: on a rotation that would come after the viewer's own bars (LightBarIcons).
            DisposableEffect(dark) {
                applyLook(dark)
                onDispose {}
            }
            val blackBars = remember(dark) { { black: Boolean -> applyBars(dark || black) } }
            if (OldAndroidRules.buttonsTurnWhite(Build.VERSION.SDK_INT)) BlackBarUnderKeyboard()
            NotificationPermission(core)
            RustketTheme(darkTheme = dark) {
                ProvideClock(settings.clock) {
                    CompositionLocalProvider(
                        LocalPictures provides app.pictures,
                        LocalPictureDecoder provides app.pictureDecoder,
                        LocalBlackBars provides blackBars,
                    ) {
                        AppShell(core) {
                            val model: DiagnosticsViewModel = viewModel()
                            val state by model.state.collectAsStateWithLifecycle()
                            DiagnosticsScreen(
                                buildLine = BuildLine.text(BuildConfig.VERSION_NAME, BuildConfig.GIT_REVISION),
                                state = state,
                                onPing = model::ping,
                            )
                        }
                    }
                }
            }
        }
    }

    /**
     * An activity started for a result runs in the task of the app that asked, whatever the launch
     * mode: this one then goes on in the app's own task, with no more than the link it was given.
     * It ends first: Android 8 takes one that is not ending for the new one's place, and opens none.
     */
    private fun movedToOwnTask(): Boolean {
        if (callingActivity == null) return false
        finish()
        startActivity(Intent(intent.action, intent.data, this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        return true
    }

    /**
     * Keeps the app one card in Recents: with an empty task affinity the system does not replace
     * the card of an ended task when the next one starts by another intent (each notification has
     * its own), and a tap on that card would start a second activity beside this one.
     */
    private fun removeOtherTasks() {
        for (task in getSystemService(ActivityManager::class.java).appTasks) {
            try {
                // `persistentId`: the successor `taskId` came with Android 10.
                @Suppress("DEPRECATION")
                val info = task.taskInfo ?: continue
                @Suppress("DEPRECATION")
                val id = info.persistentId
                // Where an app started the share in a task of its own: its end would end the permission to read the files.
                if (info.baseIntent.component?.className == ShareActivity::class.java.name) continue
                if (id != taskId) task.finishAndRemoveTask()
            } catch (_: IllegalArgumentException) {
                // Gone meanwhile.
            }
        }
    }

    override fun onSaveInstanceState(outState: Bundle) {
        super.onSaveInstanceState(outState)
        // Ids: the workspace, the room on screen, the account screen.
        val nav = core.savedNav()
        outState.putString(KEY_SELECTED, nav.selected)
        outState.putString(KEY_ROOM_SERVER, nav.room?.serverId)
        outState.putString(KEY_ROOM, nav.room?.rid)
        outState.putString(KEY_ACCOUNT, nav.accountScreen)
        outState.putString(KEY_APP_SETTINGS, nav.appSettings)
        outState.putString(KEY_PROFILE, nav.profile)
        // The rooms under it (opened from inside one another), the oldest first: their ids.
        if (nav.room != null && nav.below.isNotEmpty()) outState.putStringArray(KEY_BELOW, nav.below.map { it.rid }.toTypedArray())
        // What was over each of them: the screens of its details by kind, its search and its text.
        nav.below.forEachIndexed { i, room ->
            val layer = nav.layers.firstOrNull { it.room == room } ?: return@forEachIndexed
            layer.panels?.let { putPanels(outState, "$KEY_BELOW.$i.", it) }
            layer.search?.let { search ->
                outState.putBoolean("$KEY_BELOW.$i.$SEARCH_FRONT", search.front)
                outState.putString("$KEY_BELOW.$i.$SEARCH_TEXT", layer.searchText.orEmpty())
            }
            putWords(outState, "$KEY_BELOW.$i.", layer.words)
        }
        // The screens of the room's details over it, by kind.
        nav.panels?.let { putPanels(outState, "nav.", it) }
        // The thread over the room: the message it was opened by, and the thread's own id.
        outState.putString(KEY_THREAD, nav.thread?.id)
        outState.putString(KEY_THREAD_TMID, nav.thread?.tmid)
        // The viewer's picture: which one of which message, no address and no name.
        nav.picture?.let { p ->
            outState.putString(KEY_PICTURE, p.id)
            outState.putInt(KEY_PICTURE_NTH, p.nth)
            outState.putString(KEY_PICTURE_FROM, p.from.name)
            p.tsMs?.let { outState.putLong(KEY_PICTURE_TIME, it) }
        }
        // The thread list over the room (under that thread or not): its pill and search text.
        outState.putBoolean(KEY_THREAD_LIST, nav.threadList != null)
        nav.listQuery?.let { q ->
            outState.putString(KEY_THREAD_LIST_FILTER, q.filter.name)
            outState.putString(KEY_THREAD_LIST_TEXT, q.text)
        }
        // The search over the room: whether it is in front and its text (never a hit: they are
        // asked again).
        nav.search?.let { search ->
            outState.putBoolean(KEY_SEARCH_FRONT, search.front)
            outState.putString(KEY_SEARCH_TEXT, nav.searchText.orEmpty())
        }
        // The search of every room and its text (never a result: it is asked again once).
        nav.searchAll?.let { id ->
            outState.putString(KEY_SEARCH_ALL, id)
            outState.putString(KEY_SEARCH_ALL_TEXT, nav.searchAllText.orEmpty())
        }
        // The one piece of user text kept: an unsent draft (losing it is worse), up to a size
        // the saved state can carry, with whose it is and whether the core has it too: its own
        // wins then (Composer.kept); of an encrypted room it keeps none over the process's end.
        outState.putString(KEY_DRAFT_USER, nav.user)
        outState.putBoolean(KEY_DRAFT_TOLD, nav.room?.let(core::draftTold) == true)
        outState.putBoolean(KEY_THREAD_DRAFT_TOLD, nav.thread?.let(core::threadDraftTold) == true)
        outState.putString(KEY_DRAFT, DraftRules.forSavedState(nav.room?.let(core::draft)))
        // And what it quotes, so that a restored draft does not lose the quote it answers.
        putQuotes(outState, ROOM, nav.room?.let(core::quotes).orEmpty())
        putEdit(outState, ROOM, nav.room?.let(core::edit))
        // The form of a new channel or private group, with its fields (the user typed them).
        nav.create?.let { c ->
            outState.putString(KEY_NEW_USER, nav.formUser)
            outState.putString(KEY_NEW_SERVER, c.serverId)
            outState.putString(KEY_NEW_KIND, c.kind.name)
            nav.form?.let { f ->
                outState.putString(KEY_NEW_NAME, f.name)
                outState.putString(KEY_NEW_TOPIC, f.topic)
                outState.putStringArray(KEY_NEW_MEMBERS, f.members.map { it.username }.toTypedArray())
                outState.putStringArray(KEY_NEW_MEMBER_TITLES, f.members.map { it.title }.toTypedArray())
                outState.putBoolean(KEY_NEW_READ_ONLY, f.readOnly)
                outState.putBoolean(KEY_NEW_BROADCAST, f.broadcast)
                f.encrypted?.let { outState.putBoolean(KEY_NEW_ENCRYPTED, it) }
            }
        }
        // The room's settings form on top: the user's edits (the form's own field texts), nothing else of the room.
        putWords(outState, "", nav.settings)
        putWords(outState, "", nav.discussion)
        // The same of the thread on screen, which has a composer of its own.
        nav.thread?.let { t ->
            outState.putString(KEY_THREAD_DRAFT, DraftRules.forSavedState(core.threadDraft(t)))
            putQuotes(outState, THREAD, core.threadQuotes(t))
            putEdit(outState, THREAD, core.threadEdit(t))
        }
    }

    private fun putPanels(outState: Bundle, prefix: String, panels: OpenPanels) {
        outState.putStringArray("$prefix$PANELS", panels.kinds.map { it.name }.toTypedArray())
        outState.putBoolean("$prefix$PANELS_FRONT", panels.front)
        panels.about?.let { outState.putString("$prefix$PANELS_ABOUT", it) }
    }

    private fun readPanels(state: Bundle, prefix: String, room: OpenRoom): OpenPanels? {
        val kinds = state.getStringArray("$prefix$PANELS")?.mapNotNull { k -> PanelKind.entries.firstOrNull { it.name == k } }.orEmpty()
        if (kinds.isEmpty()) return null
        return OpenPanels(room.serverId, room.rid, kinds, state.getBoolean("$prefix$PANELS_FRONT", true), state.getString("$prefix$PANELS_ABOUT"))
    }

    private fun readLayers(state: Bundle, server: String, below: List<String>): List<SavedLayer> = below.mapIndexedNotNull { i, rid ->
        val room = OpenRoom(server, rid)
        val panels = readPanels(state, "$KEY_BELOW.$i.", room)
        val search = if (state.containsKey("$KEY_BELOW.$i.$SEARCH_FRONT")) OpenSearch(server, rid, state.getBoolean("$KEY_BELOW.$i.$SEARCH_FRONT")) else null
        val words = when (panels?.top) {
            PanelKind.EDIT -> readSettings(state, "$KEY_BELOW.$i.")
            PanelKind.START_DISCUSSION -> readDiscussion(state, "$KEY_BELOW.$i.")
            else -> null
        }
        if (panels == null && search == null) null else SavedLayer(room, panels, search, state.getString("$KEY_BELOW.$i.$SEARCH_TEXT"), words)
    }

    private fun putQuotes(outState: Bundle, prefix: String, all: List<QuoteDraft>) {
        val quotes = DraftRules.quotesForSavedState(all)
        if (quotes.isEmpty()) return
        outState.putStringArray("$prefix$QUOTE_IDS", quotes.map { it.id }.toTypedArray())
        outState.putStringArray("$prefix$QUOTE_AUTHORS", quotes.map { it.author }.toTypedArray())
        outState.putStringArray("$prefix$QUOTE_EXCERPTS", quotes.map { it.excerpt }.toTypedArray())
        outState.putLongArray("$prefix$QUOTE_TIMES", DraftRules.quoteTimesForSavedState(quotes))
    }

    private fun readQuotes(state: Bundle, prefix: String): List<QuoteDraft> = DraftRules.quotesFromSavedState(
        state.getStringArray("$prefix$QUOTE_IDS"),
        state.getStringArray("$prefix$QUOTE_AUTHORS"),
        state.getStringArray("$prefix$QUOTE_EXCERPTS"),
        state.getLongArray("$prefix$QUOTE_TIMES"),
    )

    /** A message being edited, whole or not at all (a cut text saved would cut the message). */
    private fun putEdit(outState: Bundle, prefix: String, edit: SavedEdit?) {
        if (edit == null) return
        outState.putString("$prefix$EDIT_ID", edit.id)
        outState.putString("$prefix$EDIT_TEXT", edit.text)
        outState.putBoolean("$prefix$EDIT_CHANGED", edit.changed)
        outState.putString("$prefix$EDIT_EXCERPT", edit.excerpt)
        edit.base?.let { outState.putString("$prefix$EDIT_BASE", it) }
    }

    private fun readEdit(state: Bundle, prefix: String): SavedEdit? {
        val id = state.getString("$prefix$EDIT_ID") ?: return null
        val text = state.getString("$prefix$EDIT_TEXT") ?: return null
        val excerpt = state.getString("$prefix$EDIT_EXCERPT").orEmpty()
        return SavedEdit(id, text, state.getBoolean("$prefix$EDIT_CHANGED"), excerpt, state.getString("$prefix$EDIT_BASE"))
    }

    private fun readNav(state: Bundle): SavedNav {
        val server = state.getString(KEY_ROOM_SERVER)
        val rid = state.getString(KEY_ROOM)
        val thread = state.getString(KEY_THREAD)
        // A state saved before the thread's own id was: the message it was opened by.
        val tmid = state.getString(KEY_THREAD_TMID) ?: thread
        return SavedNav(
            selected = state.getString(KEY_SELECTED),
            room = if (server != null && rid != null) OpenRoom(server, rid) else null,
            accountScreen = state.getString(KEY_ACCOUNT),
            thread = if (server != null && rid != null && thread != null && tmid != null) OpenThread(server, rid, thread, tmid) else null,
            threadList = if (server != null && rid != null && state.getBoolean(KEY_THREAD_LIST)) OpenThreadList(server, rid) else null,
            listQuery = ThreadQuery(
                filter = ThreadFilter.entries.firstOrNull { it.name == state.getString(KEY_THREAD_LIST_FILTER) } ?: ThreadFilter.ALL,
                text = state.getString(KEY_THREAD_LIST_TEXT).orEmpty(),
            ),
            create = readCreate(state),
            form = readForm(state),
            below = if (server != null && rid != null) state.getStringArray(KEY_BELOW).orEmpty().map { OpenRoom(server, it) } else emptyList(),
            search = if (server != null && rid != null && state.containsKey(KEY_SEARCH_FRONT)) {
                OpenSearch(server, rid, state.getBoolean(KEY_SEARCH_FRONT))
            } else {
                null
            },
            searchText = state.getString(KEY_SEARCH_TEXT),
            panels = if (server != null && rid != null) readPanels(state, "nav.", OpenRoom(server, rid)) else null,
            layers = if (server != null && rid != null) readLayers(state, server, state.getStringArray(KEY_BELOW).orEmpty().toList()) else emptyList(),
            searchAll = state.getString(KEY_SEARCH_ALL),
            searchAllText = state.getString(KEY_SEARCH_ALL_TEXT),
            settings = readSettings(state, ""),
            discussion = readDiscussion(state, ""),
            appSettings = state.getString(KEY_APP_SETTINGS),
            profile = state.getString(KEY_PROFILE),
            picture = readPicture(state),
            user = state.getString(KEY_DRAFT_USER),
            formUser = state.getString(KEY_NEW_USER),
        )
    }

    private fun readPicture(state: Bundle): SavedPicture? {
        val id = state.getString(KEY_PICTURE) ?: return null
        val from = PictureFrom.entries.firstOrNull { it.name == state.getString(KEY_PICTURE_FROM) } ?: return null
        return SavedPicture(id, state.getInt(KEY_PICTURE_NTH), from, if (state.containsKey(KEY_PICTURE_TIME)) state.getLong(KEY_PICTURE_TIME) else null)
    }

    /** What a form over a room holds, under [prefix]. */
    private fun putWords(outState: Bundle, prefix: String, words: FormWords?) {
        when (words) {
            is DiscussionFields -> {
                outState.putString(prefix + KEY_DISCUSSION_NAME, words.name)
                outState.putBoolean(prefix + KEY_DISCUSSION_NAMED, words.named)
                outState.putString(prefix + KEY_DISCUSSION_FIRST, words.first)
                outState.putStringArray(prefix + KEY_DISCUSSION_MEMBERS, words.members.map { it.username }.toTypedArray())
                outState.putStringArray(prefix + KEY_DISCUSSION_MEMBER_TITLES, words.members.map { it.title }.toTypedArray())
            }
            is SettingsEdits -> {
                words.name?.let { outState.putString(prefix + KEY_EDIT_NAME, it) }
                words.topic?.let { outState.putString(prefix + KEY_EDIT_TOPIC, it) }
                words.announcement?.let { outState.putString(prefix + KEY_EDIT_ANNOUNCEMENT, it) }
                words.description?.let { outState.putString(prefix + KEY_EDIT_DESCRIPTION, it) }
                words.private?.let { outState.putBoolean(prefix + KEY_EDIT_PRIVATE, it) }
                words.readOnly?.let { outState.putBoolean(prefix + KEY_EDIT_READ_ONLY, it) }
                words.reactWhenReadOnly?.let { outState.putBoolean(prefix + KEY_EDIT_REACT, it) }
                words.hideSystemMessages?.let { outState.putBoolean(prefix + KEY_EDIT_HIDE_SYSTEM, it) }
            }
            null -> Unit
        }
    }

    private fun readSettings(state: Bundle, prefix: String): SettingsEdits? {
        fun flag(key: String): Boolean? = if (state.containsKey(prefix + key)) state.getBoolean(prefix + key) else null
        val e = SettingsEdits(
            name = state.getString(prefix + KEY_EDIT_NAME),
            topic = state.getString(prefix + KEY_EDIT_TOPIC),
            announcement = state.getString(prefix + KEY_EDIT_ANNOUNCEMENT),
            description = state.getString(prefix + KEY_EDIT_DESCRIPTION),
            private = flag(KEY_EDIT_PRIVATE),
            readOnly = flag(KEY_EDIT_READ_ONLY),
            reactWhenReadOnly = flag(KEY_EDIT_REACT),
            hideSystemMessages = flag(KEY_EDIT_HIDE_SYSTEM),
        )
        return e.takeUnless { it.isEmpty }
    }

    private fun readDiscussion(state: Bundle, prefix: String): DiscussionFields? {
        val name = state.getString(prefix + KEY_DISCUSSION_NAME) ?: return null
        val titles = state.getStringArray(prefix + KEY_DISCUSSION_MEMBER_TITLES).orEmpty()
        val members = state.getStringArray(prefix + KEY_DISCUSSION_MEMBERS).orEmpty().mapIndexed { i, u -> Chosen(u, titles.getOrNull(i) ?: u) }
        return DiscussionFields(name, members, state.getString(prefix + KEY_DISCUSSION_FIRST).orEmpty(), named = state.getBoolean(prefix + KEY_DISCUSSION_NAMED, true))
    }

    private fun readCreate(state: Bundle): OpenNew? {
        val server = state.getString(KEY_NEW_SERVER) ?: return null
        val kind = NewKind.entries.firstOrNull { it.name == state.getString(KEY_NEW_KIND) } ?: return null
        return OpenNew(server, kind)
    }

    private fun readForm(state: Bundle): FormFields? {
        val name = state.getString(KEY_NEW_NAME) ?: return null
        val users = state.getStringArray(KEY_NEW_MEMBERS).orEmpty()
        val titles = state.getStringArray(KEY_NEW_MEMBER_TITLES).orEmpty()
        return FormFields(
            name = name,
            topic = state.getString(KEY_NEW_TOPIC).orEmpty(),
            members = users.zip(titles).map { (u, t) -> Chosen(u, t) },
            readOnly = state.getBoolean(KEY_NEW_READ_ONLY),
            broadcast = state.getBoolean(KEY_NEW_BROADCAST),
            encrypted = if (state.containsKey(KEY_NEW_ENCRYPTED)) state.getBoolean(KEY_NEW_ENCRYPTED) else null,
        )
    }

    override fun onResume() {
        super.onResume()
        // In front again: no tab is open over it.
        pageInTab = null
        // Back from the system's notification settings: whether notifications are allowed now.
        core.refreshPush()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        takeLink(intent, restored = false)
        takePush(intent, restored = false)
    }

    /**
     * A notification's tap: its extras go to the core, which checks them ([PushTap]) and only
     * navigates; the activity's intent then no longer carries them (a recreation does not open
     * the room again).
     */
    private fun takePush(intent: Intent, restored: Boolean) {
        if (intent.action != PushTap.ACTION) return
        if (PushTap.toOpen(intent.action, intent.flags, restored)) {
            core.openPush(
                intent.action,
                intent.getStringExtra(PushTap.EXTRA_ACCOUNT),
                intent.getStringExtra(PushTap.EXTRA_ROOM),
                intent.getStringExtra(PushTap.EXTRA_THREAD),
            )
        }
        setIntent(Intent(this, MainActivity::class.java))
    }

    /**
     * Hands a `rocketchat://` link to the core once ([LinkGate]) and replaces the activity's
     * intent with a copy that no longer carries it.
     */
    private fun takeLink(intent: Intent, restored: Boolean) {
        val link = LinkGate.linkToHandle(
            action = intent.action,
            scheme = intent.data?.scheme,
            data = intent.dataString,
            flags = intent.flags,
            handled = intent.getBooleanExtra(LinkGate.EXTRA_HANDLED, false),
            restored = restored,
        )
        if (link != null) core.handleLink(link)
        if (intent.data != null) {
            setIntent(Intent(intent).setData(null).putExtra(LinkGate.EXTRA_HANDLED, true))
        }
    }

    /**
     * The result of a browser login's Auth Tab: its `rocketchat://` link goes the way of every
     * other one. A tab the user closed ends nothing: the login may still be polled, or opened again.
     */
    private fun takeSignIn(result: AuthTabIntent.AuthResult) {
        val link = LinkGate.linkOfTab(
            finished = result.resultCode == AuthTabIntent.RESULT_OK,
            scheme = result.resultUri?.scheme,
            data = result.resultUri?.toString(),
        )
        if (link != null) core.handleLink(link)
    }

    /**
     * Opens a browser login's page: in an Auth Tab of the default browser, which hands the
     * `rocketchat://` return to this activity alone ([takeSignIn]), or, where that browser has
     * none, in a Custom Tab, whose return is an intent ([takeLink]). Two tabs of one login would
     * bring two links, of which the second fails: the page of a tab just opened is not opened again.
     */
    @VisibleForTesting
    internal fun openInBrowser(url: String) {
        val page = url.toUri()
        if (!LinkGate.isPage(page.scheme)) return core.post(text("app.url_refused"))
        if (url == pageInTab) return
        val browser = authTabBrowser()
        try {
            if (browser != null) {
                val tab = AuthTabIntent.Builder().build()
                tab.intent.setPackage(browser)
                tab.launch(signInTab, page, LinkGate.SCHEME)
                pageInTab = url
            } else {
                CustomTabsIntent.Builder().setShowTitle(true).build().launchUrl(this, page)
            }
        } catch (_: ActivityNotFoundException) {
            core.post(text("mobile.login.no_browser"))
        } catch (_: SecurityException) {
            core.post(text("mobile.login.no_browser"))
        }
    }

    /**
     * The user's default browser when it offers Auth Tabs. Asked with a full address and as a start
     * would resolve it: for `http://` alone (`CustomTabsClient.getPackageName`) any app with a filter
     * for the scheme stands beside the browser, and the answer is the system's chooser.
     */
    private fun authTabBrowser(): String? =
        packageManager.resolveActivity(Intent(Intent.ACTION_VIEW, ANY_PAGE.toUri()), PackageManager.MATCH_DEFAULT_ONLY)
            ?.activityInfo?.packageName
            ?.takeIf { CustomTabsClient.isAuthTabSupported(this, it) }
}

/**
 * The system's notification permission dialog (Android 13 and later), when the core asks for it
 * (the switch turned on, a first sign-in) while the activity is started; the answer is read
 * again by the core.
 */
@Composable
private fun NotificationPermission(core: AppCore) {
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { core.refreshPush() }
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(owner) {
        owner.repeatOnLifecycle(Lifecycle.State.STARTED) {
            core.permissionAsks.collect {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    core.permissionLaunched()
                    launcher.launch(Manifest.permission.POST_NOTIFICATIONS)
                }
            }
        }
    }
}

@Composable
fun DiagnosticsScreen(
    buildLine: String,
    state: DiagnosticsState,
    onPing: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Scaffold(modifier = modifier.fillMaxSize()) { innerPadding ->
        Column(
            modifier = Modifier.fillMaxSize().padding(innerPadding).padding(24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Text(
                text = stringResource(R.string.app_name),
                style = MaterialTheme.typography.headlineLarge,
            )
            Text(
                text = buildLine,
                style = MaterialTheme.typography.bodyLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(stringResource(R.string.diag_hello, state.hello))
            Text(stringResource(R.string.diag_ffi_version, state.ffiVersion))
            Text(
                stringResource(
                    R.string.diag_secrets_backend,
                    state.secretsBackend ?: stringResource(R.string.diag_pending),
                ),
            )
            Button(onClick = onPing, enabled = !state.pinging) {
                Text(stringResource(R.string.diag_ping))
            }
            Text(
                stringResource(
                    R.string.diag_connection_states,
                    state.connectionStates.joinToString(" → ") { it.name },
                ),
            )
            Text(
                stringResource(
                    R.string.diag_ping_result,
                    state.pingResult ?: stringResource(R.string.diag_pending),
                ),
            )
        }
    }
}

@Preview(showBackground = true)
@Composable
private fun DiagnosticsScreenPreview() {
    RustketTheme {
        DiagnosticsScreen(
            buildLine = "Rustket 0.0.0",
            state = DiagnosticsState(
                hello = "Hello, Android, from Rustket 0.0.0",
                ffiVersion = "0.0.0",
                secretsBackend = "PLATFORM",
                connectionStates = listOf(ConnectionState.CONNECTING, ConnectionState.ONLINE),
                pingResult = "pong",
            ),
            onPing = {},
        )
    }
}

/** Any web address with a full host name: what the default browser is asked for with. */
private const val ANY_PAGE = "https://www.example.com"

private const val KEY_SELECTED = "nav.selected"
private const val KEY_ROOM_SERVER = "nav.room.server"
private const val KEY_ROOM = "nav.room.rid"
private const val KEY_ACCOUNT = "nav.account"
private const val KEY_PICTURE = "nav.picture"
private const val KEY_PICTURE_NTH = "nav.picture.nth"
private const val KEY_PICTURE_FROM = "nav.picture.from"
private const val KEY_PICTURE_TIME = "nav.picture.time"
private const val KEY_APP_SETTINGS = "nav.app_settings"
private const val KEY_PROFILE = "nav.profile"

// The system bars: transparent, with enableEdgeToEdge's own scrims behind a three-button bar.
private const val TRANSPARENT = android.graphics.Color.TRANSPARENT
private const val BLACK = android.graphics.Color.BLACK
private val LIGHT_SCRIM = android.graphics.Color.argb(0xe6, 0xFF, 0xFF, 0xFF)
private val DARK_SCRIM = android.graphics.Color.argb(0x80, 0x1b, 0x1b, 0x1b)
private const val KEY_BELOW = "nav.below"
private const val KEY_SEARCH_FRONT = "nav.search.front"
private const val KEY_SEARCH_TEXT = "nav.search.text"
private const val KEY_SEARCH_ALL = "nav.search_all"
private const val KEY_SEARCH_ALL_TEXT = "nav.search_all.text"
// Under "nav." for the room on screen, "nav.below.<i>." for a room under it.
private const val PANELS = "panels"
private const val PANELS_FRONT = "panels.front"
private const val PANELS_ABOUT = "panels.about"
private const val SEARCH_FRONT = "search.front"
private const val SEARCH_TEXT = "search.text"
private const val KEY_THREAD = "nav.thread"
private const val KEY_THREAD_TMID = "nav.thread.tmid"
private const val KEY_THREAD_LIST = "nav.thread_list"
private const val KEY_THREAD_LIST_FILTER = "nav.thread_list.filter"
private const val KEY_THREAD_LIST_TEXT = "nav.thread_list.text"
private const val KEY_DRAFT = "nav.room.draft"
private const val KEY_DRAFT_USER = "nav.draft.user"
private const val KEY_DRAFT_TOLD = "nav.room.draft.told"
private const val KEY_THREAD_DRAFT_TOLD = "nav.thread.draft.told"
private const val KEY_THREAD_DRAFT = "nav.thread.draft"
private const val KEY_NEW_SERVER = "nav.new.server"
private const val KEY_NEW_USER = "nav.new.user"
private const val KEY_NEW_KIND = "nav.new.kind"
private const val KEY_NEW_NAME = "nav.new.name"
private const val KEY_NEW_TOPIC = "nav.new.topic"
private const val KEY_NEW_MEMBERS = "nav.new.members"
private const val KEY_NEW_MEMBER_TITLES = "nav.new.member_titles"
private const val KEY_NEW_READ_ONLY = "nav.new.read_only"
private const val KEY_NEW_BROADCAST = "nav.new.broadcast"
private const val KEY_NEW_ENCRYPTED = "nav.new.encrypted"
private const val KEY_DISCUSSION_NAME = "nav.discussion.name"
private const val KEY_DISCUSSION_NAMED = "nav.discussion.named"
private const val KEY_DISCUSSION_FIRST = "nav.discussion.first"
private const val KEY_DISCUSSION_MEMBERS = "nav.discussion.members"
private const val KEY_DISCUSSION_MEMBER_TITLES = "nav.discussion.member_titles"
private const val KEY_EDIT_NAME = "nav.edit.name"
private const val KEY_EDIT_TOPIC = "nav.edit.topic"
private const val KEY_EDIT_ANNOUNCEMENT = "nav.edit.announcement"
private const val KEY_EDIT_DESCRIPTION = "nav.edit.description"
private const val KEY_EDIT_PRIVATE = "nav.edit.private"
private const val KEY_EDIT_READ_ONLY = "nav.edit.read_only"
private const val KEY_EDIT_REACT = "nav.edit.react_when_read_only"
private const val KEY_EDIT_HIDE_SYSTEM = "nav.edit.hide_system_messages"

// Prefixes of a composer's keys: the room's ("nav.room.quote_ids", …) and the thread's.
private const val ROOM = "nav.room."
private const val THREAD = "nav.thread."
private const val QUOTE_IDS = "quote_ids"
private const val QUOTE_AUTHORS = "quote_authors"
private const val QUOTE_EXCERPTS = "quote_excerpts"
private const val QUOTE_TIMES = "quote_times"
private const val EDIT_ID = "edit_id"
private const val EDIT_TEXT = "edit_text"
private const val EDIT_CHANGED = "edit_changed"
private const val EDIT_EXCERPT = "edit_excerpt"
private const val EDIT_BASE = "edit_base"

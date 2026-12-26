package io.github.sokolcloud.rustket.ui

import android.annotation.SuppressLint
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.text.Layout
import android.text.Spannable
import android.text.method.ArrowKeyMovementMethod
import android.util.TypedValue
import android.view.ActionMode
import android.view.KeyEvent
import android.view.Menu
import android.view.MenuItem
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.indication
import androidx.compose.foundation.interaction.FocusInteraction
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.widget.TextViewCompat
import io.github.sokolcloud.rustket.R
import io.github.sokolcloud.rustket.app.ClipboardRules
import io.github.sokolcloud.rustket.app.FocusKeys
import io.github.sokolcloud.rustket.app.OpenText
import io.github.sokolcloud.rustket.app.ScrollKey
import io.github.sokolcloud.rustket.ffi.LocalizedText
import kotlinx.coroutines.awaitCancellation

/** The page's top bar title: "Select text" and whose message it is. */
@Composable
fun SelectTextTitle(author: String) {
    Column {
        Text(str(R.string.mobile_room_select_text_title), maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.semantics { heading() })
        if (author.isNotBlank()) {
            Text(
                author,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/**
 * A message's text to select from ([OpenText]), whole and unformatted. The platform's own text
 * view, not a `SelectionContainer`: its bar has every entry the phone offers in a text ("Share"
 * is not among Compose's), and it takes a text of any height. Nothing in it can be tapped. What
 * is saved over a rotation is the place it is scrolled to, never the text or a selection.
 * [tell] says that a copy was refused.
 */
@Composable
fun SelectTextScreen(text: OpenText, padding: PaddingValues, tell: (LocalizedText) -> Unit) {
    val context = LocalContext.current
    val density = LocalDensity.current
    val colors = MaterialTheme.colorScheme
    val body = MaterialTheme.typography.bodyMedium
    val note = MaterialTheme.typography.bodySmall
    val place = rememberSaveable(saver = TextPlace.Saver) { TextPlace() }
    val view = remember(context, text) { SelectTextView(context, text.extras, place, tell) }
    val look = with(density) {
        TextLook(
            size = body.fontSize.toPx(),
            line = body.lineHeight.roundToPx(),
            spacing = body.letterSpacing.toPx() / body.fontSize.toPx(),
            noteSize = note.fontSize.toPx(),
            color = colors.onSurface.toArgb(),
            noteColor = colors.onSurfaceVariant.toArgb(),
            accent = colors.primary.toArgb(),
            selection = colors.primary.copy(alpha = 0.4f).toArgb(),
        )
    }
    val cut = if (text.cut) str(R.string.room_render_text_cut) else null
    LaunchedEffect(view, look, cut) {
        // The page first: a long text then holds the main thread for a moment.
        withFrameNanos {}
        view.look(look, cut)
        view.show(text.text)
    }
    // The keyboard's ring, drawn here for the view inside: as [keyScroll] draws it.
    val input = LocalInputModeManager.current
    val ring = remember { MutableInteractionSource() }
    var focused by remember(view) { mutableStateOf(false) }
    val ringed = focused && input.inputMode == InputMode.Keyboard
    LaunchedEffect(ringed) {
        if (!ringed) return@LaunchedEffect
        val focus = FocusInteraction.Focus()
        ring.emit(focus)
        try {
            awaitCancellation()
        } finally {
            ring.tryEmit(FocusInteraction.Unfocus(focus))
        }
    }
    // The view fills the window, so that a drag in the margin scrolls it; the text is as wide as the messages.
    BoundedRows(Widths.Chat, Modifier.padding(padding).consumeWindowInsets(padding)) { side ->
        val sides = with(density) { (side + 16.dp).roundToPx() }
        val ends = with(density) { 16.dp.roundToPx() }
        AndroidView(
            factory = { view.also { v -> v.onFocus = { focused = it } } },
            modifier = Modifier.fillMaxSize().indication(ring, LocalIndication.current),
            update = { it.margins(sides, ends) },
        )
    }
}

/** Where the text is scrolled to: the character its first line on screen starts with (0: the top). */
internal class TextPlace(var at: Int = 0) {
    companion object {
        val Saver = Saver<TextPlace, Int>(save = { it.at }, restore = { TextPlace(it) })
    }
}

/** The text's look in pixels and colours, from the app's theme and the font size. [spacing] is in ems. */
internal data class TextLook(
    val size: Float,
    val line: Int,
    val spacing: Float,
    val noteSize: Float,
    val color: Int,
    val noteColor: Int,
    val accent: Int,
    val selection: Int,
)

/** The scrolling text of [SelectTextScreen] and the line under it ([look]'s note). Saves nothing itself. */
@SuppressLint("ViewConstructor")
internal class SelectTextView(context: Context, extras: Map<String, Boolean>, private val place: TextPlace, tell: (LocalizedText) -> Unit) : ScrollView(context) {
    val body = SelectableBody(context, extras, tell) { key -> scrollByKey(key) }
    val note = TextView(context)
    var onFocus: (Boolean) -> Unit = {}
    private var restored = false

    init {
        val column = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
        column.addView(body, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        column.addView(note, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        addView(column, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        note.visibility = GONE
        body.setOnFocusChangeListener { _, has -> onFocus(has) }
        // The text itself is the keyboard's stop.
        isFocusable = false
        // The text goes into no saved state ([SelectableBody] says so for itself).
        isSaveEnabled = false
        isSaveFromParentEnabled = false
        importantForAutofill = IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
        setOnScrollChangeListener { _, _, y, _, _ -> if (restored) place.at = topAt(y) }
    }

    fun margins(sides: Int, ends: Int) = getChildAt(0).setPadding(sides, ends, sides, ends)

    /** Applies [l]; [cut]: the line under the text, null for none. */
    fun look(l: TextLook, cut: String?) {
        body.setTextSize(TypedValue.COMPLEX_UNIT_PX, l.size)
        body.letterSpacing = l.spacing
        TextViewCompat.setLineHeight(body, l.line)
        body.setTextColor(l.color)
        body.highlightColor = l.selection
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            body.textSelectHandle?.mutate()?.let { it.setTint(l.accent); body.setTextSelectHandle(it) }
            body.textSelectHandleLeft?.mutate()?.let { it.setTint(l.accent); body.setTextSelectHandleLeft(it) }
            body.textSelectHandleRight?.mutate()?.let { it.setTint(l.accent); body.setTextSelectHandleRight(it) }
        }
        note.setTextSize(TypedValue.COMPLEX_UNIT_PX, l.noteSize)
        note.setTextColor(l.noteColor)
        note.setPadding(0, l.line / 2, 0, 0)
        note.text = cut
        note.visibility = if (cut == null) GONE else VISIBLE
    }

    /**
     * Shows [text] at the kept place. As it is, not as a `PrecomputedText`: with one the platform
     * (Android 16) misplaces the characters of a line, and a long press selects another word.
     */
    fun show(text: String) {
        body.text = text
        restored = false
        requestLayout()
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        super.onLayout(changed, l, t, r, b)
        val layout = body.layout ?: return
        if (restored || body.text.isEmpty()) return
        if (place.at > 0) scrollTo(0, top(layout, place.at))
        restored = true
    }

    private fun top(layout: Layout, at: Int): Int = getChildAt(0).paddingTop + layout.getLineTop(layout.getLineForOffset(at.coerceAtMost(body.length())))

    private fun topAt(y: Int): Int {
        val layout = body.layout ?: return 0
        val inText = y - getChildAt(0).paddingTop
        return if (inText <= 0) 0 else layout.getLineStart(layout.getLineForVertical(inText))
    }

    private fun scrollByKey(key: ScrollKey): Boolean {
        val by = FocusKeys.scroll(key, body.lineHeight.toFloat(), height.toFloat(), canScrollVertically(-1), canScrollVertically(1)) ?: return false
        scrollBy(0, by.toInt())
        return true
    }
}

/** The selectable text: a copy of it carries [extras], one refused is said by [tell]; the arrow and page keys go to [onKey], which scrolls. */
// WrongConstant: the constants lint asks for are API 29's names of the same values.
@SuppressLint("ViewConstructor", "AppCompatCustomView", "WrongConstant")
internal class SelectableBody(
    context: Context,
    private val extras: Map<String, Boolean>,
    private val tell: (LocalizedText) -> Unit,
    private val onKey: (ScrollKey) -> Boolean,
) : TextView(context) {
    /** The selection's bar, while it is shown. */
    var bar: ActionMode? = null
        private set

    init {
        setTextIsSelectable(true)
        // Without an id the bar leaves out the other apps' entries (`TextView.canProcessText`);
        // with one the view would keep a state of its own.
        id = generateViewId()
        isSaveEnabled = false
        // The focus, which a long press brings too, leaves the text where it is scrolled to.
        revealOnFocusHint = false
        // The keyboard coming to the text moves nothing: the platform's would go to the text's end.
        movementMethod = object : ArrowKeyMovementMethod() {
            override fun onTakeFocus(widget: TextView, text: Spannable, dir: Int) = Unit
        }
        breakStrategy = Layout.BREAK_STRATEGY_SIMPLE
        hyphenationFrequency = Layout.HYPHENATION_FREQUENCY_NONE
        customSelectionActionModeCallback = object : ActionMode.Callback {
            override fun onCreateActionMode(mode: ActionMode, menu: Menu): Boolean {
                bar = mode
                return true
            }

            override fun onPrepareActionMode(mode: ActionMode, menu: Menu): Boolean = false

            override fun onActionItemClicked(mode: ActionMode, item: MenuItem): Boolean = false

            override fun onDestroyActionMode(mode: ActionMode) {
                bar = null
            }
        }
    }

    /** Every way to the clipboard comes here: the bar's "Copy", Ctrl+C, a screen reader's action. Nothing changes the text. */
    override fun onTextContextMenuItem(id: Int): Boolean = when (id) {
        android.R.id.copy -> copy()
        android.R.id.cut, android.R.id.paste, android.R.id.pasteAsPlainText, android.R.id.replaceText -> false
        else -> super.onTextContextMenuItem(id)
    }

    private fun copy(): Boolean {
        val from = minOf(selectionStart, selectionEnd)
        val to = maxOf(selectionStart, selectionEnd)
        if (from < 0 || from == to) return false
        val clip = clipOf("message", text.substring(from, to), extras)
        val refused = ClipboardRules.refused { context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip) }
        if (refused != null) {
            // The selection stays.
            tell(refused)
            return false
        }
        bar?.finish()
        return true
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        val key = when (keyCode) {
            KeyEvent.KEYCODE_DPAD_UP -> ScrollKey.UP
            KeyEvent.KEYCODE_DPAD_DOWN -> ScrollKey.DOWN
            KeyEvent.KEYCODE_PAGE_UP -> ScrollKey.PAGE_UP
            KeyEvent.KEYCODE_PAGE_DOWN -> ScrollKey.PAGE_DOWN
            else -> null
        }
        // With Shift they select, as in any text; at an end the focus goes on.
        return if (key != null && event.hasNoModifiers()) onKey(key) else super.onKeyDown(keyCode, event)
    }
}

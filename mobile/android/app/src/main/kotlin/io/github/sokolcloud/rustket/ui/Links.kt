package io.github.sokolcloud.rustket.ui

import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import io.github.sokolcloud.rustket.app.MentionLook
import io.github.sokolcloud.rustket.app.RichRun

/**
 * [style] of a link in a text, and its look with the keyboard's focus: underlined, or, where it is
 * underlined already, on a ground (one that has a ground, whose letters may go under on another: not underlined). [LinkedText] finds the link that has the focus by it (Compose
 * tells no more than the style) and draws the ring.
 */
internal fun focusedLink(style: SpanStyle, colors: ColorScheme): TextLinkStyles = TextLinkStyles(
    style = style,
    focusedStyle = when (style.textDecoration) {
        TextDecoration.Underline ->
            if (style.background == Color.Unspecified) SpanStyle(background = colors.surface) else SpanStyle(textDecoration = TextDecoration.None)
        null -> SpanStyle(textDecoration = TextDecoration.Underline)
        else -> SpanStyle(textDecoration = TextDecoration.combine(listOf(TextDecoration.LineThrough, TextDecoration.Underline)))
    },
)

/**
 * How [run] looks. A link's own look is in it, not in one inside it: the focused one goes over it ([focusedLink]).
 * [taps]: a mention that opens something is underlined as a link is. [hidden]: a spoiler not shown yet has none, or the focused look would change its ground and show the text.
 */
internal fun runStyle(run: RichRun, hidden: Boolean, colors: ColorScheme, taps: Boolean = false): SpanStyle {
    val style = SpanStyle(
        fontWeight = if (run.bold || run.mention != null) FontWeight.Bold else null,
        fontStyle = if (run.italic) FontStyle.Italic else null,
        textDecoration = if (run.strike) TextDecoration.LineThrough else null,
        fontFamily = if (run.code) FontFamily.Monospace else null,
        background = when {
            hidden -> colors.onSurfaceVariant
            run.mention == MentionLook.ME -> colors.primary
            run.mention == MentionLook.EVERYONE -> colors.tertiaryContainer
            run.code -> colors.surfaceContainerHighest
            else -> Color.Unspecified
        },
        color = when {
            hidden -> colors.onSurfaceVariant
            run.mention == MentionLook.ME -> colors.onPrimary
            run.mention == MentionLook.EVERYONE -> colors.onTertiaryContainer
            run.mention != null -> colors.primary
            else -> Color.Unspecified
        },
    )
    return if ((run.link != null || taps) && !hidden) SpanStyle(color = colors.primary, textDecoration = TextDecoration.Underline).merge(style) else style
}

/** The range of the link [text] is laid out with as focused ([focusedLink]); null: none. */
internal fun focusedRange(text: AnnotatedString): IntRange? = text.getLinkAnnotations(0, text.length).firstOrNull { link ->
    val styles = (link.item as? LinkAnnotation.Clickable)?.styles ?: return@firstOrNull false
    val focused = styles.focusedStyle ?: return@firstOrNull false
    val look = styles.style?.merge(focused) ?: focused
    text.spanStyles.any { it.start == link.start && it.end == link.end && it.item == look }
}?.let { it.start until it.end }

/**
 * A text whose links are styled by [focusedLink]: the one with the keyboard's focus wears a ring.
 * Material's ring never comes to a link inside a text. Dark on light or light on dark with a gap of
 * the other, so that it is seen on every ground: a bubble, a mention's fill, a hidden spoiler's.
 */
@Composable
internal fun LinkedText(text: AnnotatedString, style: TextStyle, modifier: Modifier = Modifier, color: Color = Color.Unspecified, fontWeight: FontWeight? = null) {
    if (!text.hasLinkAnnotations(0, text.length)) {
        Text(text, style = style, modifier = modifier, color = color, fontWeight = fontWeight)
        return
    }
    var laidOut by remember { mutableStateOf<TextLayoutResult?>(null) }
    val line = MaterialTheme.colorScheme.onSurface
    val gap = MaterialTheme.colorScheme.surface
    Text(
        text,
        style = style,
        color = color,
        fontWeight = fontWeight,
        onTextLayout = { laidOut = it },
        modifier = modifier.drawWithContent {
            drawContent()
            val layout = laidOut ?: return@drawWithContent
            val range = focusedRange(layout.layoutInput.text) ?: return@drawWithContent
            // Around the letters, never over the link's own: a frame on each of its lines.
            for (n in layout.getLineForOffset(range.first)..layout.getLineForOffset(range.last)) {
                val from = maxOf(range.first, layout.getLineStart(n))
                val to = minOf(range.last + 1, layout.getLineEnd(n, visibleEnd = true))
                if (from >= to) continue
                val box = layout.getPathForRange(from, to).getBounds()
                frame(box.inflate(0.5.dp.toPx()), gap, 1.dp.toPx())
                frame(box.inflate(2.dp.toPx()), line, 2.dp.toPx())
            }
        },
    )
}

private fun DrawScope.frame(box: Rect, color: Color, width: Float) =
    drawRoundRect(color, box.topLeft, box.size, CornerRadius(2.dp.toPx()), Stroke(width))

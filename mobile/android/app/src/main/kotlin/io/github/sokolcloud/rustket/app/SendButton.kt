package io.github.sokolcloud.rustket.app

/**
 * What the button beside the field was drawn for: whose text the field had ([editing]: the message being
 * edited, its button saves; null: the draft, its button sends), and how many failures the field had shown.
 */
data class ButtonDrawn(val editing: String? = null, val failures: Long = 0)

/**
 * Which press of the button beside the field counts. "Send" and "Save" stand at the same place, and an
 * answer changes one into the other: a second tap meant for a save must not send the draft that came
 * back, nor replace a text changed elsewhere before the sentence about it was read. [Composer] asks,
 * under its lock; `mobile/rules/save-button.json` holds the cases, which the iPhone app shares.
 */
object ButtonRules {
    /** How long the button rests after the field changed its owner or showed a failure. */
    const val REST_MS = 800L

    /** [now]: what the button stands for; [drawn]: what the pressed one was drawn for; [sinceMs]: since the last change, null without one. */
    fun counts(now: ButtonDrawn, drawn: ButtonDrawn, sinceMs: Long?): Boolean =
        now == drawn && (sinceMs == null || sinceMs >= REST_MS)
}

/**
 * Which tap on the yes of a question counts ([io.github.sokolcloud.rustket.ui.QuestionYes]): none before
 * the question could be read. Two quick taps on a button would otherwise answer what came up under them.
 */
object QuestionRules {
    /** [shownMs]: how long the question's button has been there. */
    fun counts(shownMs: Long): Boolean = shownMs >= ButtonRules.REST_MS
}

package io.github.sokolcloud.rustket.app

import io.github.sokolcloud.rustket.ffi.LocalizedText

/**
 * Opens a message's link: only the address the facade gave and only for the schemes it lets
 * through ([LinkRules], checked again here), never the text shown. [start] hands the address
 * to the system (false: no app can open it), [tell] says so.
 */
class LinkOpener(
    private val start: (String) -> Boolean,
    private val tell: (LocalizedText) -> Unit,
) {
    fun open(url: String) {
        if (!LinkRules.opens(url)) return
        if (!start(url)) tell(text("mobile.room.no_app_for_link"))
    }
}

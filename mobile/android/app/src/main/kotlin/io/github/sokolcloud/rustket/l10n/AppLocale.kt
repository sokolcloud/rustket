package io.github.sokolcloud.rustket.l10n

import android.content.Context
import android.content.res.Configuration
import android.os.LocaleList
import io.github.sokolcloud.rustket.app.LanguageRules
import io.github.sokolcloud.rustket.ffi.AppLanguage
import java.util.Locale

/** This context in the app's [language] (the activity's, without an activity): for notifications. */
fun Context.inLanguage(language: AppLanguage): Context {
    val tag = LanguageRules.tag(language) ?: return this
    val config = Configuration(resources.configuration)
    config.setLocales(LocaleList(Locale.forLanguageTag(tag)))
    return createConfigurationContext(config)
}

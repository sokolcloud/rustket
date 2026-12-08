package io.github.sokolcloud.rustket.l10n

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.Configuration
import android.content.res.Resources
import android.util.Log
import io.github.sokolcloud.rustket.R
import java.util.Locale

/** The app's resources, in the configuration's language. */
class ResourcesStringSource(private val resources: Resources) : StringSource {
    override fun string(res: Int, args: Array<Any>): String = resources.getString(res, *args)

    override fun plural(res: Int, quantity: Int, args: Array<Any>): String =
        resources.getQuantityString(res, quantity, *args)
}

/**
 * The resolver a screen uses, problems logged at debug level. It reads the strings through
 * resources configured for the language of the generated file [context] resolves to
 * (`l10n_language`), so that plural forms and numbers follow that language's rules: on a device
 * whose language is not generated the English default is shown with English rules, as on the
 * desktop, not with the device's. A screen keeps one resolver per configuration (each logs a
 * problem once).
 */
// The locale set is the language the resources already resolved to: its strings (a language split
// of an app bundle, or the base for English) are installed, so there is nothing to download.
@SuppressLint("AppBundleLocaleChanges")
fun textResolver(context: Context): TextResolver {
    val language = context.resources.getString(R.string.l10n_language)
    val config = Configuration(context.resources.configuration)
    config.setLocale(Locale.forLanguageTag(language))
    val resources = context.createConfigurationContext(config).resources
    return TextResolver(ResourcesStringSource(resources), debugLog = { Log.d("Rustket.l10n", it) })
}

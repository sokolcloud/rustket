package io.github.sokolcloud.rustket.ui

import android.content.Context
import android.database.ContentObserver
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.text.format.DateFormat
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.LocalRippleThemeConfiguration
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.RippleDefaults
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import io.github.sokolcloud.rustket.app.ClockRules
import io.github.sokolcloud.rustket.ffi.ClockMode

// The desktop's blue, darker so that it reads as text (a link) on every light surface: at least
// 4.8:1, where 4.5:1 is needed; a light blue with a dark text colour in the dark scheme. Used where the system gives no
// wallpaper colours (Android 8 to 11).
internal val Brand = Color(0xFF1059CB)
private val BrandDark = Color(0xFFADC6FF)
private val OnBrandDark = Color(0xFF002E69)

internal val LightColors = lightColorScheme(primary = Brand)
internal val DarkColors = darkColorScheme(primary = BrandDark, onPrimary = OnBrandDark)

/** The app's colours, light or dark, with the wallpaper's colours from Android 12 on. */
fun rustketColors(context: Context, dark: Boolean): ColorScheme =
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        if (dark) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
    } else {
        if (dark) DarkColors else LightColors
    }

/**
 * Material 3, light or dark ([darkTheme]: the app's mode against the system's, `ThemeRules.dark`),
 * with the wallpaper's colours from Android 12 on.
 */
@Composable
fun RustketTheme(darkTheme: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    val context = LocalContext.current
    val colors = remember(context, darkTheme) { rustketColors(context, darkTheme) }
    MaterialTheme(colorScheme = colors) {
        // The keyboard's focus as a ring: Material's default is a tint that can hardly be seen.
        CompositionLocalProvider(LocalRippleThemeConfiguration provides RippleDefaults.InsetFocusRingThemeConfiguration, content = content)
    }
}

/** Whether times show 24 hours: the app's clock against the device's switch ([ProvideClock]). */
val LocalIs24 = compositionLocalOf { true }

/** Provides [LocalIs24] for [mode]; "as on this device" follows the system's switch while the app runs. */
@Composable
fun ProvideClock(mode: ClockMode, content: @Composable () -> Unit) {
    val device = rememberDeviceIs24()
    CompositionLocalProvider(LocalIs24 provides ClockRules.is24(mode, device), content = content)
}

/**
 * The device's 12/24-hour switch, read again whenever the system's setting changes. Read with the
 * application's context: with "use the locale's default" the device's own language decides, not
 * a language picked in the app.
 */
@Composable
private fun rememberDeviceIs24(): Boolean {
    val app = LocalContext.current.applicationContext
    var is24 by remember(app) { mutableStateOf(DateFormat.is24HourFormat(app)) }
    DisposableEffect(app) {
        val observer = object : ContentObserver(Handler(Looper.getMainLooper())) {
            override fun onChange(selfChange: Boolean) {
                is24 = DateFormat.is24HourFormat(app)
            }
        }
        app.contentResolver.registerContentObserver(Settings.System.getUriFor(Settings.System.TIME_12_24), false, observer)
        // A change while nothing observed (the activity made again) shows at once.
        is24 = DateFormat.is24HourFormat(app)
        onDispose { app.contentResolver.unregisterContentObserver(observer) }
    }
    return is24
}

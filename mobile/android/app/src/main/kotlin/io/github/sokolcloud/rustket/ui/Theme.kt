package io.github.sokolcloud.rustket.ui

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext

// The desktop's blue, a shade darker so that it reads as text on the light background (4.5:1);
// a light blue with a dark text colour in the dark scheme. Used where the system gives no
// wallpaper colours (Android 8 to 11).
private val Brand = Color(0xFF1366E8)
private val BrandDark = Color(0xFFADC6FF)
private val OnBrandDark = Color(0xFF002E69)

private val LightColors = lightColorScheme(primary = Brand)
private val DarkColors = darkColorScheme(primary = BrandDark, onPrimary = OnBrandDark)

/** Material 3 in the system's light or dark theme, with the wallpaper's colours from Android 12 on. */
@Composable
fun RustketTheme(darkTheme: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    val colors = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
        val context = LocalContext.current
        if (darkTheme) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
    } else {
        if (darkTheme) DarkColors else LightColors
    }
    MaterialTheme(colorScheme = colors, content = content)
}

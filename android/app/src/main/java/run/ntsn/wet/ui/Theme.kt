package run.ntsn.wet.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import run.ntsn.wet.R

val UrwGothicFamily = FontFamily(
    Font(R.font.urw_gothic_book, FontWeight.Normal),
    Font(R.font.urw_gothic_book, FontWeight.Medium),
    Font(R.font.urw_gothic_demi, FontWeight.SemiBold),
    Font(R.font.urw_gothic_demi, FontWeight.Bold),
)

val WetMonoFamily = FontFamily(
    Font(R.font.jetbrains_mono_extrabold, FontWeight.Bold),
)

data class WetPalette(
    val isDark: Boolean,
    val screen: Color,
    val surface: Color,
    val surfaceSubtle: Color,
    val border: Color,
    val borderStrong: Color,
    val ink: Color,
    val inkSecondary: Color,
    val inkMuted: Color,
    val prominentBg: Color,
    val prominentInk: Color,
    val accent: Color,
    val accentSoft: Color,
    val ok: Color,
    val warn: Color,
    val danger: Color,
)

val WetLightPalette = WetPalette(
    isDark = false,
    screen = Color(0xFFFCFCFC),
    surface = Color(0xFFFFFFFF),
    surfaceSubtle = Color(0xFFF4F4F5),
    border = Color(0xFFE4E4E7),
    borderStrong = Color(0xFFD4D4D8),
    ink = Color(0xFF27272A),
    inkSecondary = Color(0xFF6F6F79),
    inkMuted = Color(0xFF71717B),
    prominentBg = Color(0xFF27272A),
    prominentInk = Color(0xFFFCFCFC),
    accent = Color(0xFF0284C7),
    accentSoft = Color(0x140284C7),
    ok = Color(0xFF16A34A),
    warn = Color(0xFFBB4D00),
    danger = Color(0xFFC10007),
)

val WetDarkPalette = WetPalette(
    isDark = true,
    screen = Color(0xFF0A0A0A),
    surface = Color(0xFF111111),
    surfaceSubtle = Color(0xFF1A1B1B),
    border = Color(0xFF1C1C1E),
    borderStrong = Color(0xFF27272A),
    ink = Color(0xFFF5F5F5),
    inkSecondary = Color(0xFF9A9AA0),
    inkMuted = Color(0xFF737378),
    prominentBg = Color(0xFFF5F5F5),
    prominentInk = Color(0xFF0A0A0A),
    accent = Color(0xFF38BDF8),
    accentSoft = Color(0x1A38BDF8),
    ok = Color(0xFF4ADE80),
    warn = Color(0xFFFFB900),
    danger = Color(0xFFFF6467),
)

val LocalWetPalette = staticCompositionLocalOf { WetDarkPalette }

private val WetTypography = Typography(
    headlineMedium = TextStyle(
        fontFamily = UrwGothicFamily,
        fontWeight = FontWeight.Bold,
        fontSize = 24.sp,
        lineHeight = 30.sp,
        letterSpacing = (-0.5).sp,
    ),
    titleLarge = TextStyle(
        fontFamily = UrwGothicFamily,
        fontWeight = FontWeight.Bold,
        fontSize = 20.sp,
        lineHeight = 26.sp,
        letterSpacing = (-0.3).sp,
    ),
    titleMedium = TextStyle(
        fontFamily = UrwGothicFamily,
        fontWeight = FontWeight.SemiBold,
        fontSize = 16.sp,
        lineHeight = 22.sp,
    ),
    bodyLarge = TextStyle(
        fontFamily = UrwGothicFamily,
        fontWeight = FontWeight.Normal,
        fontSize = 15.sp,
        lineHeight = 21.sp,
    ),
    bodyMedium = TextStyle(
        fontFamily = UrwGothicFamily,
        fontWeight = FontWeight.Normal,
        fontSize = 13.5.sp,
        lineHeight = 19.sp,
    ),
    labelLarge = TextStyle(
        fontFamily = UrwGothicFamily,
        fontWeight = FontWeight.SemiBold,
        fontSize = 14.sp,
        lineHeight = 18.sp,
    ),
    labelSmall = TextStyle(
        fontFamily = UrwGothicFamily,
        fontWeight = FontWeight.SemiBold,
        fontSize = 11.sp,
        lineHeight = 14.sp,
        letterSpacing = 0.8.sp,
    ),
)

@Composable
fun WetTheme(
    themePref: String = "system",
    content: @Composable () -> Unit,
) {
    val systemDark = isSystemInDarkTheme()
    val useDark = when (themePref) {
        "light" -> false
        "dark" -> true
        else -> systemDark
    }
    val palette = if (useDark) WetDarkPalette else WetLightPalette
    val colorScheme = if (useDark) {
        darkColorScheme(
            primary = palette.prominentBg,
            onPrimary = palette.prominentInk,
            secondary = palette.accent,
            background = palette.screen,
            onBackground = palette.ink,
            surface = palette.surface,
            onSurface = palette.ink,
            surfaceVariant = palette.surfaceSubtle,
            onSurfaceVariant = palette.inkSecondary,
            outline = palette.border,
            error = palette.danger,
        )
    } else {
        lightColorScheme(
            primary = palette.prominentBg,
            onPrimary = palette.prominentInk,
            secondary = palette.accent,
            background = palette.screen,
            onBackground = palette.ink,
            surface = palette.surface,
            onSurface = palette.ink,
            surfaceVariant = palette.surfaceSubtle,
            onSurfaceVariant = palette.inkSecondary,
            outline = palette.border,
            error = palette.danger,
        )
    }

    CompositionLocalProvider(LocalWetPalette provides palette) {
        MaterialTheme(
            colorScheme = colorScheme,
            typography = WetTypography,
            content = content,
        )
    }
}

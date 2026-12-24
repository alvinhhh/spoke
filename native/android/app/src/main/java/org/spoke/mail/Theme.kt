package org.spoke.mail

import android.app.UiModeManager
import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.unit.sp

/** One mailbox's color. It repeats on the mailbox name, its senders' initials and the address a reply comes from. */
internal data class Accent(val text: Color, val container: Color, val onContainer: Color)

/** Warm neutrals with one teal for actions. The first mailbox shares the teal and the second is periwinkle. */
internal class Palette(val colors: ColorScheme, third: Accent, fourth: Accent) {
    val accents = listOf(
        Accent(colors.primary, colors.primaryContainer, colors.onPrimaryContainer),
        Accent(colors.tertiary, colors.tertiaryContainer, colors.onTertiaryContainer), third, fourth,
    )
}

private val light = lightColorScheme(
    primary = Color(0xff0f6259), onPrimary = Color.White, primaryContainer = Color(0xffd5e9e4), onPrimaryContainer = Color(0xff0a443d),
    secondary = Color(0xff4f625e), onSecondary = Color.White, secondaryContainer = Color(0xffdce8e4), onSecondaryContainer = Color(0xff1f3b36),
    tertiary = Color(0xff4a5a8c), onTertiary = Color.White, tertiaryContainer = Color(0xffe0e5f4), onTertiaryContainer = Color(0xff2b396a),
    error = Color(0xffa3352b), onError = Color.White, errorContainer = Color(0xfff8ded9), onErrorContainer = Color(0xff5e1610),
    background = Color(0xfffbf9f5), onBackground = Color(0xff1d1b17), surface = Color(0xfffbf9f5), onSurface = Color(0xff1d1b17),
    surfaceVariant = Color(0xffe5e1d8), onSurfaceVariant = Color(0xff504b43), surfaceTint = Color(0xff0f6259),
    outline = Color(0xff7b766c), outlineVariant = Color(0xffddd8ce),
    inverseSurface = Color(0xff33302b), inverseOnSurface = Color(0xfff4f0e8), inversePrimary = Color(0xff8ccbc3),
    surfaceContainerLowest = Color.White, surfaceContainerLow = Color(0xfff6f3ed), surfaceContainer = Color(0xfff1eee7),
    surfaceContainerHigh = Color(0xffebe7df), surfaceContainerHighest = Color(0xffe5e1d8),
)
private val dark = darkColorScheme(
    primary = Color(0xff8ccbc3), onPrimary = Color(0xff05332e), primaryContainer = Color(0xff1f4843), onPrimaryContainer = Color(0xffbde7e0),
    secondary = Color(0xffb5c9c4), onSecondary = Color(0xff20342f), secondaryContainer = Color(0xff2f403c), onSecondaryContainer = Color(0xffd3e6e1),
    tertiary = Color(0xffb3bfe8), onTertiary = Color(0xff1b274f), tertiaryContainer = Color(0xff333e65), onTertiaryContainer = Color(0xffdae1fa),
    error = Color(0xfff2b0a5), onError = Color(0xff5a140d), errorContainer = Color(0xff6e2a21), onErrorContainer = Color(0xfffbdad3),
    background = Color(0xff171613), onBackground = Color(0xffe9e5dc), surface = Color(0xff171613), onSurface = Color(0xffe9e5dc),
    surfaceVariant = Color(0xff37352f), onSurfaceVariant = Color(0xffc6c1b6), surfaceTint = Color(0xff8ccbc3),
    outline = Color(0xff948f84), outlineVariant = Color(0xff3c3933),
    inverseSurface = Color(0xffe9e5dc), inverseOnSurface = Color(0xff33302b), inversePrimary = Color(0xff0f6259),
    surfaceContainerLowest = Color(0xff100f0d), surfaceContainerLow = Color(0xff1d1c18), surfaceContainer = Color(0xff22211c),
    surfaceContainerHigh = Color(0xff2c2a25), surfaceContainerHighest = Color(0xff37352f),
)

internal val LightPalette = Palette(light,
    Accent(Color(0xff785316), Color(0xfff3e6cf), Color(0xff573a08)), Accent(Color(0xff7e4766), Color(0xfff4e1eb), Color(0xff5a2b47)))
internal val DarkPalette = Palette(dark,
    Accent(Color(0xffe2c08a), Color(0xff4e3b18), Color(0xfff6e1bb)), Accent(Color(0xffe3b3cb), Color(0xff55364a), Color(0xfff8dcea)))
/** Used when the system contrast setting is raised. Text reaches 7:1 and dividers become visible lines. */
internal val LightContrastPalette = Palette(light.copy(
    primary = Color(0xff06453e), primaryContainer = Color(0xffc3dfd8), onPrimaryContainer = Color(0xff04312c),
    secondary = Color(0xff2f423e), secondaryContainer = Color(0xffc9dbd6), onSecondaryContainer = Color(0xff0f2a26),
    tertiary = Color(0xff2a3868), tertiaryContainer = Color(0xffcdd5ee), onTertiaryContainer = Color(0xff18244f),
    error = Color(0xff7a1d15), errorContainer = Color(0xfff3cbc4), onErrorContainer = Color(0xff430b07),
    onSurfaceVariant = Color(0xff2f2b25), outline = Color(0xff4c483f), outlineVariant = Color(0xff7b766c)),
    Accent(Color(0xff533806), Color(0xffebd8b4), Color(0xff3b2603)), Accent(Color(0xff5b2c48), Color(0xffeacddc), Color(0xff3f1a31)))
internal val DarkContrastPalette = Palette(dark.copy(
    primary = Color(0xffb9ece5), onPrimary = Color(0xff00211d), primaryContainer = Color(0xff2c6059), onPrimaryContainer = Color(0xffe6fbf7),
    secondary = Color(0xffdaebe7), secondaryContainer = Color(0xff435753), onSecondaryContainer = Color(0xfff1fbf8),
    tertiary = Color(0xffd8e0fc), onTertiary = Color(0xff0e193d), tertiaryContainer = Color(0xff46538a), onTertiaryContainer = Color(0xfff1f4ff),
    error = Color(0xffffd9d2), onError = Color(0xff3a0703), errorContainer = Color(0xff8c3a2f), onErrorContainer = Color(0xfffff0ed),
    onSurfaceVariant = Color(0xfff0ece2), outline = Color(0xffcdc8bc), outlineVariant = Color(0xff948f84)),
    Accent(Color(0xfff8dfb3), Color(0xff68501f), Color(0xfffff5e2)), Accent(Color(0xfffad9e8), Color(0xff714a62), Color(0xfffff0f7)))

private val LocalPalette = staticCompositionLocalOf { LightPalette }

@Composable internal fun Mailbox.accent(accountId: String): Accent {
    val accents = LocalPalette.current.accents
    return accents[accounts.indexOfFirst { it.id == accountId }.coerceAtLeast(0) % accents.size]
}

/** The device's own typeface, without Material's extra letter spacing. */
private val typography = Typography().run {
    fun TextStyle.set(size: Int, line: Int, weight: FontWeight = FontWeight.Normal, breaks: LineBreak = LineBreak.Simple) =
        copy(fontSize = size.sp, lineHeight = line.sp, fontWeight = weight, letterSpacing = 0.sp, lineBreak = breaks)
    copy(
        headlineSmall = headlineSmall.set(24, 30, FontWeight.Medium, LineBreak.Heading),
        titleLarge = titleLarge.set(22, 28, FontWeight.Medium, LineBreak.Heading),
        titleMedium = titleMedium.set(16, 22, FontWeight.Medium),
        titleSmall = titleSmall.set(14, 20, FontWeight.SemiBold),
        bodyLarge = bodyLarge.set(16, 25, breaks = LineBreak.Paragraph),
        bodyMedium = bodyMedium.set(14, 20),
        bodySmall = bodySmall.set(13, 18),
        labelLarge = labelLarge.set(14, 20, FontWeight.Medium),
        labelMedium = labelMedium.set(13, 18, FontWeight.Medium),
        labelSmall = labelSmall.set(12, 16, FontWeight.Medium),
    )
}

@Composable internal fun SpokeTheme(dark: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    LocalConfiguration.current // Read again after the contrast setting changes.
    val contrast = Build.VERSION.SDK_INT >= 34 &&
        LocalContext.current.getSystemService(UiModeManager::class.java).contrast >= 0.5f
    val palette = if (dark) (if (contrast) DarkContrastPalette else DarkPalette) else if (contrast) LightContrastPalette else LightPalette
    CompositionLocalProvider(LocalPalette provides palette) {
        MaterialTheme(colorScheme = palette.colors, typography = typography, content = content)
    }
}

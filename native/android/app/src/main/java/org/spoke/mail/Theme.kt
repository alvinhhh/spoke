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
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.sp

/**
 * White or graphite surfaces with gray text. Teal marks what is new and what can be done, and nothing else.
 * It never fills a large area, so the one filled button on a screen uses the secondary pair, which is close to the text color.
 * The first mailbox is named in the ordinary quiet gray. [others] tell further mailboxes apart.
 */
internal class Palette(val colors: ColorScheme, others: List<Color>) {
    val names = listOf(colors.onSurfaceVariant) + others
}

private val light = lightColorScheme(
    primary = Color(0xff0f6259), onPrimary = Color.White, primaryContainer = Color(0xffe0e9e7), onPrimaryContainer = Color(0xff0a443d),
    secondary = Color(0xff2c2d30), onSecondary = Color.White, secondaryContainer = Color(0xffe9eaec), onSecondaryContainer = Color(0xff1b1c1e),
    tertiary = Color(0xff4a5878), onTertiary = Color.White, tertiaryContainer = Color(0xffe4e7ef), onTertiaryContainer = Color(0xff2b3650),
    error = Color(0xffa3352b), onError = Color.White, errorContainer = Color(0xfff9e1dd), onErrorContainer = Color(0xff5e1610),
    background = Color.White, onBackground = Color(0xff1b1c1e), surface = Color.White, onSurface = Color(0xff1b1c1e),
    surfaceVariant = Color(0xffe9eaec), onSurfaceVariant = Color(0xff5b5e64), surfaceTint = Color(0xff5b5e64),
    outline = Color(0xff7a7d83), outlineVariant = Color(0xffe2e3e6),
    inverseSurface = Color(0xff2c2d30), inverseOnSurface = Color(0xfff3f3f5), inversePrimary = Color(0xff8fcbc2),
    surfaceBright = Color.White, surfaceDim = Color(0xffdcdde0),
    surfaceContainerLowest = Color.White, surfaceContainerLow = Color(0xfffafafb), surfaceContainer = Color(0xfff5f5f6),
    surfaceContainerHigh = Color(0xfff0f0f2), surfaceContainerHighest = Color(0xffe8e9eb),
)
private val dark = darkColorScheme(
    primary = Color(0xff8fcbc2), onPrimary = Color(0xff05332e), primaryContainer = Color(0xff2c3b39), onPrimaryContainer = Color(0xffd3eae6),
    secondary = Color(0xffdcdde1), onSecondary = Color(0xff1b1c1e), secondaryContainer = Color(0xff303236), onSecondaryContainer = Color(0xffe6e6e8),
    tertiary = Color(0xffb1bddb), onTertiary = Color(0xff1e2940), tertiaryContainer = Color(0xff333c52), onTertiaryContainer = Color(0xffdce3f5),
    error = Color(0xfff2b0a5), onError = Color(0xff5a140d), errorContainer = Color(0xff5e2a23), onErrorContainer = Color(0xfffbdad3),
    background = Color(0xff17181a), onBackground = Color(0xffe6e6e8), surface = Color(0xff17181a), onSurface = Color(0xffe6e6e8),
    surfaceVariant = Color(0xff303236), onSurfaceVariant = Color(0xffa9acb2), surfaceTint = Color(0xffa9acb2),
    outline = Color(0xff8a8d93), outlineVariant = Color(0xff35373b),
    inverseSurface = Color(0xffe6e6e8), inverseOnSurface = Color(0xff2c2d30), inversePrimary = Color(0xff0f6259),
    surfaceBright = Color(0xff3a3c40), surfaceDim = Color(0xff17181a),
    surfaceContainerLowest = Color(0xff101113), surfaceContainerLow = Color(0xff1d1e21), surfaceContainer = Color(0xff212225),
    surfaceContainerHigh = Color(0xff2a2b2f), surfaceContainerHighest = Color(0xff35373b),
)

internal val LightPalette = Palette(light, listOf(light.tertiary, Color(0xff6b5434), Color(0xff6d4a60)))
internal val DarkPalette = Palette(dark, listOf(dark.tertiary, Color(0xffd2bc98), Color(0xffd3b2c6)))
/** Used when the system contrast setting is raised. Text reaches 7:1 and dividers become visible lines. */
internal val LightContrastPalette = Palette(light.copy(
    primary = Color(0xff06453e), onPrimaryContainer = Color(0xff04312c),
    secondary = Color(0xff0e0f10), secondaryContainer = Color(0xffdcdde0), onSecondaryContainer = Color(0xff0e0f10),
    tertiary = Color(0xff2b3650), onTertiaryContainer = Color(0xff18203a),
    error = Color(0xff7a1d15), onErrorContainer = Color(0xff430b07),
    onBackground = Color(0xff0e0f10), onSurface = Color(0xff0e0f10), onSurfaceVariant = Color(0xff35373b),
    outline = Color(0xff4c4f54), outlineVariant = Color(0xff7a7d83)),
    listOf(Color(0xff2b3650), Color(0xff4a3719), Color(0xff4c2d41)))
internal val DarkContrastPalette = Palette(dark.copy(
    primary = Color(0xffbdebe3), onPrimary = Color(0xff00211d), onPrimaryContainer = Color(0xfff0fbf9),
    secondary = Color.White, onSecondary = Color(0xff0e0f10), secondaryContainer = Color(0xff404247), onSecondaryContainer = Color.White,
    tertiary = Color(0xffd8e0f5), onTertiary = Color(0xff101a30), onTertiaryContainer = Color.White,
    error = Color(0xffffd9d2), onError = Color(0xff3a0703), onErrorContainer = Color(0xfffff0ed),
    onBackground = Color.White, onSurface = Color.White, onSurfaceVariant = Color(0xffdcdde1),
    outline = Color(0xffc4c6cb), outlineVariant = Color(0xff8a8d93)),
    listOf(Color(0xffd8e0f5), Color(0xffefdcbd), Color(0xfff0d5e4)))

private val LocalPalette = staticCompositionLocalOf { LightPalette }

/** Repeats what the mailbox's name says, so it never has to be recognized on its own. */
@Composable internal fun Mailbox.nameColor(accountId: String): Color {
    val names = LocalPalette.current.names
    return names[accounts.indexOfFirst { it.id == accountId }.coerceAtLeast(0) % names.size]
}

/**
 * The device's own typeface in five sizes: 28 names the mailbox, 22 the subject, 16 is for reading and people,
 * 14 for everything about a message, and 12 for details at the edge.
 */
private val typography = Typography().run {
    fun TextStyle.set(size: Int, line: Int, weight: FontWeight = FontWeight.Normal, breaks: LineBreak = LineBreak.Simple) = copy(
        fontSize = size.sp, lineHeight = line.sp, fontWeight = weight, lineBreak = breaks,
        // Mail runs in the direction of its own script, whatever the language of the device is.
        textDirection = TextDirection.Content,
        letterSpacing = if (size > 22) (-0.25).sp else if (size < 14) 0.2.sp else 0.sp)
    copy(
        headlineMedium = headlineMedium.set(28, 36, FontWeight.Medium, LineBreak.Heading),
        headlineSmall = headlineSmall.set(22, 28, FontWeight.Medium, LineBreak.Heading),
        titleLarge = titleLarge.set(22, 28, FontWeight.Medium, LineBreak.Heading),
        titleMedium = titleMedium.set(16, 24, FontWeight.Medium),
        titleSmall = titleSmall.set(14, 20, FontWeight.Medium),
        bodyLarge = bodyLarge.set(16, 24, breaks = LineBreak.Paragraph),
        bodyMedium = bodyMedium.set(14, 20),
        bodySmall = bodySmall.set(12, 16),
        labelLarge = labelLarge.set(14, 20, FontWeight.Medium),
        labelMedium = labelMedium.set(12, 16, FontWeight.Medium),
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

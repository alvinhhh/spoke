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

internal class Palette(
    val colors: ColorScheme,
    val star: Color,
    private val senderTints: List<Color>,
    private val microsoft: Color = colors.onSurfaceVariant,
    private val other: Color = colors.onSurfaceVariant,
) {
    val unread: Color get() = colors.primary
    fun senderTint(sender: String): Color {
        val hash = sender.hashCode()
        return senderTints[Math.floorMod(hash xor (hash ushr 16), senderTints.size)]
    }

    /** Match the Apple clients. Names distinguish mailboxes at the same provider. */
    fun accountInk(provider: Provider?): Color = when (provider) {
        Provider.graph -> microsoft
        null -> colors.onSurfaceVariant
        else -> other
    }
}

private val light = lightColorScheme(
    primary = Color(0xff12665f), onPrimary = Color.White, primaryContainer = Color(0xffe4f1ef), onPrimaryContainer = Color(0xff12665f),
    secondary = Color(0xff12665f), onSecondary = Color.White, secondaryContainer = Color(0xffe4f1ef), onSecondaryContainer = Color(0xff12665f),
    tertiary = Color(0xff4a5878), onTertiary = Color.White, tertiaryContainer = Color(0xffe4e7ef), onTertiaryContainer = Color(0xff2b3650),
    error = Color(0xffa3352b), onError = Color.White, errorContainer = Color(0xfff9e1dd), onErrorContainer = Color(0xff5e1610),
    background = Color.White, onBackground = Color(0xff202630), surface = Color.White, onSurface = Color(0xff202630),
    surfaceVariant = Color(0xffedf2f6), onSurfaceVariant = Color(0xff626d79), surfaceTint = Color(0xff12665f),
    outline = Color(0xff78818e), outlineVariant = Color(0xffe3e8ed),
    inverseSurface = Color(0xff28313a), inverseOnSurface = Color(0xfff6f8fa), inversePrimary = Color(0xff99dcd2),
    surfaceBright = Color.White, surfaceDim = Color(0xffdce2e8),
    surfaceContainerLowest = Color.White, surfaceContainerLow = Color(0xfff6f8fa), surfaceContainer = Color(0xfff2f5f8),
    surfaceContainerHigh = Color(0xffedf2f6), surfaceContainerHighest = Color(0xffe3e9ef),
)
private val dark = darkColorScheme(
    primary = Color(0xff8bd4cb), onPrimary = Color(0xff073834), primaryContainer = Color(0xff1b3c3b), onPrimaryContainer = Color(0xffa2e4dc),
    secondary = Color(0xff8bd4cb), onSecondary = Color(0xff073834), secondaryContainer = Color(0xff1b3c3b), onSecondaryContainer = Color(0xffa2e4dc),
    tertiary = Color(0xffb1bddb), onTertiary = Color(0xff1e2940), tertiaryContainer = Color(0xff333c52), onTertiaryContainer = Color(0xffdce3f5),
    error = Color(0xfff2b0a5), onError = Color(0xff5a140d), errorContainer = Color(0xff5e2a23), onErrorContainer = Color(0xfffbdad3),
    background = Color(0xff12171d), onBackground = Color(0xffe5eaf0), surface = Color(0xff12171d), onSurface = Color(0xffe5eaf0),
    surfaceVariant = Color(0xff273039), onSurfaceVariant = Color(0xffb0bbc6), surfaceTint = Color(0xff8bd4cb),
    outline = Color(0xff919ca8), outlineVariant = Color(0xff333d46),
    inverseSurface = Color(0xffe5eaf0), inverseOnSurface = Color(0xff202630), inversePrimary = Color(0xff12665f),
    surfaceBright = Color(0xff373f47), surfaceDim = Color(0xff12171d),
    surfaceContainerLowest = Color(0xff0d1116), surfaceContainerLow = Color(0xff181e25), surfaceContainer = Color(0xff1e252d),
    surfaceContainerHigh = Color(0xff273039), surfaceContainerHighest = Color(0xff323c45),
)

private val lightTints = listOf(Color(0xffe4f1ef), Color(0xffe9eff8), Color(0xffe7f1eb), Color(0xfff0eef6))
private val darkTints = listOf(Color(0xff263e42), Color(0xff293849), Color(0xff293f39), Color(0xff383546))

internal val LightPalette = Palette(light, star = Color(0xffac6700), senderTints = lightTints,
    microsoft = Color(0xff355f68), other = Color(0xff505f7a))
internal val DarkPalette = Palette(dark, star = Color(0xffffc165), senderTints = darkTints,
    microsoft = Color(0xff94c8d3), other = Color(0xffbdcae2))
/** Used when the system contrast setting is raised. Text reaches 7:1 and dividers become visible lines. */
internal val LightContrastPalette = Palette(light.copy(
    primary = Color(0xff0e0f10), onPrimaryContainer = Color(0xff0e0f10),
    secondary = Color(0xff0e0f10), secondaryContainer = Color(0xffdcdde0), onSecondaryContainer = Color(0xff0e0f10),
    tertiary = Color(0xff2b3650), onTertiaryContainer = Color(0xff18203a),
    error = Color(0xff7a1d15), onErrorContainer = Color(0xff430b07),
    onBackground = Color(0xff0e0f10), onSurface = Color(0xff0e0f10), onSurfaceVariant = Color(0xff35373b),
    outline = Color(0xff4c4f54), outlineVariant = Color(0xff7a7d83)),
    senderTints = lightTints, star = Color(0xff684000))
internal val DarkContrastPalette = Palette(dark.copy(
    primary = Color(0xffffffff), onPrimary = Color(0xff0e0f10), onPrimaryContainer = Color(0xffffffff),
    secondary = Color.White, onSecondary = Color(0xff0e0f10), secondaryContainer = Color(0xff404247), onSecondaryContainer = Color.White,
    tertiary = Color(0xffd8e0f5), onTertiary = Color(0xff101a30), onTertiaryContainer = Color.White,
    error = Color(0xffffd9d2), onError = Color(0xff3a0703), onErrorContainer = Color(0xfffff0ed),
    onBackground = Color.White, onSurface = Color.White, onSurfaceVariant = Color(0xffdcdde1),
    outline = Color(0xffc4c6cb), outlineVariant = Color(0xff8a8d93)),
    senderTints = darkTints, star = Color(0xffffe0a2))

internal val LocalPalette = staticCompositionLocalOf { LightPalette }

/**
 * The device's own typeface in five sizes: 28 for page headings, 22 the subject, 16 is for reading and people,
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

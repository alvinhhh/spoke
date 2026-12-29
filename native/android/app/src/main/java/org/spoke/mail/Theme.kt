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

internal data class SenderTone(val fill: Color, val ink: Color)

internal class Palette(
    val colors: ColorScheme,
    val star: Color,
    private val senderTints: List<SenderTone>,
    val unreadMarker: Color = colors.primary,
    private val microsoft: Color = colors.onSurfaceVariant,
    private val other: Color = colors.onSurfaceVariant,
    onWelcome: ColorScheme.() -> ColorScheme = { this },
) {
    /** The first screen looks like the website. Its main button uses the secondary colors, as it does elsewhere. */
    val welcome: ColorScheme = colors.onWelcome()
    val unread: Color get() = colors.primary
    fun senderTint(sender: String): SenderTone {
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
    primary = Color(0xffb53c22), onPrimary = Color.White, primaryContainer = Color(0xffffebe5), onPrimaryContainer = Color(0xff942f19),
    secondary = Color(0xff292a30), onSecondary = Color.White, secondaryContainer = Color(0xffedeef2), onSecondaryContainer = Color(0xff202124),
    tertiary = Color(0xff4a5878), onTertiary = Color.White, tertiaryContainer = Color(0xffe4e7ef), onTertiaryContainer = Color(0xff2b3650),
    error = Color(0xffa3352b), onError = Color.White, errorContainer = Color(0xfff9e1dd), onErrorContainer = Color(0xff5e1610),
    background = Color.White, onBackground = Color(0xff202124), surface = Color.White, onSurface = Color(0xff202124),
    surfaceVariant = Color(0xffedeef2), onSurfaceVariant = Color(0xff61636b), surfaceTint = Color(0xff202124),
    outline = Color(0xff777982), outlineVariant = Color(0xffe5e5e9),
    inverseSurface = Color(0xff292a30), inverseOnSurface = Color(0xfff7f7f8), inversePrimary = Color(0xffffa38b),
    surfaceBright = Color.White, surfaceDim = Color(0xffdedee2),
    surfaceContainerLowest = Color.White, surfaceContainerLow = Color(0xfff7f7f8), surfaceContainer = Color(0xfff4f4f6),
    surfaceContainerHigh = Color(0xffeff0f3), surfaceContainerHighest = Color(0xffe6e7eb),
)
private val dark = darkColorScheme(
    primary = Color(0xffffa38b), onPrimary = Color(0xff481708), primaryContainer = Color(0xff51291f), onPrimaryContainer = Color(0xffffbca9),
    secondary = Color(0xffedeef2), onSecondary = Color(0xff202124), secondaryContainer = Color(0xff383a41), onSecondaryContainer = Color(0xfff5f5f7),
    tertiary = Color(0xffb1bddb), onTertiary = Color(0xff1e2940), tertiaryContainer = Color(0xff333c52), onTertiaryContainer = Color(0xffdce3f5),
    error = Color(0xfff2b0a5), onError = Color(0xff5a140d), errorContainer = Color(0xff5e2a23), onErrorContainer = Color(0xfffbdad3),
    background = Color(0xff202124), onBackground = Color(0xfff1f1f3), surface = Color(0xff202124), onSurface = Color(0xfff1f1f3),
    surfaceVariant = Color(0xff383a41), onSurfaceVariant = Color(0xffb8bbc4), surfaceTint = Color(0xfff1f1f3),
    outline = Color(0xff989aa3), outlineVariant = Color(0xff3b3d43),
    inverseSurface = Color(0xffedeef2), inverseOnSurface = Color(0xff202124), inversePrimary = Color(0xffb53c22),
    surfaceBright = Color(0xff42444b), surfaceDim = Color(0xff18191c),
    surfaceContainerLowest = Color(0xff131417), surfaceContainerLow = Color(0xff18191c), surfaceContainer = Color(0xff292a2e),
    surfaceContainerHigh = Color(0xff303136), surfaceContainerHighest = Color(0xff3e4047),
)

private val lightTints = listOf(
    SenderTone(Color(0xfff4e6d3), Color(0xff614321)),
    SenderTone(Color(0xffe4e9d7), Color(0xff414d26)),
    SenderTone(Color(0xfff2e1ea), Color(0xff63314d)),
    SenderTone(Color(0xffe7e4f7), Color(0xff463973)),
    SenderTone(Color(0xffdcecef), Color(0xff244c55)),
    SenderTone(Color(0xffdfe9f9), Color(0xff2d4771)),
    SenderTone(Color(0xfff7e2d9), Color(0xff6b3729)),
    SenderTone(Color(0xffddede4), Color(0xff254e3a)),
)
private val darkTints = listOf(
    SenderTone(Color(0xff463829), Color(0xffffdfb4)),
    SenderTone(Color(0xff353d2b), Color(0xffddebb8)),
    SenderTone(Color(0xff49303e), Color(0xffffd5ea)),
    SenderTone(Color(0xff393450), Color(0xffe1d9ff)),
    SenderTone(Color(0xff263e45), Color(0xffc6edf4)),
    SenderTone(Color(0xff2c394f), Color(0xffd3e3ff)),
    SenderTone(Color(0xff4b332d), Color(0xffffdbcc)),
    SenderTone(Color(0xff293f35), Color(0xffc7eed8)),
)

private val Tomato = Color(0xffd23e20)
private val NearBlack = Color(0xff080808)

internal val LightPalette = Palette(light, star = Color(0xffac6700), senderTints = lightTints,
    unreadMarker = Color(0xffe35333), microsoft = Color(0xff48516a), other = Color(0xff51535b),
    onWelcome = { copy(secondary = Tomato, onSecondary = Color.White, onBackground = NearBlack, onSurface = NearBlack) })
internal val DarkPalette = Palette(dark, star = Color(0xffffc165), senderTints = darkTints,
    unreadMarker = Color(0xffff8769), microsoft = Color(0xffc1cbe1), other = Color(0xffc9cbd2),
    onWelcome = { copy(secondary = Tomato, onSecondary = Color.White, background = NearBlack, surface = NearBlack,
        onBackground = Color.White, onSurface = Color.White) })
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
    senderTints = darkTints, star = Color(0xffffe0a2),
    onWelcome = { copy(background = NearBlack, surface = NearBlack) })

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

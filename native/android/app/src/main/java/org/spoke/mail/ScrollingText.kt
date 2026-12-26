package org.spoke.mail

import android.graphics.Typeface
import android.graphics.text.LineBreaker
import android.text.SpannableString
import android.text.Spanned
import android.text.style.BackgroundColorSpan
import android.text.style.RelativeSizeSpan
import android.text.style.StyleSpan
import android.text.style.TypefaceSpan
import android.util.TypedValue
import android.view.ActionMode
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.view.ViewGroup.LayoutParams
import android.view.textclassifier.TextClassifier
import android.widget.TextView
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.get
import androidx.core.view.size

/** Keep ordinary messages in the thread's scroll. Bound even the first measurement of a
 * very long body, since Compose cannot represent a layout millions of pixels high. */
@Composable internal fun MessageText(content: AnnotatedString, modifier: Modifier = Modifier) {
    val style = MaterialTheme.typography.bodyLarge
    var overflow by remember(content, LocalDensity.current) { mutableStateOf(false) }
    if (overflow) {
        ScrollingText(remember(content) { content.displaySpans() }, style, modifier)
    } else SelectionContainer(modifier) {
        Text(content, Modifier.fillMaxWidth(), style = style, maxLines = 256,
            onTextLayout = { if (it.didOverflowHeight) overflow = true })
    }
}

/** Mirror the display hints from formattedBody when a message needs its own viewport. */
private fun AnnotatedString.displaySpans(): CharSequence {
    if (spanStyles.isEmpty()) return text
    val result = SpannableString(text)
    for ((style, start, end) in spanStyles) {
        fun apply(span: Any) = result.setSpan(span, start, end, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        if (style.background != Color.Unspecified) apply(BackgroundColorSpan(style.background.toArgb()))
        if (style.fontWeight != null) apply(StyleSpan(Typeface.BOLD))
        if (style.fontStyle == FontStyle.Italic) apply(StyleSpan(Typeface.ITALIC))
        if (style.fontFamily == FontFamily.Monospace) apply(TypefaceSpan("monospace"))
        if (style.fontSize.isEm && style.fontSize.value != 1f) apply(RelativeSizeSpan(style.fontSize.value))
    }
    return result
}

/** Let Android wrap and scroll one continuous selection, including very long lines. */
@Composable internal fun ScrollingText(content: CharSequence, style: TextStyle, modifier: Modifier = Modifier) {
    val color = MaterialTheme.colorScheme.onSurface.toArgb()
    val highlight = LocalTextSelectionColors.current.backgroundColor.toArgb()
    val size = with(LocalDensity.current) { style.fontSize.toPx() }
    val line = with(LocalDensity.current) { style.lineHeight.roundToPx() }
    key(content) {
        AndroidView(modifier = modifier.fillMaxWidth().heightIn(max = 440.dp), factory = { context ->
            TextView(context).apply {
                layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT)
                isSaveEnabled = false
                isSaveFromParentEnabled = false
                importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO
                if (android.os.Build.VERSION.SDK_INT >= 30) importantForContentCapture = View.IMPORTANT_FOR_CONTENT_CAPTURE_NO
                autoLinkMask = 0
                linksClickable = false
                setTextClassifier(TextClassifier.NO_OP)
                setTextIsSelectable(true)
                customSelectionActionModeCallback = CopySelection
                if (android.os.Build.VERSION.SDK_INT >= 29) breakStrategy = LineBreaker.BREAK_STRATEGY_SIMPLE
                isVerticalScrollBarEnabled = true
                text = content
            }
        }, update = {
            it.setTextColor(color)
            it.highlightColor = highlight
            it.setTextSize(TypedValue.COMPLEX_UNIT_PX, size)
            it.setLineHeight(line)
        })
    }
}

// A selection can be copied locally. Leave out Share and actions supplied by other apps.
private object CopySelection : ActionMode.Callback {
    private fun allowed(item: MenuItem) = item.itemId == android.R.id.copy || item.itemId == android.R.id.selectAll
    private fun filter(menu: Menu): Boolean {
        val before = menu.size
        for (index in before - 1 downTo 0) {
            val item = menu[index]
            if (!allowed(item)) menu.removeItem(item.itemId)
        }
        return menu.size != before
    }
    override fun onCreateActionMode(mode: ActionMode, menu: Menu): Boolean {
        filter(menu)
        return true
    }
    override fun onPrepareActionMode(mode: ActionMode, menu: Menu) = filter(menu)
    override fun onActionItemClicked(mode: ActionMode, item: MenuItem) = !allowed(item)
    override fun onDestroyActionMode(mode: ActionMode) = Unit
}

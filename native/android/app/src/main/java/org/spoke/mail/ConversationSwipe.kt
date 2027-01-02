package org.spoke.mail

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.layout.Row as HStack
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import kotlin.math.abs

/** Only slide the reader viewport. The reply controls, toolbar and adjacent panes stay put. */
@Composable internal fun ConversationList(vm: Mailbox, list: LazyListState, padding: PaddingValues,
                                         done: (() -> Boolean)?, content: LazyListScope.() -> Unit) {
    val settings = vm.settings
    val direction = LocalLayoutDirection.current
    val rtl = direction == LayoutDirection.Rtl
    val edges = WindowInsets.systemGestures
    val haptics = LocalHapticFeedback.current
    var drag by remember { mutableFloatStateOf(0f) }
    val offset by animateFloatAsState(drag, if (drag == 0f) tween(140) else snap(), label = "Done swipe")
    val gesture = Modifier.pointerInput(done, settings.left, settings.right, rtl) {
        if (done == null || settings.left != Swipe.Archive && settings.right != Swipe.Archive) return@pointerInput
        awaitEachGesture {
            // A child may handle the down as a tap. Leave it, vertical drags and long-press selection alone.
            val down = awaitFirstDown(requireUnconsumed = false)
            val edge = 24.dp.roundToPx()
            if (down.type != PointerType.Touch || down.position.x < maxOf(edge, edges.getLeft(this, direction)) ||
                down.position.x >= size.width - maxOf(edge, edges.getRight(this, direction))) return@awaitEachGesture
            val threshold = (size.width * 0.30f).coerceIn(88.dp.toPx(), 144.dp.toPx())
            val arcLimit = 24.dp.toPx()
            var minHorizontalRatio = 1.5f
            var sign = 0
            try {
                while (true) {
                    val change = awaitPointerEvent().changes.singleOrNull() ?: break
                    if (change.id != down.id || change.isConsumed) break
                    val delta = change.position - down.position
                    if (sign == 0) {
                        if (!change.pressed || change.uptimeMillis - down.uptimeMillis >= viewConfiguration.longPressTimeoutMillis) break
                        if (delta.getDistance() < viewConfiguration.touchSlop) continue
                        sign = if (delta.x > 0) 1 else -1
                        val toEnd = (sign > 0) != rtl
                        if ((if (toEnd) settings.right else settings.left) != Swipe.Archive) break
                    }
                    val distance = delta.x * sign
                    val drift = abs(delta.y)
                    // Allow a small initial arc. Retreating never restores that allowance.
                    if (distance > arcLimit) minHorizontalRatio = 2f
                    if (distance <= minHorizontalRatio * drift || drift >= threshold * 0.5f) break
                    change.consume()
                    if (!change.pressed) {
                        // A fast flick alone never files mail. Recheck the mapping and visit at release.
                        if (distance >= threshold && vm.settings.left == settings.left && vm.settings.right == settings.right) done()
                        break
                    }
                    if (distance >= threshold && abs(drag) < threshold)
                        haptics.performHapticFeedback(HapticFeedbackType.GestureThresholdActivate)
                    drag = sign * distance
                }
            } finally {
                drag = 0f
            }
        }
    }
    Box(Modifier.fillMaxSize().padding(padding).clipToBounds().then(gesture)) {
        if (offset != 0f) {
            val start = (offset > 0) != rtl
            HStack(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.surfaceContainerHighest).padding(horizontal = 16.dp),
                horizontalArrangement = Arrangement.spacedBy(12.dp, if (start) Alignment.Start else Alignment.End),
                verticalAlignment = Alignment.CenterVertically) {
                if (LocalDensity.current.fontScale < 1.3f) Icon(Icons.Outlined.Check, null)
                Text("Done", style = MaterialTheme.typography.labelLarge)
            }
        }
        LazyColumn(Modifier.fillMaxSize().graphicsLayer { translationX = offset }
            .background(MaterialTheme.colorScheme.background).semantics {
                if (done != null) customActions = listOf(CustomAccessibilityAction("Done", done))
            }, list, PaddingValues(bottom = 24.dp), content = content)
    }
}

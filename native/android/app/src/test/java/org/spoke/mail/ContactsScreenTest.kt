package org.spoke.mail

import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.InputMode
import androidx.compose.ui.input.InputModeManager
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalInputModeManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ActivityScenario
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-mdpi")
@OptIn(ExperimentalTestApi::class)
class ContactsScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private lateinit var activity: ActivityScenario<MainActivity>
    private lateinit var inputMode: InputModeManager
    private val opened = mutableListOf<String>()
    private val subject = "Print proof timing and delivery arrangements for the revised edition with the full list of paper and ink changes"
    private val first get() = rule.onNode(hasContentDescription("$subject, ", substring = true) and hasClickAction())
    private val second get() = rule.onNode(hasContentDescription("No subject, ", substring = true) and hasClickAction())

    private fun start(fontScale: Float = 1f, width: Int = 320) {
        activity = ActivityScenario.launch(MainActivity::class.java)
        activity.onActivity {
            it.setContent {
                SpokeTheme {
                    inputMode = LocalInputModeManager.current
                    val density = LocalDensity.current.density
                    CompositionLocalProvider(LocalDensity provides Density(density, fontScale)) {
                        val clock = rememberClock()
                        Column(Modifier.width(width.dp).verticalScroll(rememberScrollState())) {
                            ContactRow(ContactMessage("older", subject, 1700000000, true), "Personal", clock, NOW) {
                                opened += "older"
                            }
                            ContactRow(ContactMessage("oldest", " ", 1699000000, false), "Personal", clock, NOW) {
                                opened += "oldest"
                            }
                        }
                    }
                }
            }
        }
        rule.waitForIdle()
    }

    @After fun stop() { if (::activity.isInitialized) activity.close() }

    @Test fun historyRowsKeepOneNamedActionAndActivateWithEnterAndSpace() {
        start()
        first.assert(hasStateDescription("Unread"))
            .assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button))
            .assert(SemanticsMatcher.keyNotDefined(SemanticsProperties.Text))
        assertEquals("Open conversation in Personal", first.fetchSemanticsNode().config[SemanticsActions.OnClick].label)
        rule.runOnIdle { inputMode.requestInputMode(InputMode.Keyboard) }
        first.performSemanticsAction(SemanticsActions.RequestFocus) { it() }
        first.assertIsFocused().performKeyInput { pressKey(Key.Enter) }
        rule.runOnIdle { assertEquals(listOf("older"), opened) }
        first.performKeyInput { pressKey(Key.Tab) }
        second.assertIsFocused().performKeyInput { pressKey(Key.Spacebar) }
        rule.runOnIdle { assertEquals(listOf("older", "oldest"), opened) }
        second.performKeyInput { keyDown(Key.ShiftLeft); pressKey(Key.Tab); keyUp(Key.ShiftLeft) }
        first.assertIsFocused()
    }

    @Test fun hoveringDoesNotOpenHistoryAndMouseClickOpensOnce() {
        start()
        first.performMouseInput { enter(center) }
        rule.runOnIdle { assertEquals(emptyList<String>(), opened) }
        first.performMouseInput { exit() }
        rule.runOnIdle { assertEquals(emptyList<String>(), opened) }
        first.performMouseInput { enter(center); click() }
        rule.runOnIdle { assertEquals(listOf("older"), opened) }
    }

    @Test fun largeTextLetsLongSubjectsGrowWithoutLosingTheHistoryTarget() {
        start(fontScale = 2f, width = 232)
        first.assertIsDisplayed().assertHeightIsAtLeast(160.dp).assertWidthIsEqualTo(232.dp)
        first.performClick()
        second.performScrollTo().assertIsDisplayed().assertHeightIsAtLeast(48.dp).performClick()
        rule.runOnIdle { assertEquals(listOf("older", "oldest"), opened) }
    }
}

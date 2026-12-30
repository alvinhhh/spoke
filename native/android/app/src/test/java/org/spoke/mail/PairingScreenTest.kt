package org.spoke.mail

import android.Manifest
import android.app.Activity
import android.app.Application
import android.os.Bundle
import android.os.Parcel
import android.provider.Settings as SystemSettings
import android.view.WindowManager
import androidx.activity.compose.LocalActivityResultRegistryOwner
import androidx.activity.compose.setContent
import androidx.activity.result.ActivityResultRegistry
import androidx.activity.result.ActivityResultRegistryOwner
import androidx.activity.result.contract.ActivityResultContract
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.core.app.ActivityOptionsCompat
import androidx.lifecycle.Lifecycle
import androidx.test.core.app.ActivityScenario
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLooper

private const val MAC = "\u2068Studio Mac\u2069 (f60718)"
private const val REPLY = "We’d like to go ahead with the USD 700 run."

/** The pairing screens by themselves, with a pretend camera and computer, so these tests do not depend on where the app puts them. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class PairingScreenTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private lateinit var activity: ActivityScenario<MainActivity>
    private lateinit var pairing: FakePairing
    private lateinit var setup: PairingSetup
    private lateinit var editor: Editor
    private lateinit var writer: PairingWriter
    private val used = mutableListOf<String>()
    private var closed = false
    /** Hands over what the camera reads, while its picture is on screen. */
    private var camera: ((String) -> Unit)? = null

    private fun start(before: FakePairing.() -> Unit) {
        host.fake.install()
        pairing = FakePairing(host.fake).apply(before)
        activity = ActivityScenario.launch(MainActivity::class.java)
    }
    /** Puts [content] in a real window in place of the app. */
    private fun show(content: @Composable () -> Unit) {
        activity.onActivity { it.setContent { SpokeTheme { Surface { content() } } } }
        rule.waitForIdle()
    }
    private fun page() = show {
        PairingPage(setup, remember { SnackbarHostState() }, scanner = { space, found ->
            Box(space)
            DisposableEffect(found) { camera = found; onDispose { camera = null } }
        }) { closed = true }
    }
    private fun settings(before: FakePairing.() -> Unit = { pair() }) {
        start(before)
        setup = PairingSetup(host, pairing.client, host.scope, sample = true) { host.fake.accounts }
        page()
    }
    private fun composer(before: FakePairing.() -> Unit) {
        start(before)
        val draft = runBlocking { host.engine.compose("work", Mode.reply, "quote") }
        editor = Editor(host, host.engine, host.scope, host.fake.accounts.first { it.id == "work" }, draft) {}
        writer = PairingWriter(host, host.scope, pairing.client, editor, { true }, { host.engine.thread(it) }) { used += it }
        writerPage()
    }
    private fun writerPage() = show {
            var open by remember { mutableStateOf(true) }
            val stop = { writer.cancel(); open = false; closed = true }
            if (open) {
                PairingBar(writer, stop)
                PairingComposer(editor, writer, rememberClock(), NOW, stop)
            }
    }
    @After fun stop() { if (::activity.isInitialized) activity.close() }

    /** What happens away from the screen, such as on the computer. */
    private fun meanwhile(action: () -> Unit) { activity.onActivity { action() }; rule.waitForIdle() }
    private fun back() { activity.onActivity { it.onBackPressedDispatcher.onBackPressed() }; rule.waitForIdle() }
    private fun button(text: String) = rule.onNode(hasText(text) and hasClickAction())
    private fun tap(text: String) { button(text).performClick(); rule.waitForIdle() }
    /** Like [tap], for what can be further down. */
    private fun reach(text: String) { button(text).performScrollTo().performClick(); rule.waitForIdle() }
    private fun switch(text: String) = rule.onNode(hasText(text) and isToggleable())
    /** Also finds a text that can only be read. */
    private fun field(label: String) = rule.onNode(hasText(label) and SemanticsMatcher.keyIsDefined(SemanticsProperties.EditableText))
    private fun shown(text: String) = rule.onNodeWithText(text, substring = true).assertIsDisplayed()
    private fun found(text: String) = rule.onNodeWithText(text, substring = true).performScrollTo().assertIsDisplayed()
    private fun gone(text: String) = rule.onNodeWithText(text, substring = true).assertDoesNotExist()
    /** Read out digit by digit. */
    private val code get() = rule.onNodeWithContentDescription("4 8 2 9 1 5")
    private fun scan() { meanwhile { checkNotNull(camera).invoke(INVITATION) } }
    private fun secure(): Boolean {
        var flags = 0
        activity.onActivity { flags = it.window.attributes.flags }
        return (flags and WindowManager.LayoutParams.FLAG_SECURE) != 0
    }
    /** Everything Android would keep of this window. */
    private fun rotateAndCheckState(vararg secrets: String) {
        // Calling onSaveInstanceState in isolation moves the Activity to CREATED,
        // which is a background transition. Capture a real recreation instead.
        lateinit var bytes: ByteArray
        val app = RuntimeEnvironment.getApplication()
        val observer = object : Application.ActivityLifecycleCallbacks {
            override fun onActivitySaveInstanceState(activity: Activity, state: Bundle) {
                if (activity !is MainActivity) return
                val parcel = Parcel.obtain()
                try { parcel.writeBundle(state); bytes = parcel.marshall() } finally { parcel.recycle() }
            }
            override fun onActivityCreated(activity: Activity, state: Bundle?) {}
            override fun onActivityStarted(activity: Activity) {}
            override fun onActivityResumed(activity: Activity) {}
            override fun onActivityPaused(activity: Activity) {}
            override fun onActivityStopped(activity: Activity) {}
            override fun onActivityDestroyed(activity: Activity) {}
        }
        app.registerActivityLifecycleCallbacks(observer)
        try { activity.recreate() } finally { app.unregisterActivityLifecycleCallbacks(observer) }
        assertTrue(bytes.isNotEmpty())
        // Parcels align text to two bytes, so look at the other half as well.
        val texts = listOf(bytes.toString(Charsets.UTF_8), bytes.toString(Charsets.UTF_16LE), bytes.drop(1).toByteArray().toString(Charsets.UTF_16LE))
        for (secret in secrets) assertTrue("$secret was saved", texts.none { secret in it })
    }

    // Settings

    @Test fun pairingGoesOneStepAtATime() {
        settings {}
        shown("You see and approve what the computer gets each time.")
        tap("Turn on pairing")
        gone("Turn on pairing")
        assertFalse(secure())
        tap("Scan code")
        shown("Looking for a code…")
        assertTrue(secure())

        scan()
        assertNull(camera)
        shown("Pair with “\u2068Studio Mac\u2069”?")
        code.assertIsDisplayed()
        assertTrue(secure())
        assertTrue(pairing.asked("approveDesktop").isEmpty())
        tap("Pair")
        shown("Waiting for your computer…")
        code.assertIsDisplayed()

        meanwhile { pairing.typeCode() }
        shown(MAC)
        shown("Connected")
        code.assertDoesNotExist()
        assertFalse(secure())
        // Pairing alone allows no mailbox to use the computer.
        switch("alex@northwind.example").assertIsOff()
        switch("alex@harbor.example").assertIsOff()
    }

    @Test fun replacementNamesTheMacThatGoes() {
        settings { pair(TRAVEL); permitted += "work" }
        reach("Pair another computer")
        scan()
        found("This replaces \u2068Travel Mac\u2069 (5a6978)")
        found("Choose mailboxes again after pairing.")
        assertEquals(TRAVEL, pairing.device)
        tap("Replace and pair")
        meanwhile { pairing.typeCode() }
        found(MAC)
    }

    @Test fun mailboxesAndRemovalAreEasyToFindAndAskFirst() {
        settings()
        switch("alex@northwind.example").performScrollTo().performClick()
        switch("alex@northwind.example").assertIsOn()
        switch("alex@harbor.example").assertIsOff()
        assertEquals(setOf("work"), pairing.permitted)

        reach("Remove this computer")
        shown("This ends open requests and turns off all mailboxes")
        assertTrue(pairing.asked("remove").isEmpty())
        tap("Remove")
        assertNull(pairing.stored)
        gone(MAC)

        reach("Turn off pairing")
        shown("This removes the paired computer and this phone’s pairing key")
        assertTrue(pairing.enabled)
        tap("Turn off")
        assertFalse(pairing.enabled)
        assertTrue(pairing.permitted.isEmpty())
        button("Turn on pairing").assertIsDisplayed()
    }

    @Test fun ineligibleProfileCanDisconnectWithoutStartingAnotherPairing() {
        start { pair() }
        val gmail = host.fake.accounts.first().copy(provider = Provider.gmail, sample = false)
        setup = PairingSetup(host, pairing.client, host.scope, sample = false) { listOf(gmail) }
        page()
        gone("Pair another computer")
        switch(gmail.email).assertDoesNotExist()
        assertTrue(pairing.asked("permission").isEmpty())
        reach("Remove this computer")
        tap("Remove")
        gone("Scan code")
        reach("Turn off pairing")
        tap("Turn off")
        gone("Turn on pairing")
        assertFalse(pairing.enabled)
    }

    @Test fun backStopsPairingBeforeItLeavesThePage() {
        settings { enabled = true }
        tap("Scan code"); back()
        button("Scan code").assertIsDisplayed()
        tap("Scan code"); scan(); back()
        assertTrue(pairing.prompts.isEmpty())
        assertFalse(closed)
        back()
        assertTrue(closed)
    }

    @Test fun codeSurvivesRotationButIsNeverSaved() {
        settings { enabled = true }
        tap("Scan code"); scan()
        rotateAndCheckState(PAIRING_CODE, "482 915", "Studio Mac", INVITATION, checkNotNull(setup.prompt).promptId)
        page()
        code.assertIsDisplayed()
        assertTrue(secure())
        assertTrue(pairing.asked("pause").isEmpty())
    }

    @Test fun codeIsGoneOnceSpokeIsLeft() {
        settings { enabled = true }
        tap("Scan code"); scan()
        activity.moveToState(Lifecycle.State.CREATED); ShadowLooper.idleMainLooper()
        assertFalse(pairing.session)
        assertNull(setup.prompt)
        activity.moveToState(Lifecycle.State.RESUMED); rule.waitForIdle()
        code.assertDoesNotExist()
        shown("Pairing stopped when you left Spoke.")
    }

    @Test fun refusedCameraLeadsToAndroidsSettings() {
        start {}
        var asked = 0
        val answers = object : ActivityResultRegistryOwner {
            override val activityResultRegistry: ActivityResultRegistry = object : ActivityResultRegistry() {
                override fun <I, O> onLaunch(requestCode: Int, contract: ActivityResultContract<I, O>, input: I, options: ActivityOptionsCompat?) {
                    assertEquals(Manifest.permission.CAMERA, input)
                    asked++
                    dispatchResult(requestCode, false)
                }
            }
        }
        show { CompositionLocalProvider(LocalActivityResultRegistryOwner provides answers) { PairingScanner(Modifier.fillMaxSize()) { fail() } } }
        assertEquals(1, asked)
        shown("Spoke needs the camera to read the code. It takes no photos.")
        tap("Open app settings")
        activity.onActivity {
            assertEquals(SystemSettings.ACTION_APPLICATION_DETAILS_SETTINGS, checkNotNull(shadowOf(it).nextStartedActivity).action)
        }
        assertEquals(1, asked)
    }

    // Writing

    @Test fun requestIsAllowedReadAndCheckedBeforeTheDraftChanges() {
        composer { pair() }
        shown("Spoke doesn’t include the draft, subject or attachments in the request.")
        gone("Preview request")
        tap("Allow for this mailbox")
        assertEquals(setOf("work"), pairing.permitted)
        field("What should the reply say?").performTextInput("Accept the quote.")
        reach("Preview request")

        found("To $MAC")
        found("Accept the quote.")
        found("The new quote is USD 650")
        assertTrue(pairing.asked("approveRequest").isEmpty())
        reach("Approve request")
        shown("Approve the request on your computer")
        gone("Review request")

        meanwhile { pairing.write(REPLY) }
        field("Suggested message").assertTextContains(REPLY)
        found("Check amount — USD 700")
        found("Based on")
        assertTrue(used.isEmpty())
        reach("Use this text")
        assertEquals(listOf(BodyParts(editor.draft.body).with(REPLY)), used)
    }

    @Test fun waitingCanBeStoppedFromTheComposer() {
        composer { pair(); permitted += "work" }
        reach("Preview request"); reach("Approve request")
        tap("Stop")
        assertTrue(closed)
        assertEquals(listOf("sendRequest"), pairing.abandoned)
        assertFalse(pairing.session)
    }

    @Test fun changedSuggestionIsNotLostByAccident() {
        composer { pair(); permitted += "work" }
        reach("Preview request"); reach("Approve request")
        meanwhile { pairing.write(REPLY) }
        gone("Warnings apply to the original suggestion.")
        field("Suggested message").performTextReplacement("Please go ahead.")
        found("Warnings apply to the original suggestion.")
        found("Check amount — USD 700")
        reach("Dismiss")
        shown("Discard your changes?")
        tap("Keep")
        assertFalse(closed)

        // The draft changes in another place. The text can still be read, but not used.
        meanwhile { editor.edit { copy(body = "Hello") }; writer.changed() }
        found("The draft or conversation changed.")
        field("Suggested message").assertTextContains("Please go ahead.")
        gone("Use this text")
        reach("New request"); tap("Discard")
        field("What should the reply say?").assertIsDisplayed()
        assertTrue(used.isEmpty())
    }

    @Test fun requestIsNeverSaved() {
        composer { pair(); permitted += "work" }
        field("What should the reply say?").performTextInput("Accept the quote.")
        reach("Preview request")
        rotateAndCheckState("Accept the quote.", "USD 650", "Studio Mac", checkNotNull(writer.request).requestId)
        writerPage()
        reach("Approve request")
        meanwhile { pairing.write(REPLY) }
        rotateAndCheckState("Accept the quote.", REPLY, checkNotNull(writer.proposal).proposalId)
    }
}

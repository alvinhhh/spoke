package org.spoke.mail

import android.net.Uri
import androidx.activity.compose.setContent
import androidx.compose.material3.Surface
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createEmptyComposeRule
import androidx.test.core.app.ActivityScenario
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.serialization.json.*
import org.junit.After
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = TestApp::class, qualifiers = "w411dp-h891dp-420dpi")
class DeviceModelSettingsTest {
    @get:Rule val rule = createEmptyComposeRule()
    private val host get() = (RuntimeEnvironment.getApplication() as TestApp).host
    private lateinit var activity: ActivityScenario<MainActivity>
    private lateinit var access: DevicePermissions
    private lateinit var transfer: WriterInstallation
    private val runtime = object : DeviceRuntime {
        override val modelVersion = MutableStateFlow(0L)
        var installed: WriterModel? = null
        val finish = CompletableDeferred<Unit>()
        var requests = 0
        var stopped = false
        override suspend fun current() = installed
        override suspend fun download(progress: (Long) -> Unit): WriterModel {
            requests++
            try {
                progress(21L shl 20)
                finish.await()
                installed = ExampleModelDownload.model
                modelVersion.value++
                return checkNotNull(installed)
            } finally { stopped = true }
        }
        override suspend fun install(uri: Uri): WriterModel = error("Unexpected import")
        override suspend fun remove(model: WriterModel): Unit = error("Unexpected removal")
        override suspend fun write(model: WriterModel, request: DeviceRequest): String = error("Unexpected request")
    }

    private fun mount() {
        activity.onActivity { window ->
            window.setContent {
                SpokeTheme {
                    Surface { DeviceModelSettings(access, host.fake.accounts.toList(), transfer) }
                }
            }
        }
        rule.waitForIdle()
    }
    private fun tap(text: String) {
        rule.onNode(hasClickAction() and hasText(text)).performClick()
        rule.waitForIdle()
    }
    private fun start() {
        host.fake.install()
        host.fake.answers["deviceModel"] = buildJsonObject { put("enabled", false) }
        access = DevicePermissions(host.engine, runtime)
        transfer = WriterInstallation(host.scope)
        activity = ActivityScenario.launch(MainActivity::class.java)
        mount()
        tap("On-device model")
        tap("Download Qwen3 0.6B · 331 MiB")
        rule.onNodeWithText("Hugging Face", substring = true).assertIsDisplayed()
        assertEquals(0, runtime.requests)
    }
    private fun verifyNoGrant() {
        val calls = host.fake.operations("deviceModel")
        assertTrue(calls.isNotEmpty())
        assertTrue(calls.all { it["action"] == JsonPrimitive("status") })
    }
    @After fun close() {
        if (::transfer.isInitialized) rule.runOnIdle { transfer.cancel() }
        if (::activity.isInitialized) activity.close()
    }

    @Test fun decliningDoesNotDownloadOrEnableAMailbox() {
        start()
        tap("Cancel")
        assertEquals(0, runtime.requests)
        rule.onNodeWithText("Choose model file").assertIsDisplayed()
        verifyNoGrant()
    }

    @Test fun rotationKeepsTheTransferAndCancelStopsIt() {
        start()
        tap("Download")
        rule.onNodeWithText("21 of 331 MiB").assertIsDisplayed()
        activity.recreate()
        mount()
        rule.onNodeWithText("21 of 331 MiB").assertIsDisplayed()
        assertEquals(1, runtime.requests)
        assertFalse(runtime.stopped)
        tap("Cancel")
        assertTrue(runtime.stopped)
        assertFalse(transfer.active)
        assertNull(runtime.installed)
        verifyNoGrant()
    }

    @Test fun approvingDownloadGrantsNoMailboxAccess() {
        start()
        tap("Download")
        rule.runOnIdle { runtime.finish.complete(Unit) }
        rule.onNodeWithText("Remove model").assertIsDisplayed()
        rule.onNodeWithText("Download Qwen3 0.6B · 331 MiB").assertDoesNotExist()
        assertEquals(1, runtime.requests)
        assertEquals(ExampleModelDownload.model, runtime.installed)
        verifyNoGrant()
    }
}

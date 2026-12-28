package org.spoke.mail

import android.content.Context
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(application = Spoke::class)
class StoreUpgradeTest {
    @Test fun legacySelectionCannotOpenAStoreOrSurviveASave() = runBlocking {
        val app = RuntimeEnvironment.getApplication() as Spoke
        val prefs = app.getSharedPreferences("settings", Context.MODE_PRIVATE)
        prefs.edit().putBoolean("sample", true).putString("inboxPreview", "Two").putString("left", "Star").commit()
        val restored = app.settings()
        assertEquals(Settings(preview = InboxPreview.Two, left = Swipe.Star), restored)
        assertFalse(app.catchUp(sample = true))
        assertEquals("wrongAccount", runCatching { app.engine(true) }.exceptionOrNull()?.code)
        app.save(restored.copy(sample = true))
        assertFalse(prefs.contains("sample"))
        assertEquals(restored, app.settings())
    }
}

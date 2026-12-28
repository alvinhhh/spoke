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
    @Test fun openingMarksReadByDefaultAndTheOptOutSurvivesOtherChanges() = runBlocking {
        val app = RuntimeEnvironment.getApplication() as Spoke
        assertTrue(app.settings().markReadOnOpen)
        app.save(app.settings().copy(markReadOnOpen = false))
        assertFalse(app.settings().markReadOnOpen)
        app.save(app.settings().copy(preview = InboxPreview.Two))
        assertFalse(app.settings().markReadOnOpen)
    }

    @Test fun undoSendRestoresOnlySupportedIntegerDurations() = runBlocking {
        val app = RuntimeEnvironment.getApplication() as Spoke
        val prefs = app.getSharedPreferences("settings", Context.MODE_PRIVATE)
        assertEquals(UndoSend.Ten, app.settings().undoSend)
        prefs.edit().putInt("undoSeconds", 15).commit()
        assertEquals(UndoSend.Ten, app.settings().undoSend)
        prefs.edit().putString("undoSeconds", "30").commit()
        assertEquals(UndoSend.Ten, app.settings().undoSend)
        for (duration in UndoSend.entries) {
            val settings = Settings(preview = InboxPreview.Two, left = Swipe.Star, undoSend = duration)
            app.save(settings)
            assertEquals(duration.seconds, prefs.getInt("undoSeconds", 0))
            assertEquals(settings, app.settings())
        }
    }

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

package org.spoke.mail

import android.app.Application
import android.view.View
import com.microsoft.identity.common.internal.ui.DualScreenActivity
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** The build leaves out a stub without a license that Microsoft's sign-in screens call on Surface Duo. */
@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class)
class MicrosoftTest {
    @Test fun signInScreensOpenWithoutTheStub() {
        assertThrows(ClassNotFoundException::class.java) { Class.forName("com.microsoft.device.display.DisplayMask") }
        val device = shadowOf(RuntimeEnvironment.getApplication().packageManager)
        for (duo in listOf(false, true)) {
            device.setSystemFeature("com.microsoft.device.display.displaymask", duo)
            Robolectric.buildActivity(DualScreenActivity::class.java).setup().use {
                val screen = it.get()
                screen.setContentView(android.R.layout.simple_list_item_1)
                assertNotNull(screen.findViewById<View>(android.R.id.text1))
                assertFalse(screen.isAppSpanned(screen))
            }
        }
    }
}

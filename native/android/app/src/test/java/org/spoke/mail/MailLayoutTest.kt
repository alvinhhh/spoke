package org.spoke.mail

import androidx.compose.ui.unit.dp
import org.junit.Assert.*
import org.junit.Test

class MailLayoutTest {
    @Test fun docksSidebarsOnlyAfterReservingTheListAndReader() {
        assertEquals(MailLayout(), mailLayout(839.dp))
        assertEquals(MailLayout(list = 360.dp), mailLayout(840.dp))
        assertNull(mailLayout(900.dp).navigation)
        assertEquals(68.dp, mailLayout(960.dp).navigation)
        assertTrue(mailLayout(1080.dp).navigation!! >= 168.dp)
        assertNull(mailLayout(1183.dp).contact)
        assertEquals(68.dp, mailLayout(1184.dp).navigation)
        assertEquals(268.dp, mailLayout(1184.dp).contact)
        assertTrue(mailLayout(1280.dp).navigation!! >= 168.dp)
        assertEquals(268.dp, mailLayout(1280.dp).contact)
        assertEquals(MailLayout(412.dp, 216.dp, 268.dp), mailLayout(1600.dp))
    }

    @Test fun everySplitWidthLeavesRoomForMail() {
        for (width in 840..1800) {
            val layout = mailLayout(width.dp)
            val list = requireNotNull(layout.list)
            val navigation = layout.navigation?.plus(1.dp) ?: 0.dp
            val contact = layout.contact?.plus(1.dp) ?: 0.dp
            assertTrue("list at $width", list in 360.dp..412.dp)
            assertTrue("reader at $width", width.dp - list - 1.dp - navigation - contact >= 479.dp)
        }
    }
}

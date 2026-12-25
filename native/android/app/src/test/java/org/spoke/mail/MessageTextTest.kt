package org.spoke.mail

import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import org.junit.Assert.*
import org.junit.Test

class MessageTextTest {
    private val text = "📌 Plan [link](file:///private) <script>"

    @Test fun unicodeOffsetsAndCombinationsRenderWithoutActivatingLinks() {
        val body = formattedBody(text, listOf(BodyRun(0, 2, 16), BodyRun(3, 4, 7)))
        assertEquals(text, body.text)
        assertTrue(body.getStringAnnotations(0, text.length).isEmpty())
        assertEquals(2, body.spanStyles.size)
        val plan = body.spanStyles.last()
        assertEquals("Plan", text.substring(plan.start, plan.end))
        assertEquals(FontStyle.Italic, plan.item.fontStyle)
        assertEquals(FontFamily.Monospace, plan.item.fontFamily)
        assertEquals(FontWeight.SemiBold, plan.item.fontWeight)
    }

    @Test fun malformedRunsLeaveAllTextReadable() {
        for (bad in listOf(
            BodyRun(1, 2, 1), BodyRun(0, 1, 1), BodyRun(Int.MAX_VALUE, 1, 1),
            BodyRun(2, Int.MAX_VALUE, 1), BodyRun(0, -1, 1), BodyRun(0, 3, 32)
        )) {
            val body = formattedBody(text, listOf(bad))
            assertEquals(text, body.text)
            assertTrue(body.spanStyles.isEmpty())
        }
        assertTrue(formattedBody(text, listOf(BodyRun(2, 3, 2), BodyRun(4, 3, 2))).spanStyles.isEmpty())
        val long = "a".repeat(1025)
        assertTrue(formattedBody(long, long.indices.map { BodyRun(it, 1, 1) }).spanStyles.isEmpty())
    }
}

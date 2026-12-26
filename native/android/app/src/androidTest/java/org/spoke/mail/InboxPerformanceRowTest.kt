package org.spoke.mail

import java.time.ZoneOffset
import java.util.Locale
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class InboxPerformanceRowTest {
    private val clock = Clock(ZoneOffset.UTC, Locale.US, true) { "HH:mm" }
    private val row = Row(
        "work", "trip", "Maya", "Summer plans", "See you there", 7200, false, false, 2, false,
        "personal", "", "inbox", searchMatch = SearchMatch("first", 3600, "inbox", true, "subject", "Rail tickets"),
    )

    private fun found(terms: String, vararg texts: String) = row.matchesVisibleRow(texts.toList(), terms, 7200) { clock }

    @Test fun requiresTheExactVisibleExcerptForTheActiveQuery() {
        val excerpt = "Earlier 01:00 · Subject · Rail tickets"
        assertTrue(found("rail", "Maya", "Summer plans", excerpt))
        assertFalse(found("rail", "Maya", "Summer plans", row.preview))
        assertFalse(found("rail", "Maya", "Summer plans", "Rail tickets"))
        assertFalse(found("rail", "Maya", "Summer plans", "Earlier 02:00 · Subject · Rail tickets"))
        assertFalse(found("rail", "Maya", "Another thread", excerpt))
        assertFalse(found("rail", "Alex", "Summer plans", excerpt))
        assertTrue(found("", "Maya", "Summer plans", row.preview))
        assertFalse(found("", "Maya", "Summer plans", excerpt))
    }
}

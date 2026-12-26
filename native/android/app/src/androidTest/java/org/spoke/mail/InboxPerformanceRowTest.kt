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
        val latest = "Latest 02:00"
        val earlier = "Earlier match · 01:00"
        val excerpt = "Subject · Rail tickets"
        val parts = listOf("Maya", "Summer plans", latest, row.preview, earlier, excerpt)
        assertTrue(found("rail", *parts.toTypedArray()))
        for (part in parts) {
            assertFalse("Missing $part", found("rail", *(parts - part).toTypedArray()))
        }
        assertFalse(found("rail", "Maya", "Summer plans", "Latest 01:00", row.preview, earlier, excerpt))
        assertFalse(found("rail", "Maya", "Summer plans", latest, row.preview, "Earlier match · 02:00", excerpt))
        assertTrue(found("", "Maya", "Summer plans", row.preview))
        assertFalse(found("", "Maya", "Summer plans", excerpt))
    }

    @Test fun aQuoteOrDraftCannotStandInForTheNewPrice() {
        for ((match, shown) in listOf(
            SearchMatch("last", 7200, "inbox", false, "body", "USD 800", quoted = true) to "Quoted text · USD 800",
            SearchMatch("draft", 8000, "drafts", false, "body", "USD 800") to "Draft · USD 800",
        )) {
            val quote = row.copy(preview = "USD 650", searchMatch = match)
            val parts = listOf(row.sender, row.subject, "Latest 02:00", quote.preview, shown)
            assertTrue(quote.matchesVisibleRow(parts, "800", 7200) { clock })
            assertFalse(quote.matchesVisibleRow(parts - quote.preview, "800", 7200) { clock })
            assertFalse(quote.matchesVisibleRow(parts - shown + "USD 800", "800", 7200) { clock })
        }
    }
}

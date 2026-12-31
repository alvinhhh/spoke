package org.spoke.mail

import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class DraftCcLabelTest {
    private val row = DraftRow("one", "work", NOW, "Proofs", "Pat", false, hasCc = true, revision = 7)

    @Test fun listLabelsNeverUsePickerAddresses() {
        val both = row.copy(hasBcc = true, preview = "First idea", ccPreview = "copy@example.org",
            bccPreview = "hidden@example.org")
        assertEquals("+ Cc", row.copies)
        assertEquals("To Pat, Includes Cc, Proofs, Tuesday", row.spokenLabel(null, "Tuesday"))
        assertEquals("+ Cc + Bcc", both.copies)
        assertEquals("From Work, To Pat, Includes Cc and Bcc, Proofs, First idea, Tuesday", both.spokenLabel("Work", "Tuesday"))
        assertEquals("Cc and Bcc only, Proofs, First idea, Tuesday", both.copy(to = "").spokenLabel(null, "Tuesday"))
    }

    @Test fun onlyTheExplicitReadRequestsCcAndItNamesTheExactVersion() = runBlocking {
        val fake = FakeEngine()
        val engine = Engine(fake, 1)
        val copy = "📎".repeat(500)
        fake.drafts[row.id] = Draft(row.id, row.accountId, cc = copy + "more", bcc = "hidden@example.org",
            body = "First idea", revision = 7)
        val summary = engine.draftRows().single()
        assertNull(summary.preview)
        val visible = engine.draftRows(includePreview = true).single()
        assertEquals("First idea", visible.preview)
        assertNull(visible.ccPreview)
        assertNull(visible.bccPreview)
        assertTrue(fake.operations("draftCc").isEmpty())
        assertEquals(copy + "…", engine.draftCc(visible))
        assertEquals(buildJsonObject {
            put("op", "draftCc"); put("accountId", "work"); put("draftId", "one"); put("expectedRevision", 7)
        }, fake.operations("draftCc").single())
        assertTrue(fake.operations("openDraft").isEmpty())
        engine.close()
    }

    @Test fun rejectsInvalidRowsAndMismatchedOrMalformedResults() = runBlocking {
        val fake = FakeEngine()
        val engine = Engine(fake, 1)
        for (bad in listOf(row.copy(hasCc = false), row.copy(id = ""), row.copy(accountId = " "),
            row.copy(revision = null), row.copy(revision = -1))) {
            assertEquals("conflict", runCatching { engine.draftCc(bad) }.exceptionOrNull()?.code)
        }
        assertTrue(fake.calls.isEmpty())
        fun result(account: String = "work", id: String = "one", revision: Long = 7, cc: String = "copy@example.org") =
            buildJsonObject {
                put("accountId", account); put("draftId", id); put("revision", revision); put("ccPreview", cc)
            }
        for ((bad, code) in listOf(result(account = "personal") to "wrongAccount", result(id = "two") to "wrongAccount",
            result(revision = 8) to "conflict", result(cc = " ") to "internal", result(cc = "x".repeat(501)) to "internal",
            result(cc = "x".repeat(501) + "…") to "internal")) {
            fake.answers["draftCc"] = bad
            assertEquals(code, runCatching { engine.draftCc(row) }.exceptionOrNull()?.code)
        }
        fake.answers["draftCc"] = result(cc = " One\n\u202etwo ")
        assertEquals("One two", engine.draftCc(row))
        engine.close()
    }
}

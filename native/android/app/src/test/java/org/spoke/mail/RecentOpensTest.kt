package org.spoke.mail

import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class RecentOpensTest {
    private val work = Account("work", Provider.imap, "alex@work.example", "Alex", emptyList(), "", true)
    private val home = work.copy(id = "home", email = "alex@home.example")
    private val accounts = listOf(work, home)
    private fun row(id: String = "work", event: String = "event", last: Long = NOW, thread: String? = null) =
        OpenActivityRow(id, event, "maya@example.org", 1, "Proof", NOW - 100, last, true, thread)
    private data class Request(val accountId: String?, val refresh: Boolean, val statusOnly: Boolean)

    @Test fun requestsUseExplicitNullAndTypedRefreshAndStatusFieldsOffTheCallingThread() = runBlocking {
        val fake = FakeEngine().install()
        fake.openActivity.enabled = { true }
        fake.openActivity.rows += row()
        val caller = Thread.currentThread()
        var worker: Thread? = null
        fake.openActivity.refresh = { worker = Thread.currentThread() }
        val engine = Engine(fake, 1)
        try {
            val all = engine.openActivity(null, refresh = true)
            assertEquals("Proof", all.rows.single().subject)
            assertNotSame(caller, worker)
            assertTrue(engine.openActivity("work", statusOnly = true).rows.isEmpty())
            assertEquals(listOf(
                Json.parseToJsonElement("""{"op":"openActivity","accountId":null,"refresh":true,"statusOnly":false}"""),
                Json.parseToJsonElement("""{"op":"openActivity","accountId":"work","refresh":false,"statusOnly":true}"""),
            ), fake.operations("openActivity"))
        } finally { engine.close() }
    }

    @Test fun optionalSourceUsesOnlyRecognizedCategoriesAndKeepsOlderLoads() = runTest {
        val host = testHost()
        val wire = Json.encodeToJsonElement(row()).jsonObject
        val expected = mapOf(
            "phone" to "Possibly a phone", "tablet" to "Possibly a tablet", "computer" to "Possibly a computer",
            "proxy" to "Possibly an image proxy", "scanner" to "Possibly a scanner", "agent" to "Possibly an AI agent",
        )
        for (value in expected.keys + listOf("unknown", "Example Client/9.0", null)) {
            val reply = JsonObject(wire + ("lastLoadSource" to JsonPrimitive(value)))
            host.fake.answers["openActivity"] = buildJsonObject {
                put("accountId", "work"); put("enabled", true); put("partial", false)
                putJsonArray("rows") { add(reply) }
            }
            val load = host.engine.openActivity("work").rows.single()
            assertEquals(expected[value], load.lastLoadSource?.note)
            assertEquals(row(), load.copy(lastLoadSource = null))
        }
        assertNull(Json.decodeFromJsonElement<OpenActivityRow>(wire).lastLoadSource)
        host.engine.close()
    }

    @Test fun mismatchedResponseScopesAndRowsAreRejected() = runTest {
        val host = testHost()
        for (answer in listOf(OpenActivity(null, true, false, emptyList()), OpenActivity("work", true, false, listOf(row("home"))))) {
            host.fake.answers["openActivity"] = Json.encodeToJsonElement(answer)
            assertEquals("wrongAccount", (runCatching { host.engine.openActivity("work") }.exceptionOrNull() as MailError).code)
        }
        host.engine.close()
    }

    @Test fun statusAndCacheAreLocalAndOnlyOpeningOrRefreshingRequestsTheService() = runTest {
        val calls = mutableListOf<Request>()
        val old = row(event = "old", last = NOW - 20)
        val newest = row(event = "new")
        val state = RecentOpens(backgroundScope) { id, refresh, status ->
            calls += Request(id, refresh, status)
            OpenActivity(id, true, refresh, if (status) emptyList() else listOf(old, newest, newest))
        }
        state.select(null, accounts)
        runCurrent()
        assertEquals(listOf(Request(null, false, true), Request(null, false, false)), calls)
        assertEquals(listOf(newest, old), state.rows)
        advanceTimeBy(300_000); runCurrent()
        assertEquals(2, calls.size)
        state.open(); runCurrent()
        assertEquals(Request(null, true, false), calls.last())
        assertTrue(state.partial)
        state.refresh(); runCurrent()
        assertEquals(2, calls.count { it.refresh })
        state.select("work", accounts)
        assertFalse(state.enabled); assertNull(state.rows)
        runCurrent()
        assertEquals(listOf(Request("work", false, true), Request("work", false, false)), calls.takeLast(2))
    }

    @Test fun openingDuringTheCachedReadShowsCacheBeforeTheServiceAnswers() = runTest {
        val cache = CompletableDeferred<Unit>()
        val service = CompletableDeferred<Unit>()
        val calls = mutableListOf<Request>()
        val cached = row(last = NOW - 10)
        val latest = row()
        val state = RecentOpens(backgroundScope) { id, refresh, status ->
            calls += Request(id, refresh, status)
            if (!status) { if (refresh) service.await() else cache.await() }
            OpenActivity(id, true, false, if (status) emptyList() else listOf(if (refresh) latest else cached))
        }
        state.select(null, accounts); runCurrent()
        assertTrue(state.enabled); assertNull(state.rows)
        state.open(); runCurrent()
        assertEquals(2, calls.size)
        cache.complete(Unit); runCurrent()
        assertEquals(listOf(cached), state.rows)
        assertTrue(state.refreshing)
        state.refresh(); runCurrent()
        assertEquals(3, calls.size)
        service.complete(Unit); runCurrent()
        assertEquals(listOf(latest), state.rows)
        assertFalse(state.loading)
    }

    @Test fun switchingScopesRetiresNoncooperativeRefreshesAndTheirErrors() = runTest {
        for (fail in listOf(false, true)) {
            val release = CompletableDeferred<Unit>()
            val state = RecentOpens(backgroundScope) { id, refresh, status ->
                if (refresh) {
                    withContext(NonCancellable) { release.await() }
                    if (fail) throw MailError("offline")
                }
                OpenActivity(id, true, false, if (status) emptyList() else listOf(row(id ?: "work")))
            }
            state.select("work", accounts); runCurrent()
            state.open(); runCurrent()
            state.select("home", accounts)
            assertNull(state.rows); assertFalse(state.enabled)
            runCurrent()
            assertEquals("home", state.rows?.single()?.accountId)
            release.complete(Unit); runCurrent()
            assertEquals("home", state.rows?.single()?.accountId)
            assertNull(state.problem)
            assertFalse(state.loading)
        }
    }

    @Test fun disconnectClearsImmediatelyAndAStaleRefreshCannotRestoreTheFeature() = runTest {
        val release = CompletableDeferred<Unit>()
        val calls = mutableListOf<Request>()
        var enabled = true
        val state = RecentOpens(backgroundScope) { id, refresh, status ->
            calls += Request(id, refresh, status)
            val before = enabled
            if (refresh) withContext(NonCancellable) { release.await() }
            OpenActivity(id, before, false, if (status || !before) emptyList() else listOf(row()))
        }
        state.select("work", accounts); runCurrent()
        state.open(); runCurrent()
        enabled = false
        state.settingsChanged("work")
        assertFalse(state.enabled); assertNull(state.rows)
        runCurrent()
        assertEquals(Request("work", false, true), calls.last())
        assertFalse(state.enabled); assertNull(state.rows)
        val count = calls.size
        state.open(); state.refresh(); runCurrent()
        assertEquals(count, calls.size)
        release.complete(Unit); runCurrent()
        assertFalse(state.enabled); assertNull(state.rows); assertNull(state.problem)
    }

    @Test fun aFailedRefreshKeepsOnlyTheCurrentScopesCachedRows() = runTest {
        val state = RecentOpens(backgroundScope) { id, refresh, status ->
            if (refresh) throw MailError("offline")
            OpenActivity(id, true, false, if (status) emptyList() else listOf(row()))
        }
        state.select("work", accounts); runCurrent()
        val cached = state.rows
        state.open(); runCurrent()
        assertEquals(cached, state.rows)
        assertEquals("offline", state.problem)
        assertFalse(state.loading)
        state.clear()
        assertNull(state.rows); assertNull(state.problem); assertFalse(state.enabled)
    }

    @Test fun allRejectsUnknownMailboxesAndMixedSampleStores() = runTest {
        for (foreign in listOf(row("missing"), row().copy(sample = false))) {
            val state = RecentOpens(backgroundScope) { id, _, status ->
                OpenActivity(id, true, false, if (status) emptyList() else listOf(foreign))
            }
            state.select(null, accounts); runCurrent()
            assertNull(state.rows)
            assertEquals("wrongAccount", state.problem)
        }
    }

    @Test fun groupLabelsNeverIncludeAnAddressAndOldResponsesMayOmitConversationLinks() {
        assertEquals("To maya@example.org", row().recipientLabel)
        assertEquals("To 3 recipients", row().copy(recipientCount = 3).recipientLabel)
        assertEquals("To 1 recipient", row().copy(recipient = null).recipientLabel)
        assertEquals("Sent message", row().copy(recipientCount = 0).recipientLabel)
        assertEquals("Sent message", row().copy(recipient = null, recipientCount = 0).recipientLabel)
        assertEquals("To 1 recipient", row().copy(recipient = " ").recipientLabel)
        assertTrue(runCatching { row().copy(recipientCount = -1) }.isFailure)
        val old = """{"accountId":"work","eventId":"e","recipient":null,"recipientCount":3,"subject":"Proof",
            "firstLoadAt":10,"lastLoadAt":20,"sample":true}"""
        assertNull(Json.decodeFromString<OpenActivityRow>(old).threadId)
    }
}

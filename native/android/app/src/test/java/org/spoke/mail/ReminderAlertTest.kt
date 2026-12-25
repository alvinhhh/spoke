package org.spoke.mail

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class ReminderAlertTest {
    private val id = "a".repeat(32)
    private val revision = "b".repeat(32)
    private val live = "spoke.follow-up.live.$id"
    private val sample = "spoke.follow-up.sample.$id"
    private val due = AlertMailbox("home", true, id, revision, true)
    private val off = AlertMailbox("home", false, null, null, false)

    private class Center : AlertCenter {
        var permission = AlertAccess.Ready
        var refuse = false
        val visible = mutableSetOf<String>()
        val posted = mutableListOf<String>()
        override fun access() = permission
        override fun active() = visible.toSet()
        override fun withdraw(tag: String) { visible -= tag }
        override fun post(tag: String): Boolean {
            if (refuse) throw SecurityException()
            posted += tag
            visible += tag
            return true
        }
    }

    private val center = Center()
    private var rows = listOf(due)
    private var listError = false
    private var ackError: String? = null
    private var listed = 0
    private val acknowledged = mutableListOf<JsonObject>()
    private val changed = mutableListOf<JsonObject>()
    private val scheduled = mutableListOf<Boolean>()
    private val mail = FakeEngine()
    private val bridge = object : Bridge by mail {
        override fun call(handle: Long, requestId: Long, json: String): String {
            val command = Json.parseToJsonElement(json).jsonObject
            if (command["op"] != JsonPrimitive("reminderAlerts")) return mail.call(handle, requestId, json)
            return buildJsonObject {
                put("ok", true)
                put("data", JsonNull)
                when (command.getValue("action").jsonPrimitive.content) {
                    "list" -> {
                        listed++
                        if (listError) { put("ok", false); put("error", "storage") }
                        else put("data", Json.encodeToJsonElement(AlertList(rows)))
                    }
                    "set" -> {
                        changed += command
                        assertEquals(JsonPrimitive("home"), command["accountId"])
                        rows = listOf(if (command.getValue("enabled").jsonPrimitive.boolean) due else off)
                    }
                    "acknowledge" -> {
                        acknowledged += command
                        val target = rows.single { JsonPrimitive(it.accountId) == command["accountId"] }
                        assertTrue(target.notify)
                        assertEquals(JsonPrimitive(target.id), command["id"])
                        assertEquals(JsonPrimitive(target.revision), command["revision"])
                        if (ackError != null) {
                            put("ok", false); put("error", ackError)
                            if (ackError == "conflict") rows = emptyList()
                        } else rows = rows.map { if (it == target) it.copy(notify = false) else it }
                    }
                    else -> error("Unexpected alert command")
                }
            }.toString()
        }
    }

    private fun TestScope.client(sample: Boolean = false): ReminderAlerts {
        val io = StandardTestDispatcher(testScheduler)
        return ReminderAlerts(Engine(bridge, 1, io), sample, center, backgroundScope, io) { scheduled += it }
    }

    @Test fun concurrentChecksPostOnceAndNewWorkReplacesTheOldNotification() = runTest {
        val alerts = client()
        repeat(10) { alerts.refresh() }
        runCurrent()
        assertEquals(1, listed)
        repeat(4) { launch { alerts.reconcile() } }
        runCurrent()
        assertEquals(listOf(live), center.posted)
        assertEquals(setOf(live), center.visible)
        assertEquals(1, acknowledged.size)
        val next = "c".repeat(32)
        val nextTag = "spoke.follow-up.live.$next"
        rows = listOf(due.copy(id = next, revision = "f".repeat(32)))
        alerts.reconcile()
        assertEquals(listOf(live, nextTag), center.posted)
        assertEquals(setOf(nextTag), center.visible)
        center.visible.clear()
        alerts.reconcile()
        assertTrue(center.visible.isEmpty())
        assertEquals(listOf(true), scheduled)
    }

    @Test fun restartAfterAcceptedPostOnlyRetriesTheAcknowledgement() = runTest {
        center.visible += live
        client().reconcile()
        assertTrue(center.posted.isEmpty())
        assertEquals(setOf(live), center.visible)
        assertEquals(1, acknowledged.size)
        center.visible.clear()
        client().reconcile()
        assertTrue(center.posted.isEmpty())
    }

    @Test fun withdrawalOnlyTouchesThisStoreAndFollowsTheCompleteList() = runTest {
        val alerts = client()
        val other = setOf(sample, "other.$id", "spoke.follow-up.live.mail")
        center.visible += other
        alerts.reconcile()
        rows = listOf(off.copy(enabled = true))
        alerts.reconcile()
        assertEquals(other, center.visible)
        rows = listOf(due)
        alerts.reconcile()
        rows = emptyList()
        alerts.reconcile()
        assertEquals(other, center.visible)
        assertEquals(listOf(true, false), scheduled)
        client(sample = true).reconcile()
        assertEquals(other - sample, center.visible)
    }

    @Test fun disabledAccountsRequireConsentAndCanBeTurnedOffWithRevokedPermission() = runTest {
        val alerts = client()
        rows = listOf(off)
        alerts.reconcile()
        assertTrue(center.posted.isEmpty())
        assertFalse(alerts.set("removed", true))
        center.permission = AlertAccess.Permission
        assertFalse(alerts.set("home", true))
        assertTrue(changed.isEmpty())
        center.permission = AlertAccess.Ready
        assertTrue(alerts.set("home", true))
        assertEquals(listOf(live), center.posted)
        center.permission = AlertAccess.Blocked
        assertTrue(alerts.set("home", false))
        assertTrue(center.visible.isEmpty())
        assertEquals(listOf(false, true, false), scheduled)
        assertEquals(2, changed.size)
    }

    @Test fun failedPostsAndDeniedAccessLeaveTheAlertPending() = runTest {
        val alerts = client()
        for (access in AlertAccess.entries.filterNot { it == AlertAccess.Ready }) {
            center.permission = access
            alerts.reconcile()
            assertEquals(access, alerts.settings.value.access)
        }
        center.permission = AlertAccess.Ready
        center.refuse = true
        alerts.reconcile()
        assertTrue(alerts.settings.value.failed)
        assertTrue(acknowledged.isEmpty())
        assertTrue(center.posted.isEmpty())
        center.refuse = false
        alerts.reconcile()
        assertEquals(1, acknowledged.size)
        assertFalse(alerts.settings.value.failed)
    }

    @Test fun stalePostIsWithdrawnAndFailedAcknowledgementRetriesWithoutReposting() = runTest {
        val alerts = client()
        ackError = "storage"
        alerts.reconcile()
        assertTrue(alerts.settings.value.failed)
        ackError = "conflict"
        alerts.reconcile()
        assertEquals(listOf(live), center.posted)
        assertEquals(2, acknowledged.size)
        assertTrue(center.visible.isEmpty())
        assertFalse(alerts.settings.value.failed)
    }

    @Test fun failedOrMalformedListsCannotPostOrWithdraw() = runTest {
        val alerts = client()
        center.visible += live
        listError = true
        rows = emptyList()
        alerts.reconcile()
        assertTrue(alerts.settings.value.failed)
        listError = false
        for (invalid in listOf(listOf(due.copy(enabled = false)), listOf(due.copy(id = "private")),
            listOf(due.copy(revision = null)), listOf(off.copy(notify = true)), listOf(due, due),
            listOf(due, due.copy(accountId = "other")))) {
            rows = invalid
            alerts.reconcile()
            assertTrue(alerts.settings.value.failed)
        }
        assertEquals(setOf(live), center.visible)
        assertTrue(acknowledged.isEmpty())
        assertTrue(center.posted.isEmpty())
        assertTrue(scheduled.isEmpty())
    }

    @Test fun backgroundWorkUsesOnlyTheRequestedStoreEvenWhenSyncFails() = runTest {
        val io = StandardTestDispatcher(testScheduler)
        for (sampleStore in listOf(true, false)) {
            val opened = mutableListOf<Boolean>()
            val host = object : TestHost(backgroundScope, io, { 0 }) {
                val client = ReminderAlerts(engine, sampleStore, center, scope, io)
                override suspend fun engine(sample: Boolean): Engine {
                    opened += sample
                    return engine
                }
                override fun alerts(sample: Boolean, engine: Engine): ReminderAlerts {
                    assertSame(this.engine, engine)
                    assertEquals(sampleStore, sample)
                    return client
                }
            }
            host.fake.accounts += Account("home", Provider.gmail, "home@example.org", "Home", emptyList(), "", sampleStore)
            host.fake.sync = { throw MailError("offline") }
            host.fake.answers["reminderAlerts"] = Json.encodeToJsonElement(AlertList(listOf(due)))
            assertEquals(!sampleStore, host.catchUp(sampleStore))
            assertEquals(listOf(sampleStore), opened)
            assertEquals(if (sampleStore) 0 else 1, host.fake.operations("backgroundSync").size)
            assertEquals(listOf("list", "acknowledge"),
                host.fake.operations("reminderAlerts").map { it.getValue("action").jsonPrimitive.content })
        }
        assertEquals(listOf(sample, live), center.posted)
        assertEquals(setOf(sample, live), center.visible)
    }
}

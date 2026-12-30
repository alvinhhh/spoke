package org.spoke.mail

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class DoneNavigationTest {
    private fun TestScope.open(host: TestHost, bridge: Bridge = host.fake, sample: Boolean = true): Mailbox {
        val engine = if (bridge === host.fake) host.engine else Engine(bridge, 1, StandardTestDispatcher(testScheduler))
        return Mailbox(host, engine, host.scope, Settings(sample = sample), host.fake.accounts.toList()) {}
            .also { runCurrent() }
    }

    private fun TestHost.emptyInbox() {
        fake.install()
        fake.messages.removeAll { it.folder == "inbox" }
    }

    @Test fun sentLatestInboxConversationCanBeDoneWithoutMovingTheSentMessage() = runTest {
        val host = testHost()
        host.fake.install()
        val key = ThreadKey("work", "quote")
        host.fake.deliver(host.fake.thread(key).last().copy(id = "sent-latest", at = NOW + 1, folder = "sent"))
        val vm = open(host)
        val row = vm.page!!.rows.single { it.key == key }
        assertEquals("sent", row.folder)
        assertEquals(true, row.inInbox)
        assertTrue(vm.canDone(Target.One(key)))
        vm.act(Target.One(key), Mutation.archive); runCurrent()
        assertEquals("sent", host.fake.thread(key).last().folder)
        assertTrue(host.fake.thread(key).dropLast(1).all { it.folder == "archive" })
        assertEquals(Json.encodeToJsonElement(listOf(key)), host.fake.operations("mutate").single()["keys"])
    }

    @Test fun nonInboxAndMixedSelectionsCannotBeDoneOrSwipedButRestoreKeepsItsTarget() = runTest {
        val host = testHost()
        host.fake.install()
        val key = ThreadKey("work", "quote")
        val other = ThreadKey("personal", "weekend")
        host.fake.thread(key).forEach { host.fake.deliver(it.copy(folder = "archive")) }
        val vm = open(host)
        vm.choose(null, Folder.all); runCurrent()
        val row = vm.page!!.rows.single { it.key == key }
        assertFalse(vm.canDone(Target.One(key)))
        assertTrue(vm.canRestoreToInbox(key))
        vm.act(Target.One(key), Mutation.archive)
        vm.act(Target.One(key), Mutation.move("archive"))
        vm.swipe(row, Swipe.Archive)
        vm.toggle(key); vm.toggle(other)
        assertFalse(vm.canDone(Target.Selection))
        vm.act(Target.Selection, Mutation.archive); runCurrent()
        assertTrue(host.fake.operations("mutate").isEmpty())
        assertEquals(setOf(key, other), vm.selected)
        assertTrue(moveItems(vm, Target.Selection).none { it.text == "Move to Done" })
        vm.act(Target.One(key), Mutation.move("inbox")); runCurrent()
        val request = host.fake.operations("mutate").single()
        assertEquals(Json.encodeToJsonElement(listOf(key)), request["keys"])
        assertEquals("inbox", request.getValue("action").jsonObject.getValue("folder").jsonPrimitive.content)
        assertTrue(host.fake.thread(other).all { it.folder == "inbox" })
    }

    @Test fun recoveredBodyWaitsForTheViewportEvenWhenTheMessageIdAndDateAreUnchanged() = runTest {
        val host = testHost()
        host.fake.install()
        val key = ThreadKey("work", "quote")
        val complete = host.fake.thread(key).last().copy(unread = true)
        val header = complete.copy(body = "", labels = listOf("spoke:body-unavailable"))
        host.fake.deliver(header)
        val vm = open(host)
        val visible = launch { vm.foreground() }
        vm.open(vm.page!!.rows.single { it.key == key }); runCurrent()
        val visit = vm.visit!!
        visit.acknowledgeMessages(setOf(header.id))
        assertTrue(vm.canDone(Target.One(key)))
        host.fake.deliver(complete)
        advanceTimeBy(3000); runCurrent()
        assertEquals(complete.body, vm.messages.last().body)
        assertTrue(visit.hasNewMessage)
        assertFalse(vm.readerFlags()!!.seen)
        assertFalse(vm.canDone(Target.One(key)))
        vm.act(Target.One(key), Mutation.archive); runCurrent()
        assertTrue(host.fake.operations("mutate").isEmpty())
        visit.acknowledgeMessages(setOf(complete.id))
        assertTrue(vm.readerFlags()!!.seen)
        assertTrue(vm.canDone(Target.One(key)))
        // Normal flag writes also change revisions on some providers.
        visit.checkNewMessages(listOf(complete.copy(starred = true, revision = "later")))
        assertFalse(visit.hasNewMessage)
        visible.cancelAndJoin()
    }

    @Test fun newDeliveredMessagesBlockEveryDoneEntryUntilVisibleAndDraftsDoNot() = runTest {
        val host = testHost()
        host.fake.install()
        val vm = open(host)
        val row = vm.page!!.rows.first()
        vm.open(row); runCurrent()
        val visit = vm.visit!!
        val original = vm.messages
        visit.checkNewMessages(original + original.last().copy(id = "draft", folder = "drafts"))
        assertFalse(visit.hasNewMessage)
        val visible = launch { vm.foreground() }
        runCurrent()
        val arrival = original.last().copy(id = "arrival", at = NOW + 1, folder = "inbox")
        host.fake.deliver(arrival)
        advanceTimeBy(3000); runCurrent()
        assertTrue(visit.hasNewMessage)
        assertFalse(vm.canDone(Target.One(row.key)))
        vm.act(Target.One(row.key), Mutation.archive)
        vm.swipe(row, Swipe.Archive)
        vm.toggle(row.key)
        vm.act(Target.Selection, Mutation.archive); runCurrent()
        assertTrue(host.fake.operations("mutate").isEmpty())
        visit.acknowledgeMessages(original.mapTo(mutableSetOf()) { it.id })
        assertFalse(vm.canDone(Target.One(row.key)))
        visit.acknowledgeMessages(setOf(arrival.id))
        assertTrue(vm.canDone(Target.One(row.key)))
        vm.act(Target.Selection, Mutation.archive); runCurrent()
        assertEquals(Json.encodeToJsonElement(listOf(row.key)), host.fake.operations("mutate").single()["keys"])
        visible.cancelAndJoin()
    }

    @Test fun sameTimestampListArrivalAheadOfReaderBlocksDoneAndDraftMarkersDoNot() = runTest {
        val host = testHost()
        host.fake.install()
        val vm = open(host)
        val row = vm.page!!.rows.first()
        vm.open(row); runCurrent()
        val visit = vm.visit!!
        val latest = vm.messages.last { it.folder != "drafts" }
        val visible = launch { vm.foreground() }
        runCurrent()
        host.fake.drafts["held"] = Draft("held", row.accountId, row.threadId, body = "Unsent")
        vm.reload(); runCurrent()
        assertTrue(vm.page!!.rows.single { it.key == row.key }.hasDraft)
        assertTrue(vm.canDone(Target.One(row.key)))
        host.fake.deliver(latest.copy(id = "same-time-arrival"))
        vm.reload(); runCurrent()
        assertEquals(row.at, vm.page!!.rows.single { it.key == row.key }.at)
        assertFalse(visit.hasNewMessage)
        assertFalse(vm.canDone(Target.One(row.key)))
        vm.act(Target.One(row.key), Mutation.archive)
        vm.act(Target.One(row.key), Mutation.move("archive")); runCurrent()
        assertTrue(host.fake.operations("mutate").isEmpty())
        advanceTimeBy(3000); runCurrent()
        assertTrue(visit.hasNewMessage)
        assertFalse(vm.canDone(Target.One(row.key)))
        visit.acknowledgeMessages(setOf("same-time-arrival"))
        assertTrue(vm.canDone(Target.One(row.key)))
        visible.cancelAndJoin()
    }

    @Test fun newestDraftDoesNotBypassAnArrivalAheadOfTheReader() = runTest {
        val host = testHost()
        host.fake.install()
        val key = ThreadKey("work", "quote")
        val latest = host.fake.thread(key).last()
        host.fake.deliver(latest.copy(id = "newest-draft", folder = "drafts", at = NOW + 50))
        val vm = open(host)
        val row = vm.page!!.rows.single { it.key == key }
        vm.open(row); runCurrent()
        assertEquals("drafts", row.folder)
        assertTrue(vm.canDone(Target.One(key)))
        host.fake.deliver(latest.copy(id = "arrival-before-draft", at = NOW + 1))
        vm.reload(); runCurrent()
        assertEquals("drafts", vm.page!!.rows.single { it.key == key }.folder)
        assertFalse(vm.visit!!.hasNewMessage)
        assertFalse(vm.canDone(Target.One(key)))
        vm.act(Target.One(key), Mutation.archive); runCurrent()
        assertTrue(host.fake.operations("mutate").isEmpty())
    }

    @Test fun doneNamesKeepArchiveStorageAndWireValuesAndRestoreToInbox() = runTest {
        assertEquals("Done", Folder.archive.title)
        assertEquals(Folder.archive, Folder.valueOf("archive"))
        assertEquals("Done", Swipe.Archive.title)
        assertEquals(Swipe.Archive, Swipe.valueOf("Archive"))
        val host = testHost()
        host.fake.install()
        val vm = open(host)
        val key = vm.page!!.rows.first().key
        val move = moveItems(vm, Target.One(key)).single { it.text == "Move to Done" }
        move.action(); runCurrent()
        assertTrue(host.fake.thread(key).all { it.folder == "archive" })
        vm.choose(null, Folder.archive); runCurrent()
        assertEquals("archive", host.fake.operations("list").last().getValue("view").jsonPrimitive.content)
        val restore = moveItems(vm, Target.One(key)).single { it.text == "Move to Inbox" }
        restore.action(); runCurrent()
        val mutation = host.fake.operations("mutate").last().getValue("action").jsonObject
        assertEquals("move", mutation.getValue("kind").jsonPrimitive.content)
        assertEquals("inbox", mutation.getValue("folder").jsonPrimitive.content)
        assertTrue(host.fake.thread(key).all { it.folder == "inbox" })
    }

    @Test fun completeInboxIsClearWithCountingPausedAndKeepsExistingMilestones() = runTest {
        val host = testHost()
        host.emptyInbox()
        host.fake.organization.remember("work", streak = 3, days = 9, best = 7)
        for (account in host.fake.accounts) host.engine.organizer.history(account.id, HistoryAction.disable, NOW)
        val vm = open(host)
        assertEquals(InboxEmptyState.Clear, vm.emptyInboxState())
        assertTrue(vm.records.histories.values.none { it.enabled })
        val work = vm.records.histories.getValue("work")
        assertEquals(9, work.days)
        assertEquals(7, work.best)
        assertTrue(work.milestones.single { it.days == 7 }.earned)
        assertTrue(vm.clearedInboxes().isEmpty())

        // Empty-page refreshes also recheck paused accounts after their provider state changes.
        host.fake.organization.unsure += "personal"
        vm.reload(); runCurrent()
        assertEquals(InboxEmptyState.Unconfirmed, vm.emptyInboxState())
        assertFalse(vm.records.histories.getValue("personal").enabled)
        host.fake.organization.unsure -= "personal"
        vm.reload(); runCurrent()
        assertEquals(InboxEmptyState.Clear, vm.emptyInboxState())
        assertEquals(work.milestones, vm.records.histories.getValue("work").milestones)

        // An immediate history refresh must keep the paused accounts required by this empty view.
        host.fake.organization.unsure += "personal"
        vm.records.refresh(); vm.records.refresh(); runCurrent()
        assertEquals(InboxEmptyState.Unconfirmed, vm.emptyInboxState())
    }

    @Test fun oneUnavailableAccountCannotConfirmTheCombinedInbox() = runTest {
        val host = testHost()
        host.emptyInbox()
        var blocked = false
        val bridge = object : Bridge by host.fake {
            override fun call(handle: Long, requestId: Long, json: String): String {
                val request = Json.parseToJsonElement(json).jsonObject
                if (blocked && request["op"]?.jsonPrimitive?.content == "achievements" &&
                    request["accountId"]?.jsonPrimitive?.content == "personal")
                    return """{"ok":false,"error":"unavailable"}"""
                return host.fake.call(handle, requestId, json)
            }
        }
        val vm = open(host, bridge)
        assertEquals(InboxEmptyState.Clear, vm.emptyInboxState())
        blocked = true
        vm.reload(); runCurrent()
        assertEquals(mapOf("personal" to "unavailable"), vm.records.problems)
        assertTrue(vm.records.histories.getValue("work").complete)
        assertEquals(InboxEmptyState.Unavailable, vm.emptyInboxState())
        vm.narrow("work"); runCurrent()
        assertEquals(InboxEmptyState.Clear, vm.emptyInboxState())
        vm.narrow(null); runCurrent()
        assertEquals(InboxEmptyState.Unavailable, vm.emptyInboxState())
        host.fake.incomplete = true
        vm.reload(); runCurrent()
        assertEquals(InboxEmptyState.Unavailable, vm.emptyInboxState())
    }

    @Test fun partialOfflineAndUnconfirmedPagesNeverClaimInboxClear() = runTest {
        val host = testHost()
        host.emptyInbox()
        val vm = open(host)
        val complete = vm.page!!
        assertEquals(InboxEmptyState.Clear, vm.emptyInboxState())
        for (page in listOf(complete.copy(incomplete = true), complete.copy(offline = true), complete.copy(more = true))) {
            host.fake.answers["list"] = Json.encodeToJsonElement(page)
            vm.reload(); runCurrent()
            assertEquals(InboxEmptyState.Partial, vm.emptyInboxState())
        }
        host.fake.answers.remove("list")
        host.fake.organization.unsure += "personal"
        vm.reload(); runCurrent()
        assertEquals(InboxEmptyState.Unconfirmed, vm.emptyInboxState())
        assertEquals("Waiting for a complete sync.", vm.emptyInboxState().detail)
    }

    @Test fun optimisticLastRowRemovalWaitsForStoredProofAndUndoKeepsItsReceipt() = runTest {
        val host = testHost()
        host.fake.install()
        val vm = open(host)
        vm.selectAll(); vm.act(Target.Selection, Mutation.archive)
        assertTrue(vm.page!!.rows.isEmpty())
        assertEquals(InboxEmptyState.Checking, vm.emptyInboxState())
        runCurrent()
        assertEquals(InboxEmptyState.Clear, vm.emptyInboxState())
        val notice = vm.notice!!
        assertTrue(notice.text.contains("threads moved to Done"))
        assertEquals("Undo", notice.action)
        notice.perform(); runCurrent()
        assertFalse(vm.page!!.rows.isEmpty())
        assertEquals(1, host.fake.operations("undo").size)
    }

    @Test fun explicitRefreshKeepsPreviousCompleteProofInCheckingUntilSyncFinishes() = runTest {
        val host = testHost()
        host.fake.install(sample = false)
        host.fake.messages.removeAll { it.folder == "inbox" }
        host.ledger.microsoft.secrets["work"] = "w"
        host.microsoft.kept += "w"
        val vm = open(host, sample = false)
        assertEquals(InboxEmptyState.Clear, vm.emptyInboxState())
        vm.refresh(); runCurrent()
        assertTrue(vm.sync.refreshing)
        assertEquals(InboxEmptyState.Checking, vm.emptyInboxState())
        val foreground = launch { vm.foreground() }
        runCurrent()
        assertFalse(vm.sync.refreshing)
        assertEquals(InboxEmptyState.Clear, vm.emptyInboxState())
        foreground.cancelAndJoin()
    }

    @Test fun snoozedMailDoesNotBecomeAWholeInboxClear() = runTest {
        val host = testHost()
        host.fake.install()
        val vm = open(host)
        vm.selectAll(); vm.snooze(Target.Selection, NOW + 3600, "Later")
        runCurrent()
        assertTrue(vm.page!!.rows.isEmpty())
        assertEquals(InboxEmptyState.HiddenMail, vm.emptyInboxState())
        assertTrue(vm.clearedInboxes().isEmpty())
    }
}

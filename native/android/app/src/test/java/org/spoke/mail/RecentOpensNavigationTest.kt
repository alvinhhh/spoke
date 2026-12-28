package org.spoke.mail

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class RecentOpensNavigationTest {
    @Test fun sampleToggleUpdatesHistoryLocallyAndKeepsReceiptOnlyHistoryHidden() = runTest {
        val host = testHost()
        val fake = host.fake.install()
        fake.openActivity.rows += OpenActivityRow("work", "sample", null, 0, "Sent sample",
            NOW - 100, NOW, true, "quote")
        fake.openActivity.refresh = { error("Sample activity contacted a service") }
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = true), fake.accounts.toList()) { _, _ -> }
        val page = vm.tracking.of(vm.account("work")!!)
        page.load(); runCurrent()
        page.requestReceipts(true); runCurrent()
        assertFalse(vm.recentOpens.enabled)
        page.showSampleOpens(true); runCurrent()
        assertTrue(vm.recentOpens.enabled)
        assertEquals("Sent message", vm.recentOpens.rows!!.single().recipientLabel)
        vm.recentOpens.open(); runCurrent()
        assertNull(vm.recentOpens.problem)
        assertEquals(NOW - 100, vm.recentOpens.rows!!.single().firstLoadAt)
        assertEquals(NOW, vm.recentOpens.rows!!.single().lastLoadAt)
        page.showSampleOpens(false); runCurrent()
        assertFalse(vm.recentOpens.enabled); assertNull(vm.recentOpens.rows)
        assertTrue(page.settings!!.receipt)
        assertTrue(fake.operations("tracking").none { it["action"]?.jsonPrimitive?.content in setOf("refresh", "revoke") })
    }

    private fun TestScope.mailbox(host: TestHost): Mailbox {
        host.fake.install()
        host.fake.tracking.connect("work")
        host.fake.openActivity.rows += OpenActivityRow("work", "event", "maya@example.org", 1, "Proof",
            NOW - 100, NOW, true, "quote")
        return Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) { _, _ -> }
            .also { runCurrent() }
    }

    @Test fun unifiedRowsOpenTheConversationInTheirOwnMailboxAndKeepAllSelected() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val state = vm.recentOpens
        val row = state.rows!!.single()
        assertTrue(vm.openRecentOpen(state, row))
        runCurrent()
        assertEquals(ThreadKey("work", "quote"), vm.opened)
        assertNull(vm.filter)
        assertTrue(vm.messages.isNotEmpty())
        assertTrue(vm.messages.all { it.accountId == row.accountId && it.threadId == row.threadId })
        assertTrue(host.fake.operations("openActivity").none { it["refresh"].toString() == "true" })
    }

    @Test fun openingFromTrackingSettingsSwitchesToThatMailboxAndLeavesSettings() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val work = vm.account("work")!!
        val page = vm.opens.of(work)
        page.select(work.id, vm.accounts)
        vm.narrow("personal"); vm.show(Place.Settings); runCurrent()
        val row = page.rows!!.single()
        assertTrue(vm.openRecentOpen(page, row))
        runCurrent()
        assertEquals(Place.Mail, vm.place)
        assertEquals("work", vm.filter)
        assertEquals(ThreadKey("work", "quote"), vm.opened)
    }

    @Test fun theMailSidebarCanLeaveDraftsWhileRetiredSettingsActionsCannotNavigate() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val page = vm.opens.of(vm.account("work")!!)
        page.select("work", vm.accounts); runCurrent()
        val oldSettingsRow = page.rows!!.single()
        vm.show(Place.Drafts); runCurrent()
        assertFalse(vm.openRecentOpen(page, oldSettingsRow))
        val state = vm.recentOpens
        assertTrue(vm.openRecentOpen(state, state.rows!!.single()))
        runCurrent()
        assertEquals(Place.Mail, vm.place)
        assertEquals(ThreadKey("work", "quote"), vm.opened)
    }

    @Test fun staleRowsAndRowsWithoutACachedConversationCannotNavigate() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val state = vm.recentOpens
        val stale = state.rows!!.single()
        state.refresh(); runCurrent()
        assertFalse(vm.openRecentOpen(state, stale))
        val fresh = state.rows!!.single()
        assertFalse(vm.openRecentOpen(state, fresh.copy(threadId = null)))
        vm.narrow("personal"); runCurrent()
        assertFalse(vm.openRecentOpen(state, fresh))
        assertNull(vm.opened)
        assertEquals("personal", vm.filter)
    }

    @Test fun startingAnEditorAndUnsentTextBothBlockActivityNavigation() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val state = vm.recentOpens
        val row = state.rows!!.single()
        vm.compose("work", Mode.new)
        assertFalse(vm.openRecentOpen(state, row))
        runCurrent()
        val editor = checkNotNull(vm.editor)
        editor.edit { copy(body = "Unsent text") }
        assertFalse(vm.openRecentOpen(state, row))
        assertSame(editor, vm.editor)
        assertEquals("Unsent text", editor.draft.body)
        assertNull(vm.opened)
    }

    @Test fun anOpenDraftDecisionIsPreservedWhenAnActivityRowIsPressed() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        vm.open(ThreadKey("personal", "weekend")); runCurrent()
        val original = checkNotNull(vm.visit)
        host.fake.answers["beginReply"] = Json.encodeToJsonElement(ReplyStart(
            Draft("preview", "personal", "weekend"), resumed = false, recipientsChanged = false, otherReply = OtherReply.drafts))
        vm.compose("personal", Mode.reply); runCurrent()
        val dialog = vm.threadDraftDialog as ThreadDraftDialog.Choice
        val state = vm.recentOpens
        assertFalse(vm.openRecentOpen(state, state.rows!!.single()))
        assertSame(dialog, vm.threadDraftDialog)
        assertSame(original, vm.visit)
    }

    @Test fun trackingChangesRecheckBothMailAndTheSettingsPageWithoutServiceRefresh() = runTest {
        val host = testHost()
        val vm = mailbox(host)
        val page = vm.opens.of(vm.account("work")!!)
        page.select("work", vm.accounts); runCurrent()
        assertTrue(page.enabled)
        val state = vm.tracking.of(vm.account("work")!!)
        state.load(); runCurrent()
        host.fake.calls.clear()
        state.disconnect {}
        runCurrent()
        assertFalse(page.enabled); assertNull(page.rows)
        assertFalse(vm.recentOpens.enabled); assertNull(vm.recentOpens.rows)
        val activity = host.fake.operations("openActivity")
        assertEquals(2, activity.size)
        assertTrue(activity.all { it["statusOnly"].toString() == "true" && it["refresh"].toString() == "false" })
    }
}

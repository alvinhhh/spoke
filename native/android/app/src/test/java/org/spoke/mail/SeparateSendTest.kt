package org.spoke.mail

import java.time.ZoneOffset
import java.util.Locale
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class SeparateSendTest {
    private val clock = Clock(ZoneOffset.UTC, Locale.US, true) { it }
    private val first = "\"Lee, Jo\" <jo@paper.example>"
    private val second = "proofs@example.org"

    private fun TestScope.compose(undo: UndoSend = UndoSend.Ten): Pair<TestHost, Mailbox> {
        val host = testHost()
        val fake = host.fake.install()
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = true, undoSend = undo), fake.accounts.toList()) {}
        vm.compose("work"); runCurrent()
        vm.editor!!.edit { copy(to = "$first; $second", subject = "Estimate", body = "Check the total.") }
        runCurrent()
        return host to vm
    }

    private fun Mailbox.review(): SendCautions {
        val current = editor!!
        return requireNotNull(sendCautions(current.draft, clock, separate = requireNotNull(current.separateSend)))
    }

    private fun Mailbox.confirm(review: SendCautions) =
        send(review.owner, review.revision, review, separate = review.separate)

    @Test fun onlyCompleteDistinctToListsOfTwoThroughTwentyFiveQualify() {
        val draft = Draft("d", "work", to = "$first; $second")
        assertEquals(listOf(first, second), draft.separateRecipients())
        val full = (1..25).map { "reader$it@example.org" }
        assertEquals(full, draft.copy(to = full.joinToString(", ")).separateRecipients())
        for (to in listOf("", first, "$first, $first", "$first, JO@PAPER.EXAMPLE", "$first, bad", "$first,, $second",
            "$first, a..b@example.org", "$first, a@b-.example", "$first, .a@example.org", "$first, a.@example.org",
            "$first,\n$second", "$first, hidden\u2028name <$second>", "$first, ${"猫".repeat(2800)} <$second>",
            "$first; $second,", "$first; $second;", "$first, \"Alex <alex@paper.example>", full.joinToString() + ", $second")) {
            assertNull(to, draft.copy(to = to).separateRecipients())
        }
        assertNull(draft.copy(threadId = "reply").separateRecipients())
        assertNull(draft.copy(cc = "cc@example.org").separateRecipients())
        assertNull(draft.copy(bcc = "hidden@example.org").separateRecipients())
    }

    @Test fun originComesFromTheComposeActionAndNeverTheText() = runTest {
        val (host, vm) = compose()
        val owner = vm.editor!!
        owner.edit { copy(body = "----- Forwarded message -----") }
        assertNotNull(owner.separateSend)
        for (mode in listOf(Mode.reply, Mode.replyAll, Mode.forward)) {
            val draft = owner.draft.copy(threadId = if (mode == Mode.forward) null else "quote", body = "Edited")
            val other = Editor(host, host.engine, host.scope, owner.account, draft, forwarding = mode == Mode.forward) {}
            runCurrent()
            assertNull(other.separateSend)
        }
        val reopened = Editor(host, host.engine, host.scope, owner.account, owner.draft) {}
        runCurrent()
        assertNull(reopened.separateSend)
    }

    @Test fun originalReopensInAnotherWindowAndAfterOrdinaryUndoWithoutPersistingTheAction() = runTest {
        val (host, vm) = compose()
        val before = vm.editor!!.draft
        val review = vm.review()
        vm.closeEditor(); runCurrent()
        val reopened = Mailbox(host, host.engine, host.scope, Settings(sample = true), host.fake.accounts.toList()) {}
        backgroundScope.launch { reopened.foreground() }
        reopened.show(Place.Drafts); runCurrent()
        reopened.edit(reopened.drafts.single { it.id == before.id }, fromList = true); runCurrent()
        val editor = requireNotNull(reopened.editor)
        assertTrue(editor.draft.newComposition)
        assertEquals(before, editor.draft)
        assertNotNull(editor.separateSend)
        reopened.send(confirmed = review, separate = review.separate); runCurrent()
        assertTrue(host.fake.outbox.isEmpty())
        editor.edit { copy(subject = "Revised estimate") }
        assertNotNull(editor.separateSend)
        reopened.send(); runCurrent()
        assertNull(host.fake.outbox.values.single().separateCount)
        reopened.sendUndo!!.perform(); runCurrent()
        assertTrue(reopened.editor!!.draft.newComposition)
        assertNotNull(reopened.editor!!.separateSend)
        assertNull(reopened.editor!!.pendingSendReview)
        assertTrue(host.fake.outbox.isEmpty())
        assertTrue(host.fake.operations("queueSeparately").isEmpty())
        reopened.confirm(reopened.review()); runCurrent()
        assertEquals(2, host.fake.outbox.values.single().separateCount)
        assertTrue(host.fake.calls.none { "newComposition" in it.toString() })
    }

    @Test fun onlyOriginalDraftReadsCarryTheResponseOnlyOrigin() = runTest {
        val (host, vm) = compose()
        val engine = host.engine
        val initial = engine.compose("work", Mode.new)
        assertTrue(initial.newComposition)
        val saved = engine.save(initial.copy(to = "$first, $second", revision = 1))
        assertTrue(saved.newComposition)
        assertTrue(engine.keepLocal("work", saved.id).newComposition)
        assertFalse(saved.copy().newComposition)
        assertFalse("newComposition" in Json.encodeToJsonElement(saved).jsonObject)
        val copy = engine.recoverDraft(saved, vm.editor!!.from)
        assertFalse(copy.newComposition)
        assertFalse(engine.openDraft("work", copy.id).newComposition)
        val unmarked = saved.copy(id = "old")
        // Supplying an origin locally cannot turn a legacy draft into an original.
        unmarked.newComposition = true
        assertFalse(engine.save(unmarked).newComposition)
        val original = engine.openDraft("work", "old")
        assertFalse(original.newComposition)
        val old = Editor(host, engine, host.scope, vm.editor!!.account, original) {}
        runCurrent()
        assertNull(old.separateSend)
        val forged = SeparateSend(listOf(first, second), old.from, old.tracking.shown!!)
        assertEquals("invalid", runCatching { engine.queue(unmarked, old.from, separate = forged) }.exceptionOrNull()?.code)
        assertTrue(host.fake.outbox.isEmpty() && host.fake.operations("queue").isEmpty())
        assertTrue(host.fake.calls.none { "newComposition" in it.toString() })
    }

    @Test fun explicitFooterOffSurvivesReopeningAndChangesToMailboxDefaults() = runTest {
        val (host, vm) = compose()
        val editor = vm.editor!!
        editor.tracking.includeFooter(false); runCurrent()
        vm.closeEditor(); runCurrent()
        val key = "work" to editor.draft.id
        host.fake.tracking.defaults["work"] = FakeTracking.Saved(receipt = true, spokeFooter = true)
        backgroundScope.launch { vm.foreground() }
        vm.show(Place.Drafts); runCurrent()
        vm.edit(vm.drafts.single { it.id == key.second }, fromList = true); runCurrent()
        val seen = vm.review()
        assertFalse(seen.separate!!.delivery.spokeFooter)
        host.fake.tracking.defaults["work"] = FakeTracking.Saved(receipt = false, spokeFooter = true)
        vm.confirm(seen); runCurrent()
        val payload = host.fake.operations("queueSeparately").single().getValue("delivery").jsonObject
        assertEquals(JsonPrimitive(false), payload["spokeFooter"])
        val captured = host.fake.tracking.queued.getValue(key)
        assertFalse(captured.spokeFooter)
        val defaults = host.engine.tracking.defaults(editor.account).settings
        host.engine.tracking.configure(editor.account, defaults, defaults.copy(receipt = true))
        assertEquals(captured, host.fake.tracking.queued.getValue(key))
        assertEquals(1, host.fake.operations("tracking").count { it["action"] == JsonPrimitive("choose") })
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun oneConfirmedRequestCarriesTheExactChoicesAndUndoRestoresAnOrdinaryDraft() = runTest {
        val (host, vm) = compose(UndoSend.Thirty)
        val before = vm.editor!!.draft
        val review = vm.review()
        assertTrue(review.messages.isEmpty())
        assertNull(vm.sendCautions(before, clock, review, separate = review.separate))
        vm.confirm(review); vm.confirm(review); runCurrent()
        val request = host.fake.operations("queueSeparately").single()
        assertEquals(setOf("op", "draft", "sender", "expectedRevision", "recipientCount", "delivery", "undoSeconds"), request.keys)
        assertEquals(JsonPrimitive("alex@northwind.example"), request["sender"])
        assertEquals(JsonPrimitive(2), request["recipientCount"])
        assertEquals(JsonPrimitive(30), request["undoSeconds"])
        assertEquals(Json.parseToJsonElement("""{"origin":null,"pixel":false,"receipt":false,"spokeFooter":true}"""), request["delivery"])
        val submitted = before.tidied().copy(revision = before.revision + 1)
        assertEquals(submitted, Json.decodeFromJsonElement<Draft>(request.getValue("draft")))
        assertEquals(JsonPrimitive(submitted.revision), request["expectedRevision"])
        assertTrue(host.fake.operations("queue").isEmpty() && host.fake.operations("queueAndDone").isEmpty())
        assertNull(vm.editor)
        val group = host.fake.outbox.values.single()
        assertEquals(2, group.separateCount)
        assertEquals(NOW + 30, group.due)
        assertEquals("2 separate emails queued", vm.notice?.text)
        assertEquals("Undo all", vm.notice?.action)
        val undo = vm.sendUndo!!
        undo.perform(); undo.perform(); runCurrent()
        assertEquals(JsonPrimitive(group.ticket), host.fake.operations("cancelSend").single()["ticket"])
        assertEquals(submitted, vm.editor!!.draft)
        assertNull(vm.editor!!.pendingSendReview)
        assertTrue(host.fake.outbox.isEmpty())
        vm.send(); runCurrent()
        assertTrue(host.fake.operations("queue").isEmpty())
        val groupReview = requireNotNull(vm.sendCautions(vm.editor!!.draft, clock))
        assertNotNull(groupReview.group)
        vm.confirm(groupReview); runCurrent()
        val normal = host.fake.operations("queue").single()
        assertFalse("recipientCount" in normal || "delivery" in normal)
        assertEquals(JsonPrimitive(true), normal["acknowledgeGroup"])
        assertEquals(normal["expectedRevision"], normal.getValue("draft").jsonObject["revision"])
        assertFalse("wasSeparate" in normal.getValue("draft").jsonObject)
        assertNull(host.fake.outbox.values.single().separateCount)
        assertEquals(1, host.fake.operations("queueSeparately").size)
    }

    @Test fun detachedResponsesAcceptOnlySeparateHistoryAndNeverGrantANewComposition() = runTest {
        val (host, vm) = compose()
        val original = vm.editor!!.draft
        val copy = original.copy(id = "detached", revision = 1)
        val response = buildJsonObject {
            Json.encodeToJsonElement(copy).jsonObject.forEach { (key, value) -> put(key, value) }
            put("wasSeparate", true)
            put("newComposition", true)
        }
        host.fake.answers["copyFromPrimary"] = response
        host.fake.answers["recoverDraft"] = response
        for (detached in listOf(host.engine.copyFromPrimary(original, "former@paper.example"),
            host.engine.recoverDraft(original, vm.editor!!.from))) {
            assertEquals(copy, detached)
            assertTrue(detached.wasSeparate)
            assertFalse(detached.newComposition)
            assertFalse("wasSeparate" in Json.encodeToJsonElement(detached).jsonObject)
        }
    }

    @Test fun recoveryRetainsHistoryFromTheSaveOfInterveningEdits() = runTest {
        val (host, vm) = compose()
        val old = vm.editor!!
        val fake = host.fake
        fake.loseReply += "recoverDraft"
        vm.copyDraft(); runCurrent()
        assertTrue(old.recoveryPending)
        val copy = fake.drafts.values.single { it.id != old.draft.id }
        old.edit { copy(body = "Later wording") }
        // The retry returns the original response. The later save is the first to report history.
        fake.answers["recoverDraft"] = Json.encodeToJsonElement(copy)
        fake.previouslySeparate += copy.accountId to copy.id
        vm.copyDraft(); runCurrent()
        val reopened = vm.editor!!
        assertNotSame(old, reopened)
        assertEquals(copy.copy(body = "Later wording", revision = 2), reopened.draft)
        assertEquals(reopened.draft, fake.drafts[copy.id])
        assertNull(reopened.separateSend)
        assertNotNull(reopened.groupSend)
        assertTrue(fake.operations("queue").isEmpty())
    }

    @Test fun recoveryRetainsTheMarkedCopyAcrossAFailedSaveAndAnUnmarkedRetry() = runTest {
        val (host, vm) = compose()
        val old = vm.editor!!
        val fake = host.fake
        fake.previouslySeparate += old.account.id to old.draft.id
        fake.loseReply += "recoverDraft"
        vm.copyDraft(); runCurrent()
        old.edit { copy(body = "Edited after the first call") }
        fake.failures["save"] = "storage"
        vm.copyDraft(); runCurrent()
        assertTrue(old.recoveryPending)
        val copy = fake.drafts.values.single { it.id != old.draft.id }
        fake.failures.clear()
        fake.previouslySeparate -= copy.accountId to copy.id
        old.edit { copy(subject = "New subject") }
        vm.copyDraft(); runCurrent()
        val reopened = vm.editor!!
        assertNotSame(old, reopened)
        assertEquals(copy.copy(body = "Edited after the first call", subject = "New subject", revision = 2), reopened.draft)
        assertNull(reopened.separateSend)
        assertNotNull(reopened.groupSend)
        assertTrue(fake.calls.none { "wasSeparate" in it.toString() })
    }

    @Test fun keepBothAddsHistoryWithoutReplacingLocalEditsOrApprovingAGroup() = runTest {
        val (host, vm) = compose()
        val current = vm.editor!!
        current.flush(); runCurrent()
        val stored = current.draft
        val fake = host.fake
        fake.previouslySeparate += stored.accountId to stored.id
        vm.keepBoth()
        current.edit { copy(body = "Edited while keeping both", cc = "copy@paper.example") }
        val latest = current.draft
        current.pendingSendReview = vm.sendCautions(latest, clock, missingAtQueue = true)
        assertNotNull(current.pendingSendReview)
        runCurrent()
        assertSame(current, vm.editor)
        assertSame(latest, current.draft)
        assertFalse(current.saved)
        assertEquals(stored, fake.drafts[stored.id])
        assertNull(current.pendingSendReview)
        assertEquals(latest.preparedForSend(), current.groupSend?.draft)
        fake.answers["keepLocal"] = Json.encodeToJsonElement(stored)
        vm.keepBoth(); runCurrent()
        assertNotNull(current.groupSend)
        vm.send(); runCurrent()
        assertTrue(fake.operations("queue").isEmpty())
        assertTrue(fake.operations("queueSeparately").isEmpty())
    }

    @Test fun keepBothFinishingDuringDeliverySaveStopsSendBeforeQueue() = runTest {
        val (host, vm) = compose()
        val current = vm.editor!!
        current.edit { copy(to = "$first, $second") }
        current.flush(); runCurrent()
        val fake = host.fake
        fake.previouslySeparate += current.account.id to current.draft.id
        val start = fake.calls.size
        // The two actions share a write lane. Let Send start before Keep both returns.
        vm.keepBoth()
        vm.send(onGroupRequired = { current.pendingSendReview = vm.sendCautions(it, clock) })
        runCurrent()
        val writes = fake.calls.drop(start).filter {
            it["op"] == JsonPrimitive("keepLocal") || it["action"] == JsonPrimitive("choose")
        }
        assertEquals(listOf("keepLocal", "tracking"), writes.map { it.getValue("op").jsonPrimitive.content })
        assertTrue(fake.operations("queue").isEmpty())
        assertNotNull(current.pendingSendReview?.group)
        assertTrue(fake.outbox.isEmpty())
    }

    @Test fun keepBothCannotTransferHistoryToAReplacementEditor() = runTest {
        val (host, vm) = compose()
        val old = vm.editor!!
        old.flush(); runCurrent()
        host.fake.previouslySeparate += old.account.id to old.draft.id
        vm.keepBoth()
        vm.closeEditor(save = false)
        vm.compose("work"); runCurrent()
        val replacement = vm.editor!!
        replacement.edit { copy(to = "$first, $second", subject = "Different draft", body = "New text") }
        assertNotSame(old, replacement)
        assertEquals(1, host.fake.operations("keepLocal").size)
        assertNull(replacement.groupSend)
    }

    @Test fun savedHistoryRequiresAGroupReviewBeforeQueueAndEditsInvalidateApproval() = runTest {
        val (host, vm) = compose()
        val editor = vm.editor!!
        host.fake.previouslySeparate += "work" to editor.draft.id
        fun request() = vm.send(onGroupRequired = { editor.pendingSendReview = vm.sendCautions(it, clock) })
        request(); runCurrent()
        val group = requireNotNull(editor.pendingSendReview)
        assertNotNull(group.group)
        assertNull(group.separate)
        assertTrue(host.fake.operations("queue").isEmpty())
        editor.edit { copy(cc = "copy@example.org", subject = "Updated estimate") }
        vm.confirm(group)
        vm.send(confirmed = group)
        runCurrent()
        assertTrue(host.fake.operations("queue").isEmpty())
        request(); runCurrent()
        val current = requireNotNull(editor.pendingSendReview)
        vm.confirm(current); runCurrent()
        val sent = host.fake.operations("queue").single()
        val reviewed = requireNotNull(current.group).draft
        assertEquals(JsonPrimitive(true), sent["acknowledgeGroup"])
        assertEquals(JsonPrimitive(reviewed.revision), sent["expectedRevision"])
        assertEquals(reviewed, Json.decodeFromJsonElement<Draft>(sent.getValue("draft")))
        assertEquals(sent["draft"], host.fake.operations("save").last()["draft"])
        assertTrue(host.fake.operations("queueSeparately").isEmpty())
    }

    @Test fun lateGroupRejectionRequiresANewChoiceAndSeparateNeverCarriesGroupConsent() = runTest {
        val (host, vm) = compose()
        val editor = vm.editor!!
        editor.edit { copy(to = "$first, $second") }
        editor.flush(); runCurrent()
        host.fake.previouslySeparate += "work" to editor.draft.id
        vm.send(onGroupRequired = { editor.pendingSendReview = vm.sendCautions(it, clock) }); runCurrent()
        val rejected = host.fake.operations("queue").single()
        assertFalse("acknowledgeGroup" in rejected)
        assertTrue(host.fake.outbox.isEmpty())
        val group = requireNotNull(editor.pendingSendReview)
        assertNotNull(group.group)
        val separate = vm.review()
        assertNull(separate.group)
        vm.send(confirmed = group, separate = separate.separate)
        vm.send(confirmed = separate)
        runCurrent()
        assertTrue(host.fake.outbox.isEmpty())
        vm.confirm(separate); runCurrent()
        assertFalse("acknowledgeGroup" in host.fake.operations("queueSeparately").single())
        assertEquals(1, host.fake.operations("queue").size)
        assertEquals(2, host.fake.outbox.values.single().separateCount)
    }

    @Test fun reducingToOneDirectRecipientClearsOnlyTheGroupWarning() = runTest {
        val (host, vm) = compose()
        vm.confirm(vm.review()); runCurrent()
        vm.sendUndo!!.perform(); runCurrent()
        val editor = vm.editor!!
        assertTrue(editor.draft.wasSeparate)
        val same = editor.draft.copy()
        assertEquals(editor.draft, same)
        assertFalse(same.wasSeparate)
        assertFalse("wasSeparate" in Json.encodeToJsonElement(editor.draft).jsonObject)
        editor.edit { copy(to = first, subject = "", bcc = "hidden@example.org") }
        assertNotNull(vm.sendCautions(editor.draft, clock)!!.group)
        editor.edit { copy(bcc = "") }
        val subject = vm.sendCautions(editor.draft, clock)!!
        assertNull(subject.group)
        assertEquals(listOf("No subject."), subject.messages)
        vm.confirm(subject); runCurrent()
        assertFalse("acknowledgeGroup" in host.fake.operations("queue").single())
        assertTrue(host.fake.calls.none { "wasSeparate" in it.toString() })
    }

    @Test fun aGroupReviewCannotSwitchBetweenQueueAndQueueAndDone() = runTest {
        val (host, vm) = compose()
        vm.closeEditor(save = false); runCurrent()
        val parent = host.fake.messages.first { it.accountId == "work" }
        val draft = Draft("reply", "work", parent.threadId, to = "$first, $second", subject = "Estimate",
            body = "Looks good.", revision = 1)
        host.fake.drafts[draft.id] = draft
        host.fake.previouslySeparate += "work" to draft.id
        vm.edit(DraftRow(draft.id, "work", NOW, draft.subject, draft.to, false)); runCurrent()
        val initial = requireNotNull(vm.sendCautions(vm.editor!!.draft, clock))
        vm.send(confirmed = initial, andDone = true); runCurrent()
        assertTrue(host.fake.operations("queueAndDone").isEmpty())
        val close = requireNotNull(vm.sendCautions(vm.editor!!.draft, clock, andDone = true))
        vm.send(confirmed = close); runCurrent()
        assertTrue(host.fake.operations("queue").isEmpty())
        vm.send(confirmed = close, andDone = true); runCurrent()
        val request = host.fake.operations("queueAndDone").single()
        assertEquals(JsonPrimitive(true), request["acknowledgeGroup"])
        assertEquals(JsonPrimitive(draft.revision), request["expectedRevision"])
    }

    @Test fun acknowledgmentCannotBeUsedWithAnUnreviewedRevisionOrIndividualCopies() = runTest {
        val (host, vm) = compose()
        val editor = vm.editor!!
        val draft = editor.draft
        for (revision in listOf(null, draft.revision - 1)) {
            assertEquals("invalid", runCatching {
                host.engine.queue(draft, editor.from, expectedRevision = revision, acknowledgeGroup = true)
            }.exceptionOrNull()?.code)
        }
        assertEquals("invalid", runCatching {
            host.engine.queue(draft, editor.from, draft.revision, separate = editor.separateSend, acknowledgeGroup = true)
        }.exceptionOrNull()?.code)
        assertTrue(host.fake.operations("queue").isEmpty() && host.fake.operations("queueSeparately").isEmpty())
    }

    @Test fun theReviewCannotAuthorizeAnotherModeAnotherRevisionOrChangedDeliveryOptions() = runTest {
        val (host, vm) = compose()
        val editor = vm.editor!!
        val initial = vm.review()
        vm.send(separate = initial.separate)
        vm.send(confirmed = initial)
        vm.send(confirmed = initial, andDone = true, separate = initial.separate)
        editor.tracking.requestReceipt(true); runCurrent()
        vm.confirm(initial); runCurrent()
        val second = vm.review()
        editor.edit { copy(subject = "New estimate") }
        vm.confirm(second)
        vm.send(confirmed = second, separate = second.separate)
        runCurrent()
        assertSame(editor, vm.editor)
        assertTrue(host.fake.operations("queueSeparately").isEmpty())
        assertTrue(host.fake.operations("queue").isEmpty() && host.fake.operations("queueAndDone").isEmpty())
    }

    @Test fun changedDeliveryRequiresANewReviewWithoutWritingOverTheOtherWindow() = runTest {
        val (host, vm) = compose()
        val seen = vm.review()
        host.fake.tracking.defaults["work"] = FakeTracking.Saved("https://images.example.org", true, true, false)
        vm.confirm(seen); runCurrent()
        assertTrue(host.fake.outbox.isEmpty())
        assertEquals(MailError("deliveryChanged").description, vm.notice?.text)
        assertTrue(host.fake.operations("tracking").none { it["action"] == JsonPrimitive("choose") })
        val fresh = vm.review()
        assertNotEquals(seen.separate, fresh.separate)
        vm.confirm(seen); runCurrent()
        assertEquals(1, host.fake.operations("queueSeparately").size)
        vm.confirm(fresh); runCurrent()
        val sent = host.fake.operations("queueSeparately").last()
        assertEquals(Json.parseToJsonElement("""{"origin":"https://images.example.org","pixel":true,"receipt":true,"spokeFooter":false}"""),
            sent["delivery"])
        assertEquals(2, host.fake.outbox.values.single().separateCount)
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun repliesWithTheWrongCopyCountCannotConfirmQueueOrChangeTime() = runTest {
        val (host, vm) = compose()
        val editor = vm.editor!!
        val separate = requireNotNull(editor.separateSend)
        val item = Outbox("work", editor.draft.id, "Estimate", NOW + 60, "queued", "initial", separateCount = 2)
        val result = Json.encodeToJsonElement(item.copy(ticket = "next", due = NOW + 120)).jsonObject
        for (count in listOf(null, 1, 3, 26)) {
            val answer = if (count == null) JsonObject(result - "separateCount")
                else JsonObject(result + ("separateCount" to JsonPrimitive(count)))
            host.fake.answers["queueSeparately"] = answer
            host.fake.answers["rescheduleSend"] = answer
            assertEquals("internal", runCatching {
                host.engine.queue(editor.draft, editor.from, separate = separate)
            }.exceptionOrNull()?.code)
            assertEquals("internal", runCatching { host.engine.rescheduleSend(item, NOW + 120) }.exceptionOrNull()?.code)
        }
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun providerMissingAtQueueRequiresExplicitSeparateReviewAgain() = runTest {
        val (host, vm) = compose()
        val editor = vm.editor!!
        editor.edit { copy(subject = "", body = "See attached.") }
        val review = vm.review()
        assertEquals(2, review.messages.size)
        host.fake.failures["queueSeparately"] = "draftMissing"
        vm.send(confirmed = review, separate = review.separate) { draft ->
            editor.pendingSendReview = vm.sendCautions(draft, clock, missingAtQueue = true, separate = editor.separateSend)
        }
        runCurrent()
        val updated = editor.pendingSendReview!!
        assertEquals(3, updated.messages.size)
        assertFalse(updated.acknowledgesMissing(editor))
        assertTrue(updated.acknowledgesMissing(editor, separate = updated.separate))
        assertFalse("acknowledgeMissing" in host.fake.operations("queueSeparately").single())
        host.fake.failures.clear()
        vm.confirm(updated); runCurrent()
        assertEquals(JsonPrimitive(true), host.fake.operations("queueSeparately").last()["acknowledgeMissing"])
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun oversizedOrInvalidCopiesStayEditableAndNeverFallBackToGroupSend() = runTest {
        val (host, vm) = compose()
        val editor = vm.editor!!
        for (code in listOf("tooLarge", "invalid")) {
            host.fake.failures["queueSeparately"] = code
            vm.confirm(vm.review()); runCurrent()
            assertSame(editor, vm.editor)
            assertTrue(editor.canStartWriting)
            assertTrue(host.fake.outbox.isEmpty())
            assertNull(vm.sendUndo)
            if (code == "tooLarge") assertTrue(vm.notice!!.text.contains("128 MiB"))
        }
        assertTrue(host.fake.operations("queue").isEmpty())
        assertEquals(2, host.fake.operations("queueSeparately").size)
    }

    @Test fun lostQueueReplyOpensOutboxWithoutASecondAttempt() = runTest {
        val (host, vm) = compose()
        host.fake.loseReply += "queueSeparately"
        vm.confirm(vm.review()); runCurrent()
        assertNull(vm.editor)
        assertEquals("Open Outbox", vm.notice?.action)
        assertNull(vm.sendUndo)
        assertEquals(1, host.fake.operations("queueSeparately").size)
        assertTrue(host.fake.operations("queue").isEmpty())
        assertEquals(2, host.fake.outbox.values.single().separateCount)
    }

    @Test fun scheduledCopiesKeepOneTicketUntilTheSendTimeChanges() = runTest {
        val (host, vm) = compose(UndoSend.Thirty)
        vm.editor!!.edit { copy(sendAt = NOW + 500, remindAt = NOW + 3600) }
        vm.confirm(vm.review()); runCurrent()
        val group = vm.outbox.single()
        assertEquals("Cancel all and edit", vm.sendUndo?.action)
        val request = host.fake.operations("queueSeparately").single()
        assertFalse("undoSeconds" in request)
        val draft = Json.decodeFromJsonElement<Draft>(request.getValue("draft"))
        assertEquals(NOW + 500, draft.sendAt)
        assertEquals(NOW + 3600, draft.remindAt)
        vm.reschedule(group, NOW + 900); runCurrent()
        val moved = vm.outbox.single()
        assertNotEquals(group.ticket, moved.ticket)
        assertEquals(2, moved.separateCount)
        assertEquals(NOW + 900, moved.due)
        vm.recover(group); runCurrent()
        assertTrue(host.fake.operations("cancelSend").isEmpty())
        vm.recover(moved); runCurrent()
        assertEquals(JsonPrimitive(moved.ticket), host.fake.operations("cancelSend").single()["ticket"])
        assertEquals(NOW + 900, vm.editor!!.draft.sendAt)
        assertEquals(NOW + 3600, vm.editor!!.draft.remindAt)
    }

    @Test fun heldGroupCanOnlyBeTakenBackWithTheCurrentTicketOrUncertainId() = runTest {
        val (host, vm) = compose()
        vm.confirm(vm.review()); runCurrent()
        val pending = vm.outbox.single()
        val id = pending.draftId
        val uncertain = UncertainSend("work", id, "delivery-id", replied = false)
        val held = pending.copy(state = "uncertain")
        host.fake.outbox[id] = held
        host.fake.issues["work"] = DeliveryIssues(emptyList(), listOf(uncertain), emptyList())
        vm.loadBoxes(); runCurrent()
        vm.recover(pending); vm.recover(held); vm.reschedule(pending, NOW + 500)
        vm.editAgain(uncertain.copy(internetId = "wrong"), held)
        vm.editAgain(uncertain, held.copy(ticket = "old"))
        runCurrent()
        assertTrue(host.fake.operations("abandon").isEmpty())
        assertTrue(host.fake.operations("cancelSend").isEmpty())
        assertTrue(host.fake.operations("rescheduleSend").isEmpty())
        host.fake.issues.clear()
        val failed = held.copy(state = "failed")
        host.fake.outbox[id] = failed
        vm.loadBoxes(); runCurrent()
        vm.editAgain(uncertain, held)
        vm.recover(failed); vm.recover(failed); runCurrent()
        assertNotNull(vm.editor!!.separateSend)
        assertTrue(host.fake.operations("abandon").isEmpty())
        assertEquals(JsonPrimitive(failed.ticket), host.fake.operations("cancelSend").single()["ticket"])
        assertTrue(host.fake.outbox.isEmpty())
        assertEquals(1, host.fake.operations("queueSeparately").size)
        assertTrue(host.fake.operations("queue").isEmpty())
    }

    @Test fun processingRetiresGroupActionsAndOnlyTheChosenCopyCanBeRecovered() = runTest {
        val (host, vm) = compose()
        vm.confirm(vm.review()); runCurrent()
        val group = vm.outbox.single()
        val undo = vm.sendUndo!!
        val copies = host.fake.split(group)
        host.fake.outbox[copies.first().draftId] = copies.first().copy(state = "sending")
        vm.loadBoxes(); runCurrent()
        assertNull(vm.sendUndo)
        assertEquals(2, vm.outbox.size)
        assertTrue(vm.outbox.all { it.separateCount == null })
        undo.perform(); vm.recover(group); vm.reschedule(group, NOW + 900); runCurrent()
        assertTrue(host.fake.operations("cancelSend").isEmpty() && host.fake.operations("rescheduleSend").isEmpty())
        vm.recover(copies.last()); runCurrent()
        assertEquals(second, vm.editor!!.draft.to)
        assertNull(vm.editor!!.separateSend)
        assertEquals(copies.first().draftId, host.fake.outbox.values.single().draftId)
        assertEquals(1, host.fake.operations("queueSeparately").size)
    }
}

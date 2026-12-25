package org.spoke.mail

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

/** Pairing, removal and consent without a screen. Every name, code and key is made up. */
@OptIn(ExperimentalCoroutinesApi::class)
class PairingTest {
    private class Fixture(scope: TestScope) {
        val host = scope.testHost()
        val fake = host.fake.install()
        val pairing = FakePairing(fake)
        val client = pairing.client
        val setup = PairingSetup(host, client, host.scope) { fake.accounts }
        val work = fake.accounts.first { it.id == "work" }
    }
    /** The page as someone finds it. */
    private fun TestScope.page(before: FakePairing.() -> Unit = { pair() }): Fixture {
        val f = Fixture(this)
        f.pairing.before()
        f.setup.presence.show()
        runCurrent()
        return f
    }
    /** Reads the code on the computer's screen, and returns what this phone then shows. */
    private fun TestScope.scan(setup: PairingSetup): DesktopPrompt {
        setup.scan(); setup.connect(INVITATION); runCurrent()
        assertEquals(PairingStep.Code, setup.step)
        return checkNotNull(setup.prompt)
    }
    private suspend fun refusal(ask: suspend () -> Unit) = try { ask(); null } catch (e: MailError) { e.code }
    private fun PairingTrouble?.tryAgain() = checkNotNull(checkNotNull(this).retry).invoke()

    // Commands

    @Test fun commandsHaveExactlyTheEnginesFields() = runTest {
        val f = Fixture(this)
        f.client.enable(); f.client.status(); f.client.poll(); f.client.reachability()
        val prompt = f.client.scan(INVITATION)
        f.client.decline(prompt)
        f.client.allowed(f.work); f.client.allow(f.work, true)
        f.pairing.pair()
        f.client.remove(STUDIO); f.client.disable()
        assertEquals(listOf(
            """{"op":"pairing","action":"enable"}""",
            """{"op":"pairing","action":"status"}""",
            """{"op":"pairing","action":"poll"}""",
            """{"op":"pairing","action":"reachability"}""",
            """{"op":"pairing","action":"scan","invitation":"$INVITATION"}""",
            """{"op":"pairing","action":"decline","promptId":"${prompt.promptId}"}""",
            """{"op":"pairing","action":"permission","accountId":"work"}""",
            """{"op":"pairing","action":"permission","accountId":"work","enabled":true}""",
            """{"op":"pairing","action":"remove","deviceId":"${STUDIO.id}"}""",
            """{"op":"pairing","action":"disable"}""",
        ), f.pairing.calls.map { it.toString() })
    }

    @Test fun impossibleAnswersAreRefused() = runTest {
        fun engine(json: String) = Pairing { Json.parseToJsonElement(json) }
        val mac = """{"id":"a1b2c3d4","name":"Computer","pairedAt":1,"lastSeen":null}"""
        assertNull(refusal { engine("""{"enabled":true,"devices":[$mac],"address":null}""").status() })
        assertEquals("internal", refusal { engine("""{"enabled":true,"devices":[$mac,$mac],"address":null}""").status() })
        assertEquals("internal", refusal { engine("""{"enabled":false,"devices":[$mac],"address":null}""").status() })
        assertEquals("internal", refusal { engine("""{"enabled":false,"devices":[],"address":null}""").enable() })
        assertEquals("internal", refusal { engine("null").status() })
        assertEquals("internal", refusal { engine("\"asleep\"").reachability() })
        assertEquals("internal", refusal {
            engine("""{"promptId":"p","kind":"phone","name":"Computer","code":"$PAIRING_CODE","replaces":null}""").scan(INVITATION)
        })
    }

    @Test fun realMailStopsBeforeTheEngine() = runTest {
        val f = Fixture(this)
        val real = f.work.copy(sample = false)
        val draft = Draft("draft", "work", "quote", to = "maya@paper.example")
        assertEquals("denied", refusal { f.client.allowed(real) })
        assertEquals("denied", refusal { f.client.allow(real, true) })
        assertEquals("denied", refusal { f.client.prepare(real, draft, "") })
        // One mailbox cannot ask about another one's draft.
        assertEquals("denied", refusal { f.client.prepare(f.work, draft.copy(accountId = "personal"), "") })
        assertTrue(f.pairing.calls.isEmpty())
    }

    @Test fun macsWithTheSameNameCanBeToldApart() {
        assertEquals("\u2068Studio Mac\u2069 (f60718)", STUDIO.label)
        assertNotEquals(STUDIO.label, TRAVEL.copy(name = STUDIO.name).label)
        // Neither ends up in a log by accident.
        assertEquals("PairedDevice", "$STUDIO")
    }

    @Test fun engineCodesAreExplained() {
        val both = "invalid tooLarge declined expired cancelled offline wrongDevice stale failed busy protocol unsupported locked storage " +
            "conflict unavailable"
        fun unexplained(more: String, words: Throwable.() -> String) =
            "$both $more".split(' ').filter { MailError(it).words() == MailError("internal").words() }
        assertEquals(emptyList<String>(), unexplained("address invitation") { pairingProblem() })
        assertEquals(emptyList<String>(), unexplained("denied notPaired replayed scope") { pairedWritingProblem() })
    }

    // The session

    @Test fun lastWindowToLeaveEndsTheSession() = runTest {
        val f = Fixture(this)
        f.pairing.pair()
        val windows = List(2) { PairingPresence(f.client, f.host.scope, {}) { f.client.status() } }
        windows.forEach { it.show() }; runCurrent()
        windows[0].hide(); runCurrent()
        assertTrue(f.pairing.session)
        assertTrue(f.pairing.asked("pause").isEmpty())
        windows[1].hide(); runCurrent()
        assertFalse(f.pairing.session)
        assertEquals(1, f.pairing.asked("pause").size)
    }

    @Test fun turningTheDeviceKeepsACode() = runTest {
        val f = page { enabled = true }
        val prompt = scan(f.setup)
        f.setup.presence.hide(turning = true); advanceTimeBy(1000); runCurrent()
        f.setup.presence.show(); advanceTimeBy(10_000); runCurrent()
        assertSame(prompt, f.setup.prompt)
        assertTrue(f.pairing.asked("pause").isEmpty())
        // A window that does not come back keeps nothing open.
        f.setup.presence.hide(turning = true); advanceTimeBy(5001); runCurrent()
        assertNull(f.setup.prompt)
        assertFalse(f.pairing.session)
    }

    @Test fun leavingSpokeEndsPairingAndClearsThePage() = runTest {
        val f = page { enabled = true }
        scan(f.setup)
        f.setup.presence.hide(); runCurrent()
        assertNull(f.setup.prompt)
        assertNull(f.setup.status)
        assertFalse(f.pairing.session)
        assertTrue(f.pairing.prompts.isEmpty())
        f.setup.presence.show(); runCurrent()
        assertEquals(PairingStep.Overview, f.setup.step)
        assertTrue(f.setup.trouble!!.text.startsWith("Pairing stopped when you left Spoke."))
    }

    @Test fun scanningGoesOnAfterTheCameraPermission() = runTest {
        val f = page { enabled = true }
        f.setup.scan()
        f.setup.presence.hide(); runCurrent()
        assertFalse(f.pairing.session)
        f.setup.presence.show(); runCurrent()
        assertEquals(PairingStep.Scanning, f.setup.step)
        assertNull(f.setup.trouble)
        f.setup.connect(INVITATION); runCurrent()
        assertEquals(PairingStep.Code, f.setup.step)
    }

    // Pairing with a computer

    @Test fun macIsPairedOnlyAfterBothSidesAgreed() = runTest {
        val f = page {}
        assertEquals(false, f.setup.status?.enabled)
        f.setup.scan()
        assertEquals(PairingStep.Overview, f.setup.step)
        f.setup.turnOn(); runCurrent()
        assertEquals(true, f.setup.status?.enabled)
        assertNull(f.setup.status?.device)

        val prompt = scan(f.setup)
        // The camera goes on reading the same code for a moment.
        f.setup.connect(INVITATION); runCurrent()
        assertEquals(1, f.pairing.asked("scan").size)
        assertEquals(PAIRING_CODE, prompt.code)
        assertTrue(f.pairing.asked("approveDesktop").isEmpty())

        f.setup.approve(prompt); f.setup.approve(prompt); advanceTimeBy(30_000); runCurrent()
        // The code stays in view until it was typed on the computer.
        assertEquals(PairingStep.Approving, f.setup.step)
        assertSame(prompt, f.setup.prompt)
        assertNull(f.pairing.device)
        f.pairing.typeCode(); runCurrent()
        assertEquals(PairingStep.Overview, f.setup.step)
        assertEquals(STUDIO, f.setup.status?.device)
        assertEquals(Reachability.online, f.setup.reach.answer)
        assertNull(f.setup.prompt)
        assertNull(f.setup.trouble)
        assertEquals(1, f.pairing.asked("approveDesktop").size)
        assertTrue(f.pairing.permitted.isEmpty())
    }

    @Test fun replacedMacStaysUntilTheNewOneIsPaired() = runTest {
        val f = page { pair(TRAVEL) }
        val prompt = scan(f.setup)
        assertEquals(TRAVEL, prompt.replaces)
        f.setup.approve(prompt); runCurrent()
        assertEquals(TRAVEL, f.pairing.device)
        f.pairing.typeCode(); runCurrent()
        assertEquals(STUDIO, f.pairing.device)
        assertEquals(STUDIO, f.setup.status?.device)
    }

    @Test fun codeClosesWhenThePromptIsGone() = runTest {
        val f = page { enabled = true }
        scan(f.setup)
        f.pairing.prompts.clear(); advanceTimeBy(1001); runCurrent()
        assertEquals(PairingStep.Overview, f.setup.step)
        assertNull(f.setup.prompt)
        assertEquals("Not paired. Your computer declined, or the two minutes ran out.", f.setup.trouble?.text)
    }

    @Test fun failedApprovalReadsWhatIsReallyPaired() = runTest {
        val f = page { pair(TRAVEL) }
        for ((code, text) in listOf("declined" to "Not paired. Your computer declined.", "expired" to "Not paired. The time ran out.")) {
            f.setup.approve(scan(f.setup)); runCurrent()
            val before = f.pairing.asked("status").size
            if (code == "declined") f.pairing.refusePairing(code) else advanceTimeBy(120_000)
            runCurrent()
            assertEquals(text, f.setup.trouble?.text)
            assertEquals(TRAVEL, f.setup.status?.device)
            assertEquals(before + 1, f.pairing.asked("status").size)
        }
    }

    @Test fun cancellingTellsTheMacWhileTheCodeIsShownOrTyped() = runTest {
        val f = page { enabled = true }
        scan(f.setup)
        assertTrue(f.setup.back()); runCurrent()
        assertTrue(f.pairing.prompts.isEmpty())
        f.setup.approve(scan(f.setup)); runCurrent()
        assertTrue(f.setup.back()); runCurrent()
        assertEquals(listOf("approveDesktop"), f.pairing.abandoned)
        assertEquals(2, f.pairing.asked("decline").size)
        assertTrue(f.pairing.prompts.isEmpty())
        assertNull(f.pairing.device)
        assertNull(f.setup.trouble)
        // With nothing left to stop, the page itself closes.
        assertFalse(f.setup.back())
    }

    @Test fun lateAnswerToACancelledScanIsDeclined() = runTest {
        val f = page { enabled = true; connection = CompletableDeferred() }
        f.setup.scan(); f.setup.connect(INVITATION); runCurrent()
        assertEquals(PairingStep.Connecting, f.setup.step)
        assertTrue(f.setup.back()); runCurrent()
        assertEquals(listOf("scan"), f.pairing.abandoned)
        assertEquals(1, f.pairing.asked("decline").size)
        assertTrue(f.pairing.prompts.isEmpty())
        // Otherwise this one would be refused.
        f.pairing.connection = null
        scan(f.setup)
    }

    @Test fun refusedCodeCanBeScannedAgain() = runTest {
        val f = page { enabled = true; failures["scan"] = "invitation" }
        f.setup.scan(); f.setup.connect(INVITATION); runCurrent()
        assertEquals(PairingStep.Overview, f.setup.step)
        assertEquals("This code no longer works. Show a new one on your computer.", f.setup.trouble?.text)
        f.pairing.failures.clear()
        scan(f.setup)
        assertNull(f.setup.trouble)
    }

    // Disconnecting

    @Test fun removalIsRepeatedUntilItIsStored() = runTest {
        val f = page { pair(); failures["remove"] = "storage" }
        f.setup.remove(STUDIO); runCurrent()
        assertNull(f.setup.status?.device)
        assertEquals(STUDIO, f.pairing.stored)
        assertTrue(f.setup.trouble!!.text.startsWith("The removal didn’t finish."))
        f.pairing.failures.clear()
        f.setup.trouble.tryAgain(); runCurrent()
        assertNull(f.pairing.stored)
        assertNull(f.setup.trouble)
        assertEquals(List(2) { STUDIO.id }, f.pairing.asked("remove").map { it.getValue("deviceId").jsonPrimitive.content })
    }

    @Test fun removalNeverHitsAMacThatTookItsPlace() = runTest {
        val f = page()
        f.pairing.pair(TRAVEL)
        f.setup.remove(STUDIO); runCurrent()
        assertEquals(TRAVEL, f.pairing.stored)
        assertEquals(TRAVEL, f.setup.status?.device)
        assertTrue(f.setup.trouble!!.text.endsWith("Nothing was removed."))
        assertNull(f.setup.trouble!!.retry)
    }

    @Test fun turningOffErasesTheMacAndEveryChoice() = runTest {
        val f = page { pair(); permitted += "work"; failures["disable"] = "storage" }
        assertEquals(setOf("work"), f.setup.allowed)
        f.setup.turnOff(); f.setup.turnOff(); runCurrent()
        assertEquals(1, f.pairing.asked("disable").size)
        assertEquals(false, f.setup.status?.enabled)
        assertTrue(f.setup.allowed.isEmpty() && f.pairing.permitted.isEmpty())
        assertTrue(f.setup.trouble!!.text.startsWith("Some pairing data is still on this phone."))
        f.pairing.failures.clear()
        f.setup.trouble.tryAgain(); runCurrent()
        assertNull(f.pairing.stored)
        assertNull(f.setup.trouble)
    }

    @Test fun changeFinishesAfterThePageCloses() = runTest {
        val f = page()
        f.setup.remove(STUDIO); f.setup.presence.hide(); runCurrent()
        assertNull(f.pairing.stored)
        assertNull(f.setup.status)
        assertFalse(f.pairing.session)
    }

    @Test fun pageFollowsAnotherWindowThatTurnsPairingOff() = runTest {
        val f = page()
        f.client.disable()
        advanceTimeBy(1001); runCurrent()
        assertEquals(false, f.setup.status?.enabled)

        val late = page()
        late.client.disable()
        // Nobody has told this page yet, and there is nothing left to change.
        late.setup.allow(late.work, true); runCurrent()
        late.setup.remove(STUDIO); runCurrent()
        assertTrue(late.pairing.permitted.isEmpty())
        assertEquals(false, late.setup.status?.enabled)
        assertNull(late.setup.trouble)
    }

    @Test fun unreadableDataCanBeErased() = runTest {
        val f = page { pair(); failures["status"] = "storage" }
        assertNull(f.setup.status)
        assertTrue(f.setup.trouble!!.reset)
        f.setup.turnOff(); runCurrent()
        assertNull(f.pairing.stored)
    }

    @Test fun lockedPhoneKeepsItsPairing() = runTest {
        val f = page { pair(); failures["status"] = "locked" }
        assertEquals("Unlock this phone, then try again.", f.setup.trouble?.text)
        assertFalse(f.setup.trouble!!.reset)
        f.pairing.failures.clear()
        f.setup.trouble.tryAgain(); runCurrent()
        assertEquals(STUDIO, f.setup.status?.device)
        assertNull(f.setup.trouble)
    }

    // Consent and reachability

    @Test fun eachMailboxIsAllowedByItself() = runTest {
        val f = page()
        assertTrue(f.setup.allowed.isEmpty())
        f.setup.allow(f.work, true); runCurrent()
        assertEquals(setOf("work"), f.pairing.permitted)
        assertEquals(setOf("work"), f.setup.allowed)
        f.setup.allow(f.work, false); runCurrent()
        assertTrue(f.pairing.permitted.isEmpty())
        assertTrue(f.setup.allowed.isEmpty())
        // Real mailboxes are not even listed.
        f.fake.accounts += f.work.copy(id = "real", sample = false)
        assertEquals(listOf("work", "personal"), f.setup.mailboxes.map { it.id })
    }

    @Test fun choiceThatWasNotSavedIsNotShownAsSaved() = runTest {
        val f = page()
        f.pairing.failures["permission"] = "storage"
        f.setup.allow(f.work, true); runCurrent()
        assertTrue(f.setup.allowed.isEmpty())
        assertEquals("This choice wasn’t saved. Try again.", f.setup.trouble?.text)
        f.pairing.failures.clear()
        f.setup.trouble.tryAgain(); runCurrent()
        assertEquals(setOf("work"), f.setup.allowed)
        assertNull(f.setup.trouble)
    }

    @Test fun lateAnswerNeverReplacesANewerChoice() = runTest {
        val f = Fixture(this)
        f.pairing.pair()
        val held = CompletableDeferred<Unit>()
        var hold = false
        val setup = PairingSetup(f.host, Pairing { command ->
            val wait = hold && command["action"] == JsonPrimitive("permission")
            if (wait) hold = false
            f.pairing.answer(command).also { if (wait) held.await() }
        }, f.host.scope) { f.fake.accounts }
        setup.presence.show(); runCurrent()
        setup.approve(scan(setup)); runCurrent()
        // What is read after this failure takes a while to arrive.
        hold = true
        f.pairing.refusePairing("declined"); runCurrent()
        setup.allow(f.work, true); runCurrent()
        assertEquals(setOf("work"), setup.allowed)
        held.complete(Unit); runCurrent()
        assertEquals(setOf("work"), setup.allowed)
    }

    @Test fun macIsAskedOnceWhetherItAnswers() = runTest {
        val f = page()
        advanceTimeBy(5000); runCurrent()
        assertEquals(Reachability.online, f.setup.reach.answer)
        assertEquals(1, f.pairing.asked("reachability").size)
        f.pairing.reachability = Reachability.offline
        f.setup.reach.ask(); f.setup.reach.ask(); runCurrent()
        assertEquals(Reachability.offline, f.setup.reach.answer)
        assertEquals(2, f.pairing.asked("reachability").size)
        f.setup.presence.hide(); runCurrent()
        assertNull(f.setup.reach.answer)
    }
}

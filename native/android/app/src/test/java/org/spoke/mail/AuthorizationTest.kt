package org.spoke.mail

import com.google.android.gms.common.ConnectionResult
import com.google.android.gms.common.api.ApiException
import com.google.android.gms.common.api.CommonStatusCodes
import com.google.android.gms.common.api.Status as GoogleStatus
import com.microsoft.identity.client.exception.MsalClientException
import com.microsoft.identity.client.exception.MsalServiceException
import com.microsoft.identity.client.exception.MsalUiRequiredException
import com.microsoft.identity.client.exception.MsalUserCancelException
import java.io.IOException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancel
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class AuthorizationTest {
    private val graph = Provider.graph
    /** A connected Microsoft mailbox named "work" whose sign-in the library keeps as "w". */
    private fun TestScope.connected() = testHost().apply {
        fake.accounts += Account("work", graph, "work@example.org", "Work", emptyList(), "", false)
        ledger.microsoft.secrets["work"] = "w"; microsoft.kept += "w"
    }
    /** The person finishes signing in and the library stores the result under [identifier]. */
    private fun TestHost.signsIn(token: String, identifier: String) { microsoft.asking = { microsoft.kept += identifier; Grant(token, identifier) } }
    private suspend fun TestHost.connect(provider: Provider = graph, expected: Account? = null) =
        auth.connect(engine, provider, expected) { late -> asking(this, late) }
    private suspend fun asking(library: SignIn, late: () -> Unit) = (library as FakeSignIn).asking(late)
    private suspend fun code(action: suspend () -> Unit) = try { action(); null } catch (e: MailError) { e.code }
    /** The same storage after the app was stopped and started again. */
    private fun TestScope.restarted(host: TestHost) = Authorization(host.ledger,
        mapOf(Provider.gmail to host.google, graph to host.microsoft), host.scope, StandardTestDispatcher(testScheduler))

    @Test fun acceptedSignInIsBoundToItsMailbox() = runTest {
        val host = testHost()
        host.signsIn("work", "w")
        assertEquals("work", host.connect().id)
        assertEquals(mapOf("work" to "w"), host.ledger.microsoft.secrets)
        assertEquals(listOf("w"), host.microsoft.kept)
        assertEquals(Cleanup(), host.ledger.debts)
    }

    @Test fun failedBindingRollsBackOnlyNewMailboxes() = runTest {
        for (id in listOf("personal", "work")) {
            val host = connected()
            val original = host.fake.accounts.single()
            host.microsoft.asking = {
                // Recording cleanup succeeded. Only now does storage become unwritable.
                host.ledger.writable = false
                host.microsoft.kept += "p"
                Grant(id, "p")
            }
            assertEquals("storage", code { host.connect() })
            assertEquals(listOf(original), host.fake.accounts)
            assertEquals(mapOf("work" to "w"), host.ledger.microsoft.secrets)
            assertEquals(if (id == "personal") 1 else 0, host.fake.operations("remove").size)
            host.ledger.writable = true
            assertTrue(restarted(host).settle(host.engine))
            assertEquals(listOf("w"), host.microsoft.kept)
        }
    }

    @Test fun failedPasswordSaveKeepsExistingMailAndPasswords() = runTest {
        for (existing in listOf(false, true)) {
            val host = connected()
            if (existing) host.atServers()
            val accounts = host.fake.accounts.toList()
            val passwords = host.ledger.passwords.secrets.toMap()
            host.ledger.writable = false
            assertEquals("storage", code { host.auth.connect(host.engine, FASTMAIL, host.fake.accepted) })
            assertEquals(accounts, host.fake.accounts)
            assertEquals(passwords, host.ledger.passwords.secrets)
            assertEquals(if (existing) 0 else 1, host.fake.operations("remove").size)
            assertTrue(host.fake.operations("resumeStandard").isEmpty())
        }
    }

    private fun TestHost.blockedMailbox() = atServers().also {
        ledger.passwords.write(it.id, ServerPasswords("old-incoming", "old-outgoing").vaultRecord())
        fake.refused += it.id
        fake.accepted = "new-incoming"
        fake.smtpPassword = "new-outgoing"
    }

    @Test fun cancellationBeforeSaveAndFailedSaveLeaveBothOldPasswordsBlocked() = runTest {
        for (cancelBeforeSave in listOf(true, false)) {
            val host = testHost()
            val account = host.blockedMailbox()
            val old = host.ledger.passwords.read(account.id)
            if (cancelBeforeSave) {
                val attempt = launch {
                    val engine = this@runTest.interrupted(host, "prepareStandard") { cancel() }
                    host.auth.connect(engine, FASTMAIL, host.fake.accepted, account, host.fake.smtpPassword)
                }
                attempt.join()
                assertTrue(attempt.isCancelled)
            } else {
                // A receipt still protects the mailbox if the initial list missed it.
                host.fake.answers["accounts"] = JsonArray(emptyList())
                host.ledger.writable = false
                assertEquals("storage", code {
                    host.auth.connect(host.engine, FASTMAIL, host.fake.accepted, outgoingPassword = host.fake.smtpPassword)
                })
                host.fake.answers.remove("accounts")
            }
            assertEquals(listOf(account), host.fake.accounts)
            assertEquals(old, host.ledger.passwords.read(account.id))
            assertTrue(host.fake.operations("resumeStandard").isEmpty())
            assertTrue(host.fake.operations("remove").isEmpty())
            assertEquals(setOf(account.id), host.fake.refused)
            assertEquals("appPassword", code { host.auth.refresh(host.engine, account, background = true) })
            assertEquals(0, host.fake.standardSyncLogins)
        }
    }

    @Test fun cancellationWhileCheckingTheSavedRecordStopsBeforeReplacement() = runTest {
        val host = testHost()
        val account = host.blockedMailbox()
        val old = host.ledger.passwords.read(account.id)
        val attempt = launch {
            val ledger = object : Ledger by host.ledger {
                override val passwords = object : Shelf by host.ledger.passwords {
                    override fun ids() = host.ledger.passwords.ids().also { cancel() }
                }
            }
            val auth = Authorization(ledger, emptyMap(), host.scope, StandardTestDispatcher(testScheduler))
            auth.connect(host.engine, FASTMAIL, host.fake.accepted, account, host.fake.smtpPassword)
        }
        attempt.join()
        assertTrue(attempt.isCancelled)
        assertEquals(old, host.ledger.passwords.read(account.id))
        assertTrue(host.fake.operations("resumeStandard").isEmpty())
        assertEquals(setOf(account.id), host.fake.refused)
    }

    @Test fun addAccountResumesAnExistingMailboxOnlyAfterSavingEvenIfCancelledAtCommit() = runTest {
        for (cancelAtCommit in listOf(false, true)) {
            val host = testHost()
            val account = host.blockedMailbox()
            val replacement = ServerPasswords(host.fake.accepted, host.fake.smtpPassword).vaultRecord()
            val attempt = launch {
                host.ledger.passwords.afterWrite = {
                    assertEquals(replacement, host.ledger.passwords.read(account.id))
                    assertTrue(host.fake.operations("resumeStandard").isEmpty())
                    assertEquals(setOf(account.id), host.fake.refused)
                    if (cancelAtCommit) cancel()
                }
                val result = host.auth.connect(host.engine, FASTMAIL, host.fake.accepted, outgoingPassword = host.fake.smtpPassword)
                assertEquals(account, result)
            }
            attempt.join()
            assertEquals(cancelAtCommit, attempt.isCancelled)
            assertFalse("expectedId" in host.fake.operations("prepareStandard").single())
            assertEquals(JsonPrimitive(account.id), host.fake.operations("resumeStandard").single()["accountId"])
            assertEquals(listOf(account), host.fake.accounts)
            assertEquals(replacement, host.ledger.passwords.read(account.id))
            assertTrue(host.fake.refused.isEmpty())
            restarted(host).refresh(host.engine, account, background = true)
            assertEquals(1, host.fake.standardSyncLogins)
        }
    }

    @Test fun failedResumeKeepsTheReplacementAndRetryUsesANewReceipt() = runTest {
        for (lostReply in listOf(false, true)) {
            val host = testHost()
            val account = host.blockedMailbox()
            if (lostReply) host.fake.loseReply += "resumeStandard" else host.fake.failures["resumeStandard"] = "storage"
            assertEquals("storage", code {
                host.auth.connect(host.engine, FASTMAIL, host.fake.accepted, account, host.fake.smtpPassword)
            })
            assertEquals(listOf(account), host.fake.accounts)
            assertTrue(host.fake.operations("remove").isEmpty())
            assertEquals(ServerPasswords(host.fake.accepted, host.fake.smtpPassword).vaultRecord(), host.ledger.passwords.read(account.id))
            assertEquals(!lostReply, account.id in host.fake.refused)
            host.fake.failures.clear()
            assertEquals(account, restarted(host).connect(host.engine, FASTMAIL, null, account))
            assertTrue(host.fake.refused.isEmpty())
            val receipts = host.fake.operations("resumeStandard").map { it.getValue("receipt") }
            assertEquals(2, receipts.size)
            assertNotEquals(receipts.first(), receipts.last())
        }
    }

    @Test fun cancellationAfterResumingAMailboxKeepsItsFirstPassword() = runTest {
        val host = testHost()
        val account = host.blockedMailbox()
        host.ledger.passwords.secrets.clear()
        val attempt = launch {
            val engine = this@runTest.interrupted(host, "resumeStandard") { cancel() }
            host.auth.connect(engine, FASTMAIL, host.fake.accepted, account, host.fake.smtpPassword)
        }
        attempt.join()
        assertTrue(attempt.isCancelled)
        assertTrue(host.fake.refused.isEmpty())
        assertEquals(ServerPasswords(host.fake.accepted, host.fake.smtpPassword).vaultRecord(),
            host.ledger.passwords.read(account.id))
        restarted(host).refresh(host.engine, account, background = true)
        assertEquals(1, host.fake.standardSyncLogins)
    }

    @Test fun failedResumeOfAnOrphanRollsBackOnlyItsFirstPassword() = runTest {
        val host = testHost()
        val account = host.blockedMailbox()
        host.ledger.passwords.secrets.clear()
        host.fake.failures["resumeStandard"] = "conflict"
        assertEquals("conflict", code {
            host.auth.connect(host.engine, FASTMAIL, host.fake.accepted, account, host.fake.smtpPassword)
        })
        assertTrue(host.ledger.passwords.ids().isEmpty())
        assertEquals(listOf(account), host.fake.accounts)
        assertEquals(setOf(account.id), host.fake.refused)
        assertTrue(host.fake.operations("remove").isEmpty())
    }

    /** Interrupt JNI after committing, before it can return the new ID. */
    private fun TestScope.interrupted(host: TestHost, op: String, interrupt: () -> Unit): Engine {
        val bridge = object : Bridge by host.fake {
            override fun call(handle: Long, requestId: Long, json: String): String {
                val result = host.fake.call(handle, requestId, json)
                if (host.fake.calls.last().getValue("op").jsonPrimitive.content == op) interrupt()
                return result
            }
        }
        return Engine(bridge, 1, StandardTestDispatcher(testScheduler))
    }

    @Test fun cancellationWithALostResultRemovesOnlyTheNewMailbox() = runTest {
        for (provider in listOf(Provider.gmail, graph, Provider.imap)) {
            val host = connected()
            val original = host.fake.accounts.single()
            val attempt = launch {
                val op = if (provider.standard) "prepareStandard" else "connect"
                val engine = this@runTest.interrupted(host, op) { cancel() }
                if (provider.standard) host.auth.connect(engine, FASTMAIL, host.fake.accepted)
                else host.auth.connect(engine, provider) {
                    if (provider == graph) host.microsoft.kept += "p"
                    Grant("personal", "p")
                }
            }
            attempt.join()
            assertTrue(attempt.isCancelled)
            assertEquals(listOf(original), host.fake.accounts)
            assertFalse(host.fake.operations("remove").single().getValue("discardUnsent").jsonPrimitive.boolean)
            assertTrue(host.ledger.passwords.secrets.isEmpty())
            assertEquals(mapOf("work" to "w"), host.ledger.microsoft.secrets)
            assertEquals(listOf("w"), host.microsoft.kept)
            assertEquals(Cleanup(), host.ledger.debts)
        }
    }

    @Test fun interruptedEnrollmentNeverDiscardsUnsentMail() = runTest {
        val host = connected()
        val attempt = launch {
            val engine = this@runTest.interrupted(host, "connect") {
                host.fake.drafts["draft"] = Draft("draft", "personal")
                cancel()
            }
            host.auth.connect(engine, Provider.gmail) { Grant("personal") }
        }
        attempt.join()
        assertTrue(attempt.isCancelled)
        assertFalse(host.fake.operations("remove").single().getValue("discardUnsent").jsonPrimitive.boolean)
        assertEquals(listOf("work", "personal"), host.fake.accounts.map { it.id })
        assertEquals("personal", host.fake.drafts.getValue("draft").accountId)
    }

    @Test fun interruptedReconnectDoesNotRemoveTheExistingAccount() = runTest {
        val host = connected()
        val original = host.fake.accounts.single()
        val attempt = launch {
            val engine = this@runTest.interrupted(host, "connect") { cancel() }
            host.auth.connect(engine, graph, original) { Grant("work", "w") }
        }
        attempt.join()
        assertTrue(attempt.isCancelled)
        assertTrue(host.fake.operations("remove").isEmpty())
        assertEquals(listOf(original), host.fake.accounts)
        assertEquals(mapOf("work" to "w"), host.ledger.microsoft.secrets)
        assertEquals(listOf("w"), host.microsoft.kept)
    }

    @Test fun cancellationAfterSavingTheNewBindingCleansItUpToo() = runTest {
        val host = connected()
        host.microsoft.kept += "unused"
        host.signsIn("personal", "p")
        val attempt = launch {
            host.microsoft.clearing = {
                if (it == "unused") {
                    assertEquals("p", host.ledger.microsoft.secrets["personal"])
                    cancel()
                }
            }
            host.connect()
        }
        attempt.join()
        assertTrue(attempt.isCancelled)
        assertEquals("work", host.fake.accounts.single().id)
        assertEquals(mapOf("work" to "w"), host.ledger.microsoft.secrets)
        assertEquals(listOf("w"), host.microsoft.kept)
        assertEquals(Cleanup(), host.ledger.debts)
    }

    @Test fun rejectedPermissionsLeaveNoSignInBehind() = runTest {
        val host = connected()
        host.microsoft.asking = { host.microsoft.kept += "new"; throw MailError("denied") }
        assertEquals("denied", code { host.connect() })
        assertEquals(listOf("w"), host.microsoft.kept)
        assertEquals(Cleanup(), host.ledger.debts)
    }

    @Test fun signingInWithAnotherAccountKeepsTheOriginalOne() = runTest {
        val host = connected()
        host.signsIn("someone-else", "x")
        assertEquals("otherAccount", code { host.connect(expected = host.fake.accounts.single()) })
        assertEquals(listOf("w"), host.microsoft.kept)
        assertEquals(mapOf("work" to "w"), host.ledger.microsoft.secrets)
    }

    @Test fun signInThatCompletesAfterCancelingIsCleared() = runTest {
        val host = connected()
        val browser = CompletableDeferred<() -> Unit>()
        host.microsoft.asking = { late -> browser.complete(late); CompletableDeferred<Grant>().await() }
        val attempt = launch { host.connect() }
        val late = browser.await()
        attempt.cancelAndJoin()
        host.microsoft.kept += "new"
        late(); runCurrent()
        assertEquals(listOf("w"), host.microsoft.kept)
        assertEquals(Cleanup(), host.ledger.debts)
    }

    @Test fun cleanupThatFailsIsFinishedAfterRestart() = runTest {
        val host = connected()
        host.microsoft.asking = { host.microsoft.kept += "new"; throw MailError("denied") }
        host.microsoft.clearing = { throw MailError("offline") }
        assertEquals("denied", code { host.connect() })
        assertTrue(host.ledger.debts.microsoft)
        assertEquals(listOf("w", "new"), host.microsoft.kept)

        host.microsoft.clearing = {}
        assertTrue(restarted(host).settle(host.engine))
        assertEquals(listOf("w"), host.microsoft.kept)
        assertEquals(Cleanup(), host.ledger.debts)
    }

    @Test fun signInNeverOpensIfItsCleanupCannotBeRecorded() = runTest {
        val host = connected()
        var opened = false
        host.microsoft.asking = { opened = true; Grant("work", "w") }
        host.ledger.writable = false
        assertEquals("storage", code { host.connect() })
        assertFalse(opened)
    }

    @Test fun openSignInIsNotMistakenForAnUnusedOne() = runTest {
        val host = connected()
        val answer = CompletableDeferred<Grant>()
        host.microsoft.asking = { host.microsoft.kept += "p"; answer.await() }
        val attempt = launch { host.connect() }
        runCurrent()
        assertFalse(host.auth.settle(host.engine))
        assertEquals(listOf("w", "p"), host.microsoft.kept)
        answer.complete(Grant("personal", "p")); attempt.join()
        assertEquals(mapOf("work" to "w", "personal" to "p"), host.ledger.microsoft.secrets)
        assertEquals(listOf("w", "p"), host.microsoft.kept)
    }

    @Test fun unreadableBindingStopsCleanupInsteadOfSigningSomeoneOut() = runTest {
        val host = connected()
        host.ledger.microsoft.unreadable += "work"
        host.ledger.debts = Cleanup(microsoft = true)
        assertFalse(host.auth.settle(host.engine))
        assertEquals(listOf("w"), host.microsoft.kept)
        assertTrue(host.ledger.debts.microsoft)
    }

    @Test fun removalClearsTheMailboxItsBindingAndItsSignIn() = runTest {
        val host = connected()
        assertTrue(host.auth.remove(host.engine, host.fake.accounts.single(), discardUnsent = false))
        assertTrue(host.fake.accounts.isEmpty() && host.ledger.microsoft.secrets.isEmpty() && host.microsoft.kept.isEmpty())
        assertEquals(Cleanup(), host.ledger.debts)
    }

    @Test fun interruptedRemovalIsOnRecordAndFinishedAfterRestart() = runTest {
        val host = connected()
        host.microsoft.clearing = { throw MailError("offline") }
        assertFalse(host.auth.remove(host.engine, host.fake.accounts.single(), discardUnsent = false))
        assertEquals(listOf("w"), host.microsoft.kept)
        assertTrue(host.ledger.debts.microsoft)

        host.microsoft.clearing = {}
        assertTrue(restarted(host).settle(host.engine))
        assertTrue(host.microsoft.kept.isEmpty())
        assertEquals(Cleanup(), host.ledger.debts)
    }

    @Test fun declinedRemovalKeepsTheSignIn() = runTest {
        val host = connected()
        host.fake.drafts["d"] = Draft("d", "work")
        assertEquals("unsent", code { host.auth.remove(host.engine, host.fake.accounts.single(), discardUnsent = false) })
        host.auth.settle(host.engine)
        assertEquals(listOf("w"), host.microsoft.kept)
        assertEquals(mapOf("work" to "w"), host.ledger.microsoft.secrets)
        assertEquals("w", host.microsoft.silent(host.ledger.microsoft.read("work")).identifier)
    }

    @Test fun googleRemovalAndLegacyCleanupAreLocalOnly() = runTest {
        val host = testHost()
        val account = Account("home", Provider.gmail, "home@example.org", "Home", emptyList(), "", false)
        host.fake.accounts += account
        host.google.clearing = { fail("Google cleanup must not contact the provider") }
        host.ledger.writable = false
        assertTrue(host.auth.remove(host.engine, account, discardUnsent = false))
        assertTrue(host.fake.accounts.isEmpty())
        host.ledger.writable = true
        host.ledger.debts = Cleanup(google = setOf(account.email))
        assertTrue(restarted(host).settle(host.engine))
        assertEquals(Cleanup(), host.ledger.debts)
        assertTrue(host.google.refused.isEmpty())
    }

    @Test fun syncUsesOnlyTheSignInBoundToTheMailbox() = runTest {
        val host = connected()
        host.auth.refresh(host.engine, host.fake.accounts.single())
        host.ledger.microsoft.unreadable += "work"
        assertEquals("unauthorized", code { host.auth.refresh(host.engine, host.fake.accounts.single()) })
        assertEquals(1, host.fake.operations("sync").size)
    }

    @Test fun refusedTokenIsDroppedSoTryingAgainGetsAnotherOne() = runTest {
        val host = testHost()
        val account = Account("home", Provider.gmail, "home@example.org", "Home", emptyList(), "", false)
        host.fake.accounts += account
        host.google.asking = { Grant("home") }
        for ((failure, dropped) in listOf("unauthorized" to listOf("home", "token"), "denied" to listOf("home", "token"), "offline" to emptyList())) {
            for (op in listOf("connect", "sync")) host.fake.failures[op] = failure
            host.google.refused.clear()
            assertEquals(failure, code { host.connect(Provider.gmail, account) })
            assertEquals(failure, code { host.auth.refresh(host.engine, account) })
            assertEquals(dropped, host.google.refused)
        }
        host.fake.failures.clear()
        host.google.refused.clear()
        assertEquals("home", host.connect(Provider.gmail, account).id)
        host.auth.refresh(host.engine, account)
        assertTrue(host.google.refused.isEmpty())
    }

    @Test fun backgroundWorkFinishesCleanupAndOnlyRetriesWhatWaitingCanFix() = runTest {
        val host = connected()
        host.ledger.debts = Cleanup(microsoft = true)
        host.microsoft.kept += "abandoned"
        assertFalse(host.catchUp(sample = false))
        assertEquals(listOf("w"), host.microsoft.kept)
        host.fake.failures["backgroundSync"] = "unauthorized"
        assertFalse(host.catchUp(sample = false))
        host.fake.failures["backgroundSync"] = "wrongAccount"
        assertEquals("otherAccount", code { host.auth.refresh(host.engine, host.fake.accounts.single(), background = true) })
        assertFalse(host.catchUp(sample = false))
        host.fake.failures["backgroundSync"] = "offline"
        assertTrue(host.catchUp(sample = false))
    }

    @Test fun appPasswordIsStoredOnlyOnceBothServersAcceptIt() = runTest {
        val host = testHost()
        assertEquals("unauthorized", code { host.auth.connect(host.engine, FASTMAIL, "wrong") })
        assertTrue(host.ledger.passwords.secrets.isEmpty() && host.fake.accounts.isEmpty())
        val account = host.auth.connect(host.engine, FASTMAIL, "abcd-efgh")
        assertTrue(host.fake.operations("resumeStandard").isEmpty())
        assertEquals(mapOf(account.id to "abcd-efgh"), host.ledger.passwords.secrets)
        assertTrue(host.ledger.microsoft.secrets.isEmpty())
        // A refused replacement leaves the working one alone.
        assertEquals("unauthorized", code { host.auth.connect(host.engine, FASTMAIL, "wrong", account) })
        assertEquals(mapOf(account.id to "abcd-efgh"), host.ledger.passwords.secrets)
        // The stored one can be tried again after the servers refused it for a while.
        host.fake.refused += account.id
        assertEquals(account.id, host.auth.connect(host.engine, FASTMAIL, null, account).id)
        assertTrue(host.fake.refused.isEmpty())
    }

    @Test fun separatePasswordsSurviveRestartAndOnlyIncomingIsUsedForReading() = runTest {
        val host = testHost()
        val account = host.atServers()
        val calls = mutableListOf<JsonObject>()
        val bridge = object : Bridge by host.fake {
            override fun call(handle: Long, requestId: Long, json: String): String {
                val request = Json.parseToJsonElement(json).jsonObject
                val data = when (request.getValue("op").jsonPrimitive.content) {
                    "prepareStandard" -> Json.encodeToString(Enrollment.serializer(), Enrollment(account, "verified"))
                    "resumeStandard" -> return """{"ok":true,"data":null}"""
                    "syncStandard", "checkReplies", "loadMessage" -> """{"more":false,"changed":0}"""
                    else -> return host.fake.call(handle, requestId, json)
                }
                calls += request
                return """{"ok":true,"data":$data}"""
            }
        }
        val engine = Engine(bridge, 1, StandardTestDispatcher(testScheduler))
        val incoming = " read \"📬\" "
        val outgoing = " send \\ ⛵ "
        host.auth.connect(engine, FASTMAIL, incoming, account, outgoing)
        val record = host.ledger.passwords.secrets.getValue(account.id)
        assertTrue(record.startsWith('\n'))
        assertEquals(setOf(account.id), host.ledger.passwords.ids())
        val restored = restarted(host)
        restored.connect(engine, FASTMAIL, null, account)
        restored.refresh(engine, account)
        restored.refresh(engine, account, background = true)
        assertEquals(listOf("prepareStandard", "prepareStandard", "syncStandard", "syncStandard"),
            calls.map { it.getValue("op").jsonPrimitive.content })
        val pair = buildJsonObject { put("incoming", incoming); put("outgoing", outgoing) }
        calls.forEach { assertEquals(pair, it["appPassword"]) }
        assertEquals(listOf(false, true), calls.takeLast(2).map { it.getValue("background").jsonPrimitive.boolean })

        calls.clear()
        val message = Message(account.id, "message", "thread", from = "", senderName = "", to = emptyList(), cc = emptyList(),
            subject = "", body = "", at = 1, unread = true, starred = false, folder = "inbox",
            labels = listOf("spoke:body-unavailable"), attachments = emptyList(), revision = "r1")
        restored.checkReplies(engine, account) { true }
        restored.loadMessage(engine, account, message) { true }
        assertEquals(listOf("checkReplies", "loadMessage"), calls.map { it.getValue("op").jsonPrimitive.content })
        val fields = setOf("op", "accountId", "appPassword")
        assertEquals(fields, calls.first().keys)
        assertEquals(fields + setOf("threadId", "messageId", "messageRevision"), calls.last().keys)
        calls.forEach { assertEquals(JsonPrimitive(incoming), it["appPassword"]) }

        host.ledger.writable = false
        assertEquals("storage", code { restored.connect(engine, FASTMAIL, "new", account, "other") })
        assertEquals(record, host.ledger.passwords.read(account.id))
        host.ledger.writable = true
        assertTrue(restored.remove(engine, account, discardUnsent = false))
        assertTrue(host.ledger.passwords.ids().isEmpty())
    }

    @Test fun savedModeUsesOnlyTheRecordMarkerEvenForDamagedOrEqualPairs() = runTest {
        val host = testHost()
        val account = host.atServers()
        assertEquals(false, host.auth.savedSmtpMode(account.id))
        val equal = ServerPasswords("same", "same").vaultRecord()
        for (record in listOf(equal, equal.dropLast(1), "\n", "\nunknown")) {
            host.ledger.passwords.write(account.id, record)
            assertEquals(true, host.auth.savedSmtpMode(account.id))
        }
        host.ledger.passwords.unreadable += account.id
        assertNull(host.auth.savedSmtpMode(account.id))
    }

    @Test fun savedRetryRejectsAChangedPasswordModeBeforeContactingEitherServer() = runTest {
        val host = testHost()
        val account = host.atServers()
        assertEquals("appPassword", code { host.auth.connect(host.engine, FASTMAIL, null, account, retrySeparate = true) })
        host.ledger.passwords.write(account.id, ServerPasswords("read", "send").vaultRecord())
        assertEquals("appPassword", code { host.auth.connect(host.engine, FASTMAIL, null, account, retrySeparate = false) })
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
    }

    @Test fun invalidPasswordsAndForgedRecordsNeverReachTheEngine() = runTest {
        val host = testHost()
        val account = host.atServers()
        val pair = ServerPasswords("receive", "submit")
        val record = pair.vaultRecord()
        assertEquals("ServerPasswords(<redacted>)", pair.toString())
        ServerPasswords("x".repeat(1024), "é".repeat(512))
        for (value in listOf("", "  ", "a\u0000b", "a\u009fb", "\tword", "bad\r", "\uD800", record,
            "x".repeat(1025), "é".repeat(513))) {
            assertEquals("appPassword", code { host.auth.connect(host.engine, FASTMAIL, value, account) })
            assertEquals("appPassword", code { host.auth.connect(host.engine, FASTMAIL, value, account, "ok") })
            assertEquals("appPassword", code { host.auth.connect(host.engine, FASTMAIL, "ok", account, value) })
        }
        assertEquals("appPassword", code { host.auth.connect(host.engine, FASTMAIL, null, account, "submit") })
        assertEquals(host.fake.accepted, host.ledger.passwords.read(account.id))
        for (damaged in listOf("", "  ", "bad\u0000", record.dropLast(1), record.drop(1), record + "extra\n",
            record.replace("v1", "v2"), record.replace("receive", " "), record.replace("submit", "bad\r"))) {
            host.ledger.passwords.write(account.id, damaged)
            assertEquals("appPassword", code { host.auth.connect(host.engine, FASTMAIL, null, account) })
            assertEquals("appPassword", code { host.auth.refresh(host.engine, account, background = true) })
            assertEquals("appPassword", code { host.auth.checkReplies(host.engine, account) { true } })
            assertEquals(damaged, host.ledger.passwords.read(account.id))
        }
        for (op in listOf("prepareStandard", "syncStandard", "checkReplies")) assertTrue(host.fake.operations(op).isEmpty())
    }

    @Test fun mailServersOnlyEverGetTheirOwnAppPassword() = runTest {
        val host = connected()
        val account = host.atServers()
        host.auth.refresh(host.engine, account)
        host.auth.refresh(host.engine, account, background = true)
        assertEquals(listOf(false, true), host.fake.operations("syncStandard").map { it.getValue("background").jsonPrimitive.boolean })
        assertEquals("wrongAccount", code { host.auth.search(host.engine, account, "invoice") })
        host.ledger.microsoft.secrets[account.id] = "w"
        host.ledger.passwords.unreadable += account.id
        assertEquals("appPassword", code { host.auth.refresh(host.engine, account) })
        assertEquals(2, host.fake.operations("syncStandard").size)
        for (op in listOf("sync", "backgroundSync", "remoteSearch")) assertTrue(host.fake.operations(op).isEmpty())
    }

    @Test fun backgroundWorkDoesNotRetryARefusedAppPassword() = runTest {
        val host = testHost()
        host.atServers()
        host.fake.accepted = "a newer one"
        assertFalse(host.catchUp(sample = false))
        host.fake.failures["syncStandard"] = "offline"
        assertTrue(host.catchUp(sample = false))
    }

    @Test fun removalDeletesTheAppPasswordEvenAfterAnInterruption() = runTest {
        val host = connected()
        val account = host.atServers()
        host.fake.drafts["d"] = Draft("d", account.id)
        assertEquals("unsent", code { host.auth.remove(host.engine, account, discardUnsent = false) })
        assertEquals(setOf(account.id), host.ledger.passwords.secrets.keys)

        host.ledger.writable = false
        assertFalse(host.auth.remove(host.engine, account, discardUnsent = true))
        assertEquals(setOf(account.id), host.ledger.passwords.secrets.keys)
        host.ledger.writable = true
        assertTrue(restarted(host).settle(host.engine))
        assertTrue(host.ledger.passwords.secrets.isEmpty())
        // Other mailboxes keep what is theirs.
        assertEquals(mapOf("work" to "w"), host.ledger.microsoft.secrets)
        assertEquals(listOf("w"), host.microsoft.kept)
        assertTrue(host.google.refused.isEmpty() && host.ledger.debts == Cleanup())
    }

    @Test fun onlyAConnectionResultIdentifiesAPlayServicesFailure() {
        val outdated = ConnectionResult(ConnectionResult.SERVICE_VERSION_UPDATE_REQUIRED)
        val failure = ApiException(GoogleStatus(outdated, "Unavailable"))
        assertEquals("playServicesOutdated", signInError(failure, "signin").code)
        assertEquals("playServicesOutdated", signInError(failure, "unauthorized").code)
        // The raw API status alone is in a different namespace.
        val unrelated = ApiException(GoogleStatus(ConnectionResult.SERVICE_INVALID))
        assertEquals("signin", signInError(unrelated, "signin").code)
    }

    @Test fun libraryErrorsBecomeSomethingAPersonCanActOn() {
        fun google(status: Int) = ApiException(GoogleStatus(status))
        mapOf(
            IOException() to "offline",
            google(CommonStatusCodes.NETWORK_ERROR) to "offline",
            google(CommonStatusCodes.CANCELED) to "cancelled",
            google(CommonStatusCodes.SIGN_IN_REQUIRED) to "unauthorized",
            google(CommonStatusCodes.DEVELOPER_ERROR) to "signin",
            MsalUserCancelException() to "cancelled",
            MsalUiRequiredException("invalid_grant") to "unauthorized",
            MsalServiceException("throttled", null, 429, null) to "rateLimited",
            MsalServiceException("busy", null, 503, null) to "offline",
            MsalServiceException(MsalServiceException.ACCESS_DENIED, null, 400, null) to "denied",
            MsalClientException(MsalClientException.DEVICE_NETWORK_NOT_AVAILABLE) to "offline",
            MailError("denied") to "denied",
        ).forEach { (error, code) -> assertEquals("$error", code, signInError(error, "signin").code) }
    }
}

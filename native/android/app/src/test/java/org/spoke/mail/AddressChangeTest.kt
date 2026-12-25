package org.spoke.mail

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class AddressChangeTest {
    private val account = Account("g:815", Provider.graph, "Sam@old.example", "Sam", emptyList(), "", false)
    private val change = AddressChange(account.id, account.email, "Sam+One@new.example", "aB+/=cd", NOW + 900)
    private val updated = account.copy(email = change.newAddress)

    @Test fun confirmationUsesTheExactStatusValuesAndNoOtherFields() = runTest {
        val host = testHost()
        assertNull(host.engine.status(account.id).addressChange)
        host.fake.answers["status"] = Json.parseToJsonElement("""{"failed":0,"localAI":false,"addressChange": {
            "accountId":"g:815","previousAddress":"Sam@old.example","newAddress":"Sam+One@new.example",
            "challenge":"aB+/=cd","expiresAt":${NOW + 900}}}""")
        val pending = host.engine.status(account.id).addressChange!!
        assertEquals(change, pending)
        assertFalse(pending.toString().contains(change.challenge))
        host.fake.answers["confirmAddress"] = Json.encodeToJsonElement(updated)
        assertEquals(updated, host.engine.confirmAddress(account, pending, host::now))
        assertEquals(Json.parseToJsonElement("""{"op":"confirmAddress","accountId":"g:815",
            "previousAddress":"Sam@old.example","newAddress":"Sam+One@new.example","challenge":"aB+/=cd"}"""),
            host.fake.operations("confirmAddress").single())
    }

    @Test fun expiredMismatchedAndUnsupportedOffersNeverReachTheEngine() = runTest {
        val host = testHost()
        suspend fun refused(expected: Account, offer: AddressChange, code: String = "wrongAccount") {
            val error = runCatching { host.engine.confirmAddress(expected, offer, host::now) }.exceptionOrNull()
            assertEquals(code, (error as? MailError)?.code)
        }
        refused(account, change.copy(accountId = "other"))
        refused(account, change.copy(previousAddress = account.email.lowercase()))
        refused(account, change.copy(newAddress = account.email))
        refused(account, change.copy(challenge = ""))
        refused(account, change.copy(expiresAt = NOW), "conflict")
        refused(account.copy(sample = true), change)
        refused(account.copy(provider = Provider.imap), change)
        refused(account.copy(provider = Provider.pop3), change)
        assertTrue(host.fake.operations("confirmAddress").isEmpty())
    }

    @Test fun rejectsRepliesForOtherMailboxesProvidersOrAddresses() = runTest {
        val host = testHost()
        for (reply in listOf(updated.copy(id = "other"), updated.copy(provider = Provider.gmail), updated.copy(sample = true), account)) {
            host.fake.answers["confirmAddress"] = Json.encodeToJsonElement(reply)
            val error = runCatching { host.engine.confirmAddress(account, change, host::now) }.exceptionOrNull()
            assertEquals("wrongAccount", (error as? MailError)?.code)
        }
    }

    @Test fun replacedOfferNeedsAnotherReviewAndConflictReloadsTheStore() = runTest {
        val host = testHost()
        host.fake.accounts += account
        fun offer(value: AddressChange) {
            host.fake.answers["status"] = Json.encodeToJsonElement(Status(0, false, addressChange = value))
        }
        offer(change)
        var reopened: Notice? = null
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), listOf(account)) { _, notice -> reopened = notice }
        vm.show(Place.Settings)
        runCurrent()
        val latest = change.copy(challenge = "replacement")
        offer(latest)
        vm.sync.reread(account.id)
        vm.confirmAddress(account, change)
        runCurrent()
        assertTrue(host.fake.operations("confirmAddress").isEmpty())
        host.fake.failures["confirmAddress"] = "conflict"
        repeat(2) { vm.confirmAddress(account, latest) }
        runCurrent()
        assertEquals(1, host.fake.operations("confirmAddress").size)
        assertTrue(reopened?.text?.contains("Sign in again") == true)
        assertTrue(host.fake.operations("remove").isEmpty())
    }

    @Test fun confirmationWaitsForSyncAndUsesTheApprovedOfferOnlyOnce() = runTest {
        val host = testHost()
        val connected = account.copy(provider = Provider.gmail)
        host.fake.accounts += connected
        host.fake.answers["status"] = Json.encodeToJsonElement(Status(0, false, addressChange = change))
        host.fake.answers["confirmAddress"] = Json.encodeToJsonElement(connected.copy(email = change.newAddress))
        var reopened: Notice? = null
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), listOf(connected)) { _, notice -> reopened = notice }
        vm.show(Place.Settings)
        runCurrent()
        vm.sync.reread(connected.id)
        val gate = CompletableDeferred<Unit>()
        val entered = CompletableDeferred<Unit>()
        host.google.beforeSilent = { entered.complete(Unit); gate.await() }
        val refresh = launch { host.auth.refresh(host.engine, connected) }
        entered.await()
        vm.confirmAddress(connected, change)
        runCurrent()
        assertTrue(vm.changingAddress)
        assertTrue(host.fake.operations("confirmAddress").isEmpty())
        gate.complete(Unit)
        refresh.join()
        runCurrent()
        assertEquals(1, host.fake.operations("confirmAddress").size)
        assertTrue(reopened?.text?.contains("Address updated") == true)
    }

    @Test fun busyConfirmationKeepsTheStoreAndAllowsRetry() = runTest {
        val host = testHost()
        host.fake.accounts += account
        host.fake.answers["status"] = Json.encodeToJsonElement(Status(0, false, addressChange = change))
        host.fake.failures["confirmAddress"] = "syncBusy"
        var reopened = false
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), listOf(account)) { _, _ -> reopened = true }
        vm.show(Place.Settings)
        runCurrent()
        vm.sync.reread(account.id)
        vm.confirmAddress(account, change)
        runCurrent()
        assertFalse(reopened)
        assertFalse(vm.changingAddress)
        assertEquals(1, host.fake.operations("confirmAddress").size)
        host.fake.failures.remove("confirmAddress")
        host.fake.answers["confirmAddress"] = Json.encodeToJsonElement(updated)
        vm.confirmAddress(account, change)
        runCurrent()
        assertTrue(reopened)
        assertEquals(2, host.fake.operations("confirmAddress").size)
    }

    @Test fun addressChangeNeedsUserReviewInsteadOfAnotherBackgroundAttempt() = runTest {
        val host = testHost()
        host.fake.accounts += account.copy(provider = Provider.gmail)
        host.fake.failures["backgroundSync"] = "addressChanged"
        assertFalse(host.catchUp(sample = false))
        assertEquals(1, host.fake.operations("backgroundSync").size)
        assertTrue(host.fake.operations("confirmAddress").isEmpty())
    }
}

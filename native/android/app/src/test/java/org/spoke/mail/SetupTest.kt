package org.spoke.mail

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.encodeToJsonElement
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.*
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class SetupTest {
    private val done = mutableListOf<Account>()
    private fun TestScope.setup(host: TestHost = testHost(), expected: Account? = null) =
        Setup(host, host.engine, host.scope, expected) { done += it }.also { runCurrent() }
    private fun TextFieldState.type(text: String) = setTextAndPlaceCursorAtEnd(text)
    private fun TestScope.find(setup: Setup, address: String) { setup.address.type(address); setup.find(); runCurrent() }

    @Test fun oldSettingsKeepImplicitIncomingTlsEvenOnAnUnusualPort() = runTest {
        val old = Json.decodeFromString<MailServerSettings>("""{
            "provider":"imap","email":"sam@fastmail.com","username":"sam@fastmail.com",
            "incomingHost":"imap.fastmail.com","incomingPort":143,"smtpUsername":"sam@fastmail.com",
            "smtpHost":"smtp.fastmail.com","smtpPort":587,"startTls":true
        }""")
        assertFalse(old.incomingStartTls)
        assertEquals(FASTMAIL.copy(incomingPort = 143, smtpPort = 587, startTls = true), old)
        val host = testHost()
        val setup = setup(host, host.atServers(old))
        assertEquals(old, setup.form?.settings)
    }

    @Test fun incomingEncryptionTracksStandardPortsIndependentlyOfSmtp() {
        val form = ServerForm(FASTMAIL)
        assertEquals(FASTMAIL, form.settings)
        form.encryptIncoming(true)
        assertEquals(FASTMAIL.copy(incomingPort = 143, incomingStartTls = true), form.settings)
        form.choose(Provider.pop3)
        assertNull(form.settings)
        assertEquals("", form.host.text.toString())
        assertEquals("995", form.port.text.toString())
        assertFalse(form.incomingStartTls)
        form.host.type("download.example")
        val pop = FASTMAIL.copy(provider = Provider.pop3, incomingHost = "download.example", incomingPort = 995)
        assertEquals(pop, form.settings)
        form.encryptIncoming(true)
        assertEquals(pop.copy(incomingPort = 110, incomingStartTls = true), form.settings)
        form.choose(Provider.imap)
        assertEquals(FASTMAIL.copy(incomingPort = 143, incomingStartTls = true), form.settings)
        form.encryptIncoming(false)
        assertEquals(FASTMAIL, form.settings)
        form.port.type("143")
        assertFalse(form.incomingStartTls)
        form.encryptIncoming(true)
        for (port in listOf(993, 995)) {
            form.port.type(port.toString())
            assertFalse(form.incomingStartTls)
        }
    }

    @Test fun documentedPopSettingsAreOptionalAndOnlySupplyIncomingFieldsForThisAddress() = runTest {
        val host = testHost()
        val pop = FASTMAIL.copy(provider = Provider.pop3, username = "sam", incomingHost = "download.example",
            incomingPort = 8110, incomingStartTls = true, smtpHost = "unused.example", smtpUsername = "unused",
            smtpPort = 587, startTls = true)
        host.fake.answers["mailSettings"] = Json.encodeToJsonElement(MailSettings(Provider.imap, FASTMAIL, pop3Settings = pop))
        val setup = setup(host)
        find(setup, FASTMAIL.email)
        assertEquals(FASTMAIL, setup.confirmation)
        setup.edit()
        val form = setup.form!!
        form.choose(Provider.pop3)
        assertEquals(FASTMAIL.copy(provider = Provider.pop3, username = "sam", incomingHost = "download.example",
            incomingPort = 8110, incomingStartTls = true), form.settings)
        form.host.type("custom.example")
        form.choose(Provider.imap)
        assertEquals(FASTMAIL, form.settings)
        form.choose(Provider.pop3)
        assertEquals("custom.example", form.settings?.incomingHost)
        for (invalid in listOf(pop.copy(email = "other@fastmail.com"), pop.copy(provider = Provider.imap))) {
            val blank = ServerForm(FASTMAIL, invalid)
            blank.choose(Provider.pop3)
            assertNull(blank.settings)
            assertEquals("", blank.host.text.toString())
            assertEquals(FASTMAIL.email, blank.user.text.toString())
            assertEquals("995", blank.port.text.toString())
            assertFalse(blank.incomingStartTls)
        }
        val reverse = ServerForm(pop)
        reverse.choose(Provider.imap)
        assertNull(reverse.settings)
        assertEquals("", reverse.host.text.toString())
        assertEquals(FASTMAIL.email, reverse.user.text.toString())
        assertEquals("993", reverse.port.text.toString())
        assertFalse(reverse.incomingStartTls)
    }

    @Test fun customPortsAndLoginsStayWithEachProtocolThroughReviewAndConnection() = runTest {
        val host = testHost()
        val setup = setup(host)
        find(setup, FASTMAIL.email)
        setup.edit()
        val form = setup.form!!
        form.port.type("8143")
        form.user.type("imap-user")
        form.encryptIncoming(true)
        form.encrypt(true)
        val imap = FASTMAIL.copy(username = "imap-user", incomingPort = 8143, incomingStartTls = true, smtpPort = 587, startTls = true)
        assertEquals(imap, form.settings)
        form.choose(Provider.pop3)
        assertEquals(FASTMAIL.email, form.user.text.toString())
        form.host.type("download.example")
        form.port.type("8110")
        form.user.type("pop-user")
        val servers = imap.copy(provider = Provider.pop3, username = "pop-user", incomingHost = "download.example", incomingPort = 8110)
        assertEquals(servers.copy(incomingStartTls = false), form.settings)
        form.encryptIncoming(true)
        assertEquals(servers, form.settings)
        form.choose(Provider.imap)
        assertEquals(imap, form.settings)
        form.encryptIncoming(false)
        assertEquals(imap.copy(incomingStartTls = false), form.settings)
        form.choose(Provider.pop3)
        assertEquals(servers, form.settings)
        setup.review()
        assertEquals(servers, setup.confirmation)
        setup.password.type(host.fake.accepted); setup.connect(); runCurrent()
        val sent = host.fake.operations("prepareStandard").single().getValue("settings")
        assertEquals("true", sent.jsonObject.getValue("incomingStartTls").jsonPrimitive.content)
        assertEquals(servers, Json.decodeFromJsonElement<MailServerSettings>(sent))
        assertEquals(servers, this.setup(host, done.single()).form?.settings)
    }

    @Test fun backRestoresTheEditedServersOnlyForTheSameAddress() = runTest {
        val host = testHost()
        val setup = setup(host)
        find(setup, FASTMAIL.email)
        setup.edit()
        val form = setup.form!!
        form.host.type("custom-imap.example")
        form.choose(Provider.pop3)
        form.host.type("custom-pop.example")
        form.encryptIncoming(true)
        form.smtpHost.type("custom-smtp.example")
        setup.review()
        val servers = FASTMAIL.copy(provider = Provider.pop3, incomingHost = "custom-pop.example",
            incomingPort = 110, incomingStartTls = true, smtpHost = "custom-smtp.example")
        assertEquals(servers, setup.confirmation)
        val password = setup.password
        password.type("first")
        assertTrue(setup.back())
        assertEquals(Setup.Step.Servers, setup.step)
        assertNull(setup.confirmation)
        assertEquals("", password.text.toString())
        assertEquals(servers, setup.form?.settings)
        assertTrue(setup.back())
        assertEquals(Setup.Step.Address, setup.step)
        setup.find(); runCurrent()
        assertEquals(Setup.Step.Servers, setup.step)
        assertSame(form, setup.form)
        setup.review()
        assertEquals(servers, setup.confirmation)
        assertNotSame(password, setup.password)
        assertFalse(setup.ready)
        assertTrue(setup.back())
        form.choose(Provider.imap)
        assertEquals("custom-imap.example", form.settings?.incomingHost)
        assertTrue(setup.back())
        find(setup, "sam@icloud.com")
        assertEquals(Setup.Step.Connect, setup.step)
        assertEquals("imap.mail.me.com", setup.confirmation?.incomingHost)
        assertEquals("smtp.mail.me.com", setup.confirmation?.smtpHost)
        assertFalse(setup.ready)
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
    }

    @Test fun passwordAndQueuedTapsCannotFollowEditsOrAnotherAddress() = runTest {
        val host = testHost()
        val setup = setup(host)
        find(setup, FASTMAIL.email)
        val original = setup.password
        original.type("first")
        setup.edit()
        assertEquals("", original.text.toString())
        assertNotSame(original, setup.password)
        assertNull(setup.confirmation)
        setup.password.type("outside")
        assertFalse(setup.ready)
        setup.connect(); runCurrent()
        setup.review()
        assertEquals("", setup.password.text.toString())
        val second = setup.password
        second.type("second")
        setup.connect(original); runCurrent()
        assertTrue(setup.back())
        assertEquals("", second.text.toString())
        assertNotSame(second, setup.password)
        assertEquals(Setup.Step.Servers, setup.step)
        assertNull(setup.confirmation)
        assertTrue(setup.back())
        setup.review(); setup.connect(); runCurrent()
        assertEquals(Setup.Step.Address, setup.step)
        find(setup, "another@icloud.com")
        assertFalse(setup.ready)
        assertEquals("", setup.password.text.toString())
        setup.connect(); runCurrent()
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
    }

    @Test fun switchingToSeparateSmtpPasswordsRequiresBothFieldsEvenWhenReconnecting() = runTest {
        for (reconnect in listOf(false, true)) {
            val host = testHost()
            val setup = setup(host, if (reconnect) host.atServers() else null)
            host.fake.smtpPassword = "smtp-only"
            if (!reconnect) find(setup, FASTMAIL.email)
            assertFalse(setup.differentSmtpPassword)
            assertEquals(reconnect, setup.ready)
            setup.useDifferentSmtpPassword(true)
            assertFalse(setup.ready)
            setup.connect(); runCurrent()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
            setup.password.type(host.fake.accepted)
            assertFalse(setup.ready)
            setup.connect(); runCurrent()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
            setup.outgoingPassword.type(" \n")
            assertFalse(setup.ready)
            setup.outgoingPassword.type("smtp-only")
            setup.password.type(" \n")
            assertFalse(setup.ready)
            setup.connect(); runCurrent()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
            setup.password.type(" ${host.fake.accepted}\n")
            assertTrue(setup.ready)
            val incoming = setup.password
            val outgoing = setup.outgoingPassword
            setup.connect(incoming, outgoing); runCurrent()
            val pair = host.fake.operations("prepareStandard").single().getValue("appPassword").jsonObject
            assertEquals(host.fake.accepted, pair.getValue("incoming").jsonPrimitive.content)
            assertEquals("smtp-only", pair.getValue("outgoing").jsonPrimitive.content)
            assertEquals("", incoming.text.toString())
            assertEquals("", outgoing.text.toString())
            assertFalse(setup.ready)
        }
        assertEquals(2, done.size)
    }

    @Test fun changingPasswordModeErasesBothFieldsAndRejectsQueuedTapsFromEitherMode() = runTest {
        val host = testHost()
        val setup = setup(host)
        find(setup, FASTMAIL.email)
        val shared = setup.password
        val hidden = setup.outgoingPassword
        shared.type("shared")
        setup.useDifferentSmtpPassword(true)
        assertEquals("", shared.text.toString())
        assertNotSame(shared, setup.password)
        assertNotSame(hidden, setup.outgoingPassword)
        val incoming = setup.password
        val outgoing = setup.outgoingPassword
        incoming.type(host.fake.accepted)
        outgoing.type("smtp-only")
        setup.connect(shared, hidden); runCurrent()
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
        setup.useDifferentSmtpPassword(false)
        assertEquals("", incoming.text.toString())
        assertEquals("", outgoing.text.toString())
        assertNotSame(incoming, setup.password)
        assertNotSame(outgoing, setup.outgoingPassword)
        assertFalse(setup.ready)
        setup.password.type(host.fake.accepted)
        setup.connect(setup.password, outgoing); runCurrent()
        setup.connect(incoming, setup.outgoingPassword); runCurrent()
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
        setup.connect(); runCurrent()
        assertEquals(FASTMAIL.email, done.single().email)
    }

    @Test fun editingServersKeepsThePasswordChoiceButRequiresFreshPasswords() = runTest {
        val host = testHost()
        val setup = setup(host)
        find(setup, "sam@studio.example")
        setup.useServers()
        val form = setup.form!!
        form.host.type("imap.studio.example")
        form.smtpHost.type("smtp.studio.example")
        setup.review()
        setup.useDifferentSmtpPassword(true)
        val incoming = setup.password
        val outgoing = setup.outgoingPassword
        incoming.type(host.fake.accepted)
        outgoing.type("smtp-only")

        setup.edit()
        form.smtpHost.type("other.studio.example")
        setup.review()
        assertEquals("other.studio.example", setup.confirmation?.smtpHost)
        assertTrue(setup.differentSmtpPassword)
        assertFalse(setup.canRetrySaved)
        assertTrue(incoming.text.isEmpty() && outgoing.text.isEmpty())
        assertTrue(setup.password.text.isEmpty() && setup.outgoingPassword.text.isEmpty())
        setup.password.type(host.fake.accepted)
        setup.connect(); runCurrent()
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
        setup.outgoingPassword.type("new-smtp")
        assertTrue(setup.ready)

        assertTrue(setup.back())
        setup.review()
        assertTrue(setup.differentSmtpPassword)
        assertFalse(setup.ready)
        setup.useDifferentSmtpPassword(false)
        setup.edit(); setup.review()
        assertFalse(setup.differentSmtpPassword)
        setup.password.type(host.fake.accepted)
        assertTrue(setup.ready)
    }

    @Test fun differentPasswordsStayWithTheSameAddress() = runTest {
        val setup = setup()
        find(setup, FASTMAIL.email)
        setup.useDifferentSmtpPassword(true)
        assertTrue(setup.back())
        find(setup, FASTMAIL.email)
        assertTrue(setup.differentSmtpPassword)
        setup.chooseSignIn()
        setup.useServers()
        assertTrue(setup.differentSmtpPassword)
        setup.edit()
        setup.editAddress()
        find(setup, FASTMAIL.email)
        setup.review()
        assertTrue(setup.differentSmtpPassword)
        setup.edit()
        setup.editAddress()
        find(setup, "other@icloud.com")
        assertEquals(Setup.Step.Connect, setup.step)
        assertFalse(setup.differentSmtpPassword)
        assertFalse(setup.ready)
    }

    @Test fun bothPasswordsAreErasedOnServerEditsBackAndDismissal() = runTest {
        val host = testHost()
        val setup = setup(host)
        find(setup, FASTMAIL.email)
        for (leave in listOf<() -> Unit>({ setup.edit() }, { setup.back() }, { setup.stop() })) {
            setup.useDifferentSmtpPassword(true)
            val incoming = setup.password
            val outgoing = setup.outgoingPassword
            incoming.type("incoming")
            outgoing.type("outgoing")
            leave()
            assertEquals("", incoming.text.toString())
            assertEquals("", outgoing.text.toString())
            assertNotSame(incoming, setup.password)
            assertNotSame(outgoing, setup.outgoingPassword)
            setup.connect(incoming, outgoing); runCurrent()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
            if (setup.step == Setup.Step.Servers) setup.review()
        }
    }

    @Test fun separatePasswordsCannotFollowACancelledAttemptOrAnotherSignInRoute() = runTest {
        val host = testHost()
        val setup = setup(host)
        find(setup, FASTMAIL.email)
        setup.useDifferentSmtpPassword(true)
        val incoming = setup.password
        val outgoing = setup.outgoingPassword
        incoming.type(host.fake.accepted)
        outgoing.type("smtp-only")
        setup.connect(incoming, outgoing)
        assertTrue(setup.back())
        runCurrent()
        assertEquals("", incoming.text.toString())
        assertEquals("", outgoing.text.toString())
        assertFalse(setup.ready)
        setup.password.type(host.fake.accepted)
        assertFalse(setup.ready)
        setup.outgoingPassword.type("smtp-again")
        assertTrue(setup.ready)
        setup.connect(incoming, outgoing); runCurrent()
        val nextIncoming = setup.password
        val nextOutgoing = setup.outgoingPassword
        assertTrue(setup.back())
        assertEquals("", nextIncoming.text.toString())
        assertEquals("", nextOutgoing.text.toString())
        find(setup, "sam@gmail.com")
        assertEquals(Provider.gmail, setup.route?.provider)
        assertNull(setup.confirmation)
        setup.connect(nextIncoming, nextOutgoing); runCurrent()
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
    }

    @Test fun changedAddressOrServersInvalidatePendingWork() = runTest {
        val host = testHost()
        val setup = setup(host)
        for (old in listOf(FASTMAIL.email, "bad", "sam@gmail.com")) {
            setup.address.type(old); setup.find()
            setup.address.type("other@icloud.com"); runCurrent()
            assertEquals(Setup.Step.Address, setup.step)
            assertNull(setup.form)
            assertNull(setup.route)
            assertNull(setup.problem)
        }
        setup.address.type("other@icloud.com"); setup.find()
        find(setup, FASTMAIL.email)
        assertEquals(FASTMAIL, setup.confirmation)
        setup.password.type("first")
        setup.address.type("other@icloud.com")
        assertFalse(setup.ready)
        assertEquals("", setup.password.text.toString())
        assertNull(setup.confirmation)
        setup.connect(); runCurrent()
        setup.address.type(FASTMAIL.email)
        setup.edit(); setup.review()
        setup.useDifferentSmtpPassword(true)
        val incoming = setup.password
        val outgoing = setup.outgoingPassword
        incoming.type(host.fake.accepted)
        outgoing.type("smtp-only")
        setup.connect()
        setup.form!!.smtpHost.type("different.example")
        runCurrent()
        assertFalse(setup.ready)
        assertNull(setup.confirmation)
        assertEquals("", incoming.text.toString())
        assertEquals("", outgoing.text.toString())
        setup.form!!.smtpHost.type(FASTMAIL.smtpHost)
        assertFalse(setup.ready)
        setup.connect(); runCurrent()
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
    }

    @Test fun queuedCancelCannotInterruptOpeningTheCommittedInbox() = runTest {
        val host = testHost()
        val opened = CompletableDeferred<Unit>()
        val setup = Setup(host, host.engine, host.scope) { account ->
            opened.await()
            done += account
        }
        find(setup, FASTMAIL.email)
        val field = setup.password
        field.type(host.fake.accepted)
        setup.connect()
        val queuedCancel = setup.cancelConnection
        runCurrent()
        assertEquals(FASTMAIL.email, host.fake.accounts.single().email)
        assertEquals("", field.text.toString())
        assertTrue(done.isEmpty())

        queuedCancel()
        setup.stop()
        opened.complete(Unit)
        runCurrent()
        assertEquals(host.fake.accounts, done)
        assertEquals(1, host.fake.operations("prepareStandard").size)
        assertEquals(1, host.ledger.passwords.secrets.size)
        assertFalse(setup.connecting)
        assertFalse(setup.ready)
    }

    @Test fun failedRollbackAfterCancelReportsOnlyAnAccountThatRemains() = runTest {
        for (removed in listOf(false, true)) {
            val host = testHost()
            host.ledger.passwords.secrets["another"] = "unchanged"
            var incomplete = 0
            val setup = Setup(host, host.engine, host.scope, onIncomplete = { incomplete++ }) { done += it }
            find(setup, FASTMAIL.email)
            setup.password.type(host.fake.accepted)
            if (removed) host.fake.loseReply += "remove" else host.fake.failures["remove"] = "storage"
            host.ledger.passwords.afterWrite = setup::stop
            setup.connect()
            runCurrent()
            assertTrue(done.isEmpty())
            assertEquals(1, host.fake.operations("remove").size)
            assertEquals(removed, host.fake.accounts.isEmpty())
            assertEquals(if (removed) 0 else 1, incomplete)
            assertEquals(mapOf("another" to "unchanged"), host.ledger.passwords.secrets)
            assertFalse(setup.connecting)
            assertEquals("", setup.password.text.toString())
        }
    }

    @Test fun failedRemovalDoesNotDiscardARetryOrDuplicateTheMailbox() = runTest {
        val host = testHost()
        val reloads = mutableListOf<Notice>()
        val vm = Mailbox(host, host.engine, host.scope, Settings(sample = false), emptyList()) { reloads += it }
        val setup = vm.welcome
        find(setup, FASTMAIL.email)
        host.fake.failures["remove"] = "storage"
        host.ledger.passwords.afterWrite = setup::stop
        setup.password.type(host.fake.accepted)
        setup.connect()
        runCurrent()
        val recovery = requireNotNull(vm.notice)
        assertEquals("Reload", recovery.action)
        assertTrue(reloads.isEmpty())
        assertTrue(host.ledger.passwords.secrets.isEmpty())
        val account = host.fake.accounts.single()
        // A mailbox left behind by the first cancellation still has no saved password.
        setup.password.type(host.fake.accepted)
        setup.connect()
        runCurrent()
        assertTrue(host.ledger.passwords.secrets.isEmpty())
        assertEquals(listOf(account), host.fake.accounts)
        assertEquals(1, host.fake.operations("remove").size)
        assertTrue(host.fake.operations("resumeStandard").isEmpty())
        host.ledger.passwords.afterWrite = {}
        setup.password.type(host.fake.accepted)
        setup.connect()
        recovery.perform()
        runCurrent()
        assertTrue(reloads.isEmpty())
        assertEquals(listOf(account), vm.accounts)
        assertNotSame(recovery, vm.notice)
        assertEquals(setOf(account.id), host.ledger.passwords.ids())
        assertEquals(3, host.fake.operations("prepareStandard").size)
        assertEquals(1, host.fake.operations("resumeStandard").size)
    }

    @Test fun cancellingAndRetryingKeepsOnlyTheCurrentConfirmation() = runTest {
        val host = testHost()
        val setup = setup(host)
        find(setup, FASTMAIL.email)
        val field = setup.password
        field.type(host.fake.accepted)
        setup.connect()
        val firstCancel = setup.cancelConnection
        assertTrue(setup.back())
        runCurrent()
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
        assertEquals("", field.text.toString())
        assertNotSame(field, setup.password)
        assertFalse(setup.ready)
        val retry = setup.password
        retry.type(host.fake.accepted)
        assertTrue(setup.ready)
        host.fake.failures["prepareStandard"] = "offline"
        setup.connect(); runCurrent()
        assertEquals("unreachable", setup.problem)
        assertSame(retry, setup.password)
        assertEquals(host.fake.accepted, retry.text.toString())
        host.fake.failures.remove("prepareStandard")
        setup.connect()
        firstCancel()
        runCurrent()
        assertEquals(FASTMAIL.email, done.single().email)
        assertEquals("", retry.text.toString())
        assertNotSame(retry, setup.password)
        assertFalse(setup.ready)
    }

    @Test fun knownAddressLeadsStraightToItsServers() = runTest {
        val host = testHost()
        val setup = setup(host)
        find(setup, " sam@fastmail.com ")
        assertEquals(Setup.Step.Connect, setup.step)
        assertEquals(FASTMAIL, setup.form?.settings)
        assertFalse(setup.ready)
        // Nothing is sent before someone asks for it.
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
        setup.password.type(" abcd-efgh\n"); setup.connect(); runCurrent()
        val request = host.fake.operations("prepareStandard").single()
        assertEquals(FASTMAIL, Json.decodeFromJsonElement<MailServerSettings>(request.getValue("settings")))
        assertEquals("abcd-efgh", request.getValue("appPassword").jsonPrimitive.content)
        assertEquals("sam@fastmail.com", done.single().email)
        assertTrue(setup.back())
        assertEquals(Setup.Step.Address, setup.step)
        assertFalse(setup.back())
    }

    @Test fun unknownServersAreTypedInAndThenShownAgain() = runTest {
        val setup = setup()
        find(setup, "sam@studio.example")
        assertEquals(Setup.Step.Address, setup.step)
        setup.useServers()
        assertEquals(Setup.Step.Servers, setup.step)
        val form = setup.form!!
        assertNull(form.settings)
        setup.review()
        assertEquals(Setup.Step.Servers, setup.step)
        form.choose(Provider.pop3)
        form.host.type("POP.Studio.example "); form.smtpHost.type("smtp.studio.example"); form.user.type("sam")
        form.encrypt(true)
        assertEquals(MailServerSettings(Provider.pop3, "sam@studio.example", "sam", "pop.studio.example", 995, "sam@studio.example", "smtp.studio.example", 587, true), form.settings)
        // The usual ports decide the encryption. Others keep what was chosen, and a port someone typed is left alone.
        form.smtpPort.type("465"); assertEquals(false, form.settings?.startTls)
        form.smtpPort.type("2525"); assertEquals(true, form.settings?.startTls)
        form.port.type("1995"); form.choose(Provider.imap)
        assertNull(form.settings)
        form.choose(Provider.pop3)
        assertEquals(1995, form.settings?.incomingPort)
        for (port in listOf("", "0", "70000")) { form.smtpPort.type(port); assertNull(form.settings) }
        form.smtpPort.type("587"); setup.review()
        assertEquals(Setup.Step.Connect, setup.step)
        val field = setup.password
        field.type("manual")
        assertTrue(setup.back())
        assertEquals("", field.text.toString())
        assertNotSame(field, setup.password)
        assertEquals(Setup.Step.Servers, setup.step)
        assertEquals("sam", form.user.text.toString())
    }

    @Test fun addressesWithoutMailServersAreNeverAskedForAPassword() = runTest {
        val setup = setup()
        for ((address, provider, restriction) in listOf(Triple("sam@gmail.com", Provider.gmail, "oauth"), Triple("sam@outlook.com", Provider.graph, "oauth"),
            Triple("sam@pm.me", null, "bridge"), Triple("sam@tuta.com", null, "closed"))) {
            find(setup, address)
            assertEquals(Setup.Step.Address, setup.step)
            assertEquals(provider to restriction, setup.route?.run { this.provider to this.restriction })
        }
        // The answer belongs to the address it was given for.
        setup.address.type("sam@tuta.co")
        assertNull(setup.route)
        find(setup, "sam")
        assertEquals("email", setup.problem)
        assertTrue(setup.incompleteAddress)
        // So does a refusal. Going on typing takes it back.
        setup.address.type("sam@")
        assertNull(setup.problem)
        assertFalse(setup.incompleteAddress)
        find(setup, " ")
        assertEquals("email", setup.problem)
    }

    @Test fun customDomainOffersEverySignInAndBackKeepsTheAddress() = runTest {
        val host = testHost()
        val setup = setup(host)
        setup.address.type("sam@studio.example"); runCurrent()
        assertTrue(host.fake.operations("mailSettings").isEmpty())
        assertTrue(setup.offers.isEmpty())
        setup.find(); runCurrent()
        assertEquals(listOf(Provider.gmail, Provider.graph), setup.offers)
        assertFalse(setup.moreOffers)
        assertNotNull(setup.route?.settings)
        assertNull(setup.form)
        setup.useServers()
        val form = setup.form!!
        form.host.type("imap.studio.example")
        assertTrue(setup.back())
        assertEquals(Setup.Step.Address, setup.step)
        assertEquals(listOf(Provider.gmail, Provider.graph), setup.offers)
        setup.useServers()
        assertSame(form, setup.form)
        setup.editAddress()
        assertNull(setup.route)
        setup.find(); runCurrent()
        assertTrue(setup.back())
        assertNull(setup.route)
        assertEquals("sam@studio.example", setup.address.text.toString())
        assertFalse(setup.back())
        // Servers typed for one address never follow to another.
        find(setup, "sam@another.example")
        setup.useServers()
        assertNotSame(form, setup.form)
        assertEquals("", setup.form?.host?.text.toString())
        assertTrue(host.fake.operations("connect").isEmpty() && host.fake.operations("prepareStandard").isEmpty())
        assertNull(host.google.asked)
        assertNull(host.microsoft.asked)
    }

    @Test fun recognizedAddressOffersItsOwnSignInFirstAndTheOtherOnRequest() = runTest {
        val setup = setup()
        for ((address, own, other) in listOf(Triple("sam@gmail.com", Provider.gmail, Provider.graph),
            Triple("sam@outlook.com", Provider.graph, Provider.gmail))) {
            find(setup, address)
            assertEquals(listOf(own), setup.offers)
            assertTrue(setup.moreOffers)
            assertEquals(address, setup.addressFor(own))
            assertNull(setup.addressFor(other))
            setup.showAllOffers()
            assertEquals(listOf(own, other), setup.offers)
            assertFalse(setup.moreOffers)
            assertEquals(address, setup.addressFor(other))
            // An app password never stands in for the provider's own sign-in.
            setup.useServers()
            assertEquals(Setup.Step.Address, setup.step)
            assertNull(setup.form)
            // A tap that arrives after an edit has nothing to suggest.
            setup.address.type("sam@example")
            assertTrue(setup.offers.isEmpty())
            assertNull(setup.addressFor(own))
        }
    }

    @Test fun restrictedBuildsOfferOnlyWhatTheyCanOpen() = runTest {
        val host = testHost()
        host.google.available = false
        val setup = setup(host)
        find(setup, "sam@gmail.com")
        assertEquals(Provider.gmail, setup.route?.provider)
        assertTrue(setup.offers.isEmpty())
        assertFalse(setup.moreOffers)
        setup.useServers()
        assertEquals(Setup.Step.Address, setup.step)
        find(setup, "sam@outlook.com")
        assertEquals(listOf(Provider.graph), setup.offers)
        assertFalse(setup.moreOffers)
        find(setup, "sam@studio.example")
        assertEquals(listOf(Provider.graph), setup.offers)
        assertFalse(setup.moreOffers)
        host.microsoft.available = false
        val servers = this.setup(host)
        find(servers, "sam@studio.example")
        assertEquals(Setup.Step.Servers, servers.step)
        val known = this.setup(host)
        find(known, FASTMAIL.email)
        assertEquals(FASTMAIL, known.confirmation)
        assertFalse(known.canChooseSignIn)
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
    }

    @Test fun knownServersCanBeLeftForAProviderSignInWithoutKeepingThePassword() = runTest {
        val host = testHost()
        val setup = setup(host)
        find(setup, FASTMAIL.email)
        assertTrue(setup.canChooseSignIn)
        val field = setup.password
        field.type("first")
        setup.chooseSignIn()
        assertEquals(Setup.Step.Address, setup.step)
        assertEquals("", field.text.toString())
        assertNull(setup.confirmation)
        assertEquals(listOf(Provider.gmail, Provider.graph), setup.offers)
        assertEquals(FASTMAIL.email, setup.addressFor(Provider.gmail))
        setup.useServers()
        assertEquals(FASTMAIL, setup.confirmation)
        assertFalse(setup.ready)
        setup.edit()
        val form = setup.form!!
        form.host.type("custom.example")
        setup.review()
        setup.chooseSignIn()
        setup.useServers()
        assertEquals(Setup.Step.Servers, setup.step)
        assertSame(form, setup.form)
        val saved = this.setup(host, host.atServers())
        assertFalse(saved.canChooseSignIn)
        saved.chooseSignIn()
        assertEquals(Setup.Step.Connect, saved.step)
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
    }

    @Test fun serverNamesFollowTheRulesOfTheEngine() {
        val label = "a".repeat(63)
        val longest = "$label.$label.$label.${"a".repeat(61)}"
        assertEquals(253, longest.length)
        for (name in listOf("", "imap.studio.example", "mail.example.co.uk", "mx-1.studio.example", "1.2.example", "xn--bcher-kva.example",
            "mail.1a", "notgmail.com", "gmail.com.example", "imap.mail.me.com", longest)) assertNull(name, serverNameIssue(name, "IMAP"))
        for (name in listOf("not a host", "localhost", "imap", "imap.", ".example.com", "imap..example.com", "-imap.example.com",
            "imap-.example.com", "https://imap.example.com", "imap.example.com:993", "sam@example.com", "imap_1.example.com",
            "192.168.1.4", "[::1]", "bücher.example", "a$label.example", "a$longest")) {
            assertEquals(name, "Enter a full server name, such as smtp.example.com.", serverNameIssue(name, "SMTP"))
        }
        for (name in listOf("imap.gmail.com", "gmail.com", "smtp.office365.com", "outlook.office365.com")) {
            assertEquals(name, "This server requires Google or Microsoft sign-in.", serverNameIssue(name, "IMAP"))
        }
    }

    @Test fun invalidServerNamesNeverReachThePasswordStep() = runTest {
        val setup = setup()
        find(setup, "sam@studio.example")
        setup.useServers()
        val form = setup.form!!
        form.host.type("imap.studio.example")
        form.smtpHost.type("not a host")
        assertNull(form.settings)
        setup.review()
        assertEquals(Setup.Step.Servers, setup.step)
        assertNull(setup.confirmation)
        form.smtpHost.type(" SMTP.Studio.example ")
        form.host.type("imap.gmail.com")
        setup.review()
        assertEquals(Setup.Step.Servers, setup.step)
        form.host.type("imap.studio.example")
        setup.review()
        assertEquals(Setup.Step.Connect, setup.step)
        assertEquals("smtp.studio.example", setup.confirmation?.smtpHost)
    }

    @Test fun failedConnectionSaysWhyAndKeepsWhatWasTyped() = runTest {
        val host = testHost()
        val setup = setup(host)
        find(setup, "sam@fastmail.com")
        setup.password.type("wrong"); setup.connect(); runCurrent()
        assertEquals("serverLogin", setup.problem)
        assertEquals("wrong", setup.password.text.toString())
        for ((failure, shown) in mapOf("offline" to "unreachable", "cancelled" to "unreachable", "denied" to "serverDenied", "certificate" to "certificate",
            "invalid" to "servers", "unavailable" to "unsupported", "wrongAccount" to "addressTaken", "rateLimited" to "tooManyLogins")) {
            host.fake.failures["prepareStandard"] = failure
            setup.connect(); runCurrent()
            assertEquals(shown, setup.problem)
            assertFalse(setup.connecting)
        }
        assertTrue(done.isEmpty() && host.ledger.passwords.secrets.isEmpty())
    }

    @Test fun savedServersCanBeRetriedWithoutStartingAConnection() = runTest {
        val host = testHost()
        val account = host.atServers()
        host.fake.failures["serverSettings"] = "unauthorized"
        val setup = Setup(host, host.engine, host.scope, account) { done += it }
        assertEquals(Setup.Load.Loading, setup.load)
        assertFalse(setup.ready)
        runCurrent()
        assertEquals(Setup.Load.Failed, setup.load)
        assertNull(setup.problem)
        assertNull(setup.confirmation)
        assertFalse(setup.ready)
        host.fake.failures.remove("serverSettings")
        val before = host.fake.operations("serverSettings").size
        setup.retryLoad()
        assertEquals(Setup.Load.Loading, setup.load)
        setup.retryLoad()
        runCurrent()
        assertEquals(before + 1, host.fake.operations("serverSettings").size)
        assertEquals(Setup.Load.Idle, setup.load)
        assertEquals(FASTMAIL, setup.confirmation)
        assertTrue(setup.ready)
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
    }

    @Test fun backingOutCancelsTheRetryAndIgnoresQueuedTaps() = runTest {
        val host = testHost()
        val account = host.atServers()
        host.fake.failures["serverSettings"] = "invalid"
        val setup = setup(host, account)
        assertEquals(Setup.Load.Failed, setup.load)
        host.fake.failures.remove("serverSettings")
        setup.retryLoad()
        assertFalse(setup.back())
        setup.retryLoad(); runCurrent()
        assertEquals(Setup.Load.Idle, setup.load)
        assertNull(setup.problem)
        assertNull(setup.form)
        assertNull(setup.confirmation)
        assertFalse(setup.ready)
    }

    @Test fun signingInAgainKeepsTheServersAndCanUseTheSavedPassword() = runTest {
        val host = testHost()
        val account = host.atServers()
        host.fake.refused += account.id
        val setup = setup(host, account)
        assertEquals(Setup.Step.Connect to FASTMAIL, setup.step to setup.form?.settings)
        assertTrue(setup.ready)
        setup.connect(); runCurrent()
        assertEquals(account.id, done.single().id)
        val request = host.fake.operations("prepareStandard").single()
        assertEquals(account.id to host.fake.accepted, request.getValue("expectedId").jsonPrimitive.content to request.getValue("appPassword").jsonPrimitive.content)
        assertFalse(setup.back())
    }

    @Test fun savedPairRetriesWithEmptyFieldsButNeverWithJustOneReplacement() = runTest {
        val host = testHost()
        val account = host.atServers()
        host.fake.smtpPassword = "smtp-only"
        val record = ServerPasswords(host.fake.accepted, "smtp-only").vaultRecord()
        host.ledger.passwords.write(account.id, record)
        val setup = setup(host, account)
        assertTrue(setup.differentSmtpPassword)
        assertTrue(setup.password.text.isEmpty() && setup.outgoingPassword.text.isEmpty())
        assertTrue(setup.ready)
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
        for (field in listOf(setup.password, setup.outgoingPassword)) {
            field.type("replacement")
            assertFalse(setup.ready)
            setup.connect(); runCurrent()
            assertTrue(host.fake.operations("prepareStandard").isEmpty())
            field.type("")
        }
        assertTrue(setup.ready)
        setup.connect(); runCurrent()
        assertEquals(account.id, done.single().id)
        assertEquals(record, host.ledger.passwords.read(account.id))
        assertEquals(1, host.fake.operations("prepareStandard").size)
    }

    @Test fun changingFromPairedToSharedRequiresAnExplicitReplacement() = runTest {
        val host = testHost()
        val account = host.atServers()
        host.ledger.passwords.write(account.id, ServerPasswords("old-incoming", "old-outgoing").vaultRecord())
        val setup = setup(host, account)
        setup.useDifferentSmtpPassword(false)
        assertFalse(setup.ready)
        setup.connect(); runCurrent()
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
        setup.password.type(host.fake.accepted)
        assertTrue(setup.ready)
        setup.connect(); runCurrent()
        assertEquals(account.id, done.single().id)
        assertEquals(host.fake.accepted, host.ledger.passwords.read(account.id))
    }

    @Test fun damagedPairStillRequestsSeparatePasswordsAndCanBeReplaced() = runTest {
        val host = testHost()
        val account = host.atServers()
        host.ledger.passwords.write(account.id, "\nunknown-format")
        val setup = setup(host, account)
        assertTrue(setup.differentSmtpPassword)
        assertTrue(setup.password.text.isEmpty() && setup.outgoingPassword.text.isEmpty())
        setup.connect(); runCurrent()
        assertEquals("appPassword", setup.problem)
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
        host.fake.smtpPassword = "smtp-only"
        setup.password.type(host.fake.accepted)
        setup.outgoingPassword.type("smtp-only")
        setup.connect(); runCurrent()
        assertEquals(account.id, done.single().id)
    }

    @Test fun unreadableRecordAllowsReplacementButNoBlankRetry() = runTest {
        val host = testHost()
        val account = host.atServers()
        host.ledger.passwords.unreadable += account.id
        val setup = setup(host, account)
        assertEquals(FASTMAIL, setup.confirmation)
        assertTrue(setup.differentSmtpPassword)
        assertFalse(setup.ready)
        setup.connect(); runCurrent()
        assertTrue(host.fake.operations("prepareStandard").isEmpty())
        setup.password.type(host.fake.accepted)
        assertFalse(setup.ready)
        setup.useDifferentSmtpPassword(false)
        assertTrue(setup.password.text.isEmpty())
        assertFalse(setup.ready)
        setup.password.type(host.fake.accepted)
        setup.connect(); runCurrent()
        assertEquals(account.id, done.single().id)
    }
}

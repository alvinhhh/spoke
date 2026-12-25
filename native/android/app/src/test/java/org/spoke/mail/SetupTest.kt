package org.spoke.mail

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.decodeFromJsonElement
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

    @Test fun knownAddressLeadsStraightToItsServers() = runTest {
        val host = testHost()
        val setup = setup(host)
        find(setup, " sam@fastmail.com ")
        assertEquals(Setup.Step.Connect, setup.step)
        assertEquals(FASTMAIL, setup.form?.settings)
        assertFalse(setup.ready)
        // Nothing is sent before someone asks for it.
        assertTrue(host.fake.operations("connectStandard").isEmpty())
        setup.password.type(" abcd-efgh\n"); setup.connect(); runCurrent()
        val request = host.fake.operations("connectStandard").single()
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
        form.port.type("1995"); form.choose(Provider.imap); assertEquals(1995, form.settings?.incomingPort)
        for (port in listOf("", "0", "70000")) { form.smtpPort.type(port); assertNull(form.settings) }
        form.smtpPort.type("587"); setup.review()
        assertEquals(Setup.Step.Connect, setup.step)
        assertTrue(setup.back())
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
            host.fake.failures["connectStandard"] = failure
            setup.connect(); runCurrent()
            assertEquals(shown, setup.problem)
            assertFalse(setup.connecting)
        }
        assertTrue(done.isEmpty() && host.ledger.passwords.secrets.isEmpty())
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
        val request = host.fake.operations("connectStandard").single()
        assertEquals(account.id to host.fake.accepted, request.getValue("expectedId").jsonPrimitive.content to request.getValue("appPassword").jsonPrimitive.content)
        assertFalse(setup.back())
    }
}

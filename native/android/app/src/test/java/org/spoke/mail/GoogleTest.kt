package org.spoke.mail

import android.app.Activity
import android.app.Application
import com.google.android.gms.auth.api.identity.AuthorizationClient
import com.google.android.gms.auth.api.identity.AuthorizationRequest
import com.google.android.gms.auth.api.identity.AuthorizationResult
import com.google.android.gms.auth.api.identity.ClearTokenRequest
import com.google.android.gms.common.ConnectionResult
import com.google.android.gms.common.api.ApiException
import com.google.android.gms.common.api.CommonStatusCodes
import com.google.android.gms.common.api.Status
import com.google.android.gms.tasks.Tasks
import java.lang.reflect.Proxy
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** What the app asks of Google Play services, and what it makes of the answer. */
@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class)
class GoogleTest {
    private val mail = "https://www.googleapis.com/auth/gmail.modify"
    private val address = "alex@northwind.example"
    private val requests = mutableListOf<AuthorizationRequest>()
    private val cleared = mutableListOf<String>()
    private var granted = listOf(mail, "openid", "https://www.googleapis.com/auth/userinfo.email")
    private var availability = ConnectionResult.SUCCESS
    private var clients = 0
    private var namedFailure: Status? = null
    private var cancelChooser = false
    /** Like Play services, this hands out the same token until it is cleared. */
    private val services = Proxy.newProxyInstance(javaClass.classLoader, arrayOf(AuthorizationClient::class.java)) { _, method, arguments ->
        when (method.name) {
            "authorize" -> {
                val request = arguments[0] as AuthorizationRequest
                requests += request
                val failure = namedFailure?.takeIf { request.account != null }
                if (request.account == null && cancelChooser) Tasks.forCanceled<AuthorizationResult>()
                else if (failure != null) Tasks.forException<AuthorizationResult>(ApiException(failure))
                else Tasks.forResult(AuthorizationResult(null, "token ${cleared.size}", null, granted, null, null, null))
            }
            "clearToken" -> { cleared += (arguments[0] as ClearTokenRequest).token; Tasks.forResult<Void>(null) }
            else -> error(method.name)
        }
    } as AuthorizationClient
    private val google = Google({ availability }) { clients++; services }
    private suspend fun ask(email: String?) =
        google.ask(Robolectric.buildActivity(Activity::class.java).get(), email, { error("Nothing to confirm") }) {}

    @Test fun asksForMailAndTheAccountAndNothingElse() = runBlocking {
        ask(null); ask(address); google.silent(address)
        assertEquals(3, requests.size)
        for (request in requests) {
            assertEquals(listOf("openid", "email", mail), request.requestedScopes.map { it.scopeUri })
            assertTrue(request.optOutIncludingGrantedScopes)
            assertFalse(request.isOfflineAccessRequested)
        }
        // A new mailbox lets the person choose. After that every request names the address it is for.
        assertEquals(AuthorizationRequest.Prompt.SELECT_ACCOUNT, requests.first().prompt)
        assertEquals(listOf(null, address, address), requests.map { it.account?.name })
    }

    @Test fun localCleanupNeverContactsPlayServices() = runBlocking {
        val local = Google({ error("Cleanup must not check Play services") }) {
            error("Cleanup must not request or revoke Google access")
        }
        assertTrue(local.stored().isEmpty())
        local.clear(address)
    }

    @Test fun mailAccessIsRequiredAndAnUnlistedIdIsLeftToTheEngine() = runBlocking {
        granted = listOf(mail)
        assertEquals("token 0", ask(null).token)
        granted = listOf("openid", "email")
        assertEquals("denied", runCatching { ask(null) }.exceptionOrNull()?.code)
        assertEquals(listOf("token 0"), cleared)
    }

    @Test fun unavailablePlayServicesStopsSignInAndReconnectBeforeOpeningTheClient() = runBlocking {
        for ((status, code) in mapOf(
            ConnectionResult.SERVICE_INVALID to "playServicesInvalid",
            ConnectionResult.SERVICE_MISSING to "playServicesMissing",
            ConnectionResult.SERVICE_DISABLED to "playServicesDisabled",
            ConnectionResult.SERVICE_VERSION_UPDATE_REQUIRED to "playServicesOutdated",
            ConnectionResult.SERVICE_UPDATING to "playServicesUpdating",
            ConnectionResult.INTERNAL_ERROR to "signin",
        )) {
            availability = status
            for (email in listOf(null, address))
                assertEquals(code, runCatching { ask(email) }.exceptionOrNull()?.code)
        }
        assertEquals(0, clients)
        availability = ConnectionResult.SUCCESS
        assertEquals("token 0", ask(address).token)
    }

    @Test fun serviceFailureAfterTheCheckDoesNotAskForAnotherAccount() = runBlocking {
        namedFailure = Status(ConnectionResult(ConnectionResult.SERVICE_INVALID), "Connection failed")
        assertEquals("playServicesInvalid", runCatching { ask(address) }.exceptionOrNull()?.code)
        availability = ConnectionResult.SERVICE_INVALID
        assertEquals("playServicesInvalid", runCatching { google.silent(address) }.exceptionOrNull()?.code)
        assertEquals(listOf(address, address), requests.map { it.account?.name })
    }

    @Test fun missingOrSignedOutAccountCanBeChosenOnlyDuringSignIn() = runBlocking {
        for (status in listOf(CommonStatusCodes.INVALID_ACCOUNT, CommonStatusCodes.SIGN_IN_REQUIRED)) {
            requests.clear()
            namedFailure = Status(status)
            assertEquals("token 0", ask(address).token)
            assertEquals("unauthorized", runCatching { google.silent(address) }.exceptionOrNull()?.code)
            assertEquals(listOf(address, null, address), requests.map { it.account?.name })
        }
    }

    @Test fun cancellationAndNetworkFailureDoNotAskForAnotherAccount() = runBlocking {
        namedFailure = Status(CommonStatusCodes.CANCELED)
        assertEquals("googleAccount", runCatching { ask(address) }.exceptionOrNull()?.code)
        assertEquals("cancelled", runCatching { google.silent(address) }.exceptionOrNull()?.code)
        namedFailure = Status(CommonStatusCodes.NETWORK_ERROR)
        assertEquals("offline", runCatching { ask(address) }.exceptionOrNull()?.code)
        assertEquals(listOf(address, address, address), requests.map { it.account?.name })
    }

    @Test fun aCanceledTaskBeforeConsentOffersAccountSetupAndAllowsRetry() = runBlocking {
        namedFailure = Status(CommonStatusCodes.INVALID_ACCOUNT)
        cancelChooser = true
        assertEquals("googleAccount", runCatching { ask(address) }.exceptionOrNull()?.code)
        assertEquals(listOf(address, null), requests.map { it.account?.name })
        cancelChooser = false
        assertEquals("token 0", ask(address).token)
    }

    @Test fun refusedTokenIsNotHandedOutAgain() = runBlocking {
        google.refused(google.silent(address).token)
        assertEquals("token 1", google.silent(address).token)
    }
}

package org.spoke.mail

import android.app.Activity
import android.app.Application
import com.google.android.gms.auth.api.identity.AuthorizationClient
import com.google.android.gms.auth.api.identity.AuthorizationRequest
import com.google.android.gms.auth.api.identity.AuthorizationResult
import com.google.android.gms.auth.api.identity.ClearTokenRequest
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
    /** The status that requests naming an address fail with. */
    private var unknown: Int? = null
    /** Like Play services, this hands out the same token until it is cleared. */
    private val services = Proxy.newProxyInstance(javaClass.classLoader, arrayOf(AuthorizationClient::class.java)) { _, method, arguments ->
        when (method.name) {
            "authorize" -> {
                val request = arguments[0] as AuthorizationRequest
                requests += request
                val failure = unknown?.takeIf { request.account != null }
                if (failure != null) Tasks.forException<AuthorizationResult>(ApiException(Status(failure)))
                else Tasks.forResult(AuthorizationResult(null, "token ${cleared.size}", null, granted, null, null, null))
            }
            "clearToken" -> { cleared += (arguments[0] as ClearTokenRequest).token; Tasks.forResult<Void>(null) }
            else -> error(method.name)
        }
    } as AuthorizationClient
    private val google = Google { services }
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
        val local = Google { error("Cleanup must not request or revoke Google access") }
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

    @Test fun addressThatIsGoneLetsThePersonChooseTheAccount() = runBlocking {
        unknown = CommonStatusCodes.INVALID_ACCOUNT
        assertEquals("token 0", ask(address).token)
        assertEquals(listOf(address, null), requests.map { it.account?.name })
        // Without a person there is no one to ask, and being offline says nothing about the address.
        assertEquals("unauthorized", runCatching { google.silent(address) }.exceptionOrNull()?.code)
        unknown = CommonStatusCodes.NETWORK_ERROR
        assertEquals("offline", runCatching { ask(address) }.exceptionOrNull()?.code)
        assertEquals(4, requests.size)
    }

    @Test fun refusedTokenIsNotHandedOutAgain() = runBlocking {
        google.refused(google.silent(address).token)
        assertEquals("token 1", google.silent(address).token)
    }
}

package org.spoke.mail

import android.app.Activity
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import com.google.android.gms.auth.api.identity.AuthorizationRequest
import com.google.android.gms.auth.api.identity.AuthorizationResult
import com.google.android.gms.auth.api.identity.ClearTokenRequest
import com.google.android.gms.auth.api.identity.Identity
import com.google.android.gms.common.api.ApiException
import com.google.android.gms.common.api.CommonStatusCodes
import com.google.android.gms.common.api.Scope
import com.microsoft.identity.client.AcquireTokenParameters
import com.microsoft.identity.client.AcquireTokenSilentParameters
import com.microsoft.identity.client.AuthenticationCallback
import com.microsoft.identity.client.IAuthenticationResult
import com.microsoft.identity.client.Prompt
import com.microsoft.identity.client.PublicClientApplication
import com.microsoft.identity.client.exception.MsalClientException
import com.microsoft.identity.client.exception.MsalDeclinedScopeException
import com.microsoft.identity.client.exception.MsalException
import com.microsoft.identity.client.exception.MsalServiceException
import com.microsoft.identity.client.exception.MsalUiRequiredException
import com.microsoft.identity.client.exception.MsalUserCancelException
import java.io.File
import java.io.IOException
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.tasks.await

/** [identifier] names the sign-in inside the provider's library. Google uses the mailbox address instead. */
internal class Grant(val token: String, val identifier: String = "")

/** A provider's sign-in library. Implementations only translate. [Authorization] holds the rules. */
internal interface SignIn {
    val available: Boolean
    /** Opens the provider's sign-in. [late] runs if it completes after the request was given up. */
    suspend fun ask(activity: Activity, email: String?, resolve: suspend (PendingIntent) -> Intent?, late: () -> Unit): Grant
    suspend fun silent(identifier: String): Grant
    /** Every sign-in the library keeps for this app. */
    suspend fun stored(): List<String>
    suspend fun clear(identifier: String)
}

/** Pairs mailboxes with provider sign-ins, and removes sign-ins that belong to no mailbox. */
internal class Authorization(
    private val ledger: Ledger, private val libraries: Map<Provider, SignIn>,
    private val scope: CoroutineScope, private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    private val attempt = Mutex()
    /** Mailboxes and their sign-ins change together, one at a time. */
    private val lock = Mutex()

    fun available(provider: Provider) = libraries.getValue(provider).available

    suspend fun connect(engine: Engine, provider: Provider, expected: Account? = null,
                        ask: suspend SignIn.(late: () -> Unit) -> Grant): Account = attempt.withLock {
        val library = libraries.getValue(provider)
        val microsoft = provider == Provider.graph
        // Microsoft's library stores a sign-in before this app can judge it. Record the check first,
        // so a rejected or interrupted attempt is cleared even after a restart.
        if (microsoft) owe { copy(microsoft = true) }
        try {
            if (expected != null && expected.provider != provider) throw MailError("wrongAccount")
            val grant = library.ask {
                scope.launch { if (microsoft) runCatching { owe { copy(microsoft = true) } }; settle(engine) }
            }
            lock.withLock {
                val account = engine.connect(provider, grant.token, expected?.id)
                if (microsoft) withContext(io) { ledger.bind(account.id, grant.identifier) }
                account
            }
        } finally {
            withContext(NonCancellable) { lock.withLock { reconcile(engine) } }
        }
    }

    suspend fun refresh(engine: Engine, account: Account, query: String? = null): SyncResult = lock.withLock {
        val current = engine.accounts().find { it.id == account.id && !it.sample } ?: throw MailError("wrongAccount")
        val library = libraries.getValue(current.provider)
        if (!library.available) throw MailError("unregistered")
        val identifier = if (current.provider == Provider.gmail) current.email else withContext(io) {
            runCatching { ledger.identifier(current.id) }.getOrElse { throw MailError("unauthorized") }
        }
        val grant = library.silent(identifier)
        if (current.provider == Provider.graph && grant.identifier != identifier) throw MailError("wrongAccount")
        if (query == null) engine.sync(current.id, grant.token) else engine.remoteSearch(current.id, grant.token, query)
    }

    /** Returns whether the saved sign-in is gone too. If not, the debt is on disk and [settle] can finish it later. */
    suspend fun remove(engine: Engine, account: Account, discardUnsent: Boolean): Boolean {
        lock.withLock {
            if (account.provider == Provider.graph) owe { copy(microsoft = true) }
            else owe { copy(google = google + account.email) }
            try { engine.remove(account.id, discardUnsent) }
            catch (e: MailError) {
                // Deleting files can fail after the mailbox itself is gone.
                if (engine.accounts().any { it.id == account.id }) throw e
            }
        }
        return settle(engine)
    }

    /** Clears sign-ins left by a removed mailbox or an unfinished attempt. Returns whether nothing is owed. */
    suspend fun settle(engine: Engine): Boolean {
        if (!attempt.tryLock()) return false // An open sign-in settles when it ends.
        try { return lock.withLock { reconcile(engine) } } finally { attempt.unlock() }
    }

    private suspend fun reconcile(engine: Engine): Boolean {
        try {
            val owed = withContext(io) { ledger.cleanup }
            if (owed == Cleanup()) return true
            val accounts = engine.accounts()
            if (owed.microsoft && available(Provider.graph)) {
                val library = libraries.getValue(Provider.graph)
                val kept = withContext(io) {
                    val (current, removed) = ledger.bound().partition { id -> accounts.any { it.id == id } }
                    removed.forEach(ledger::forget)
                    // One unreadable binding stops the check. Its sign-in must not look unused.
                    current.map(ledger::identifier)
                }
                library.stored().filterNot { it in kept }.forEach { library.clear(it) }
                owe { copy(microsoft = false) }
            }
            for (email in owed.google) {
                if (accounts.none { it.provider == Provider.gmail && it.email.equals(email, true) }) {
                    try { libraries.getValue(Provider.gmail).clear(email) }
                    // Any other answer means Google has no token left for this app.
                    catch (e: MailError) { if (e.code == "offline") continue }
                }
                owe { copy(google = google - email) }
            }
            return withContext(io) { ledger.cleanup } == Cleanup()
        } catch (e: CancellationException) { throw e }
        catch (_: Exception) { return false }
    }

    private suspend fun owe(change: Cleanup.() -> Cleanup) = withContext(io) {
        try { ledger.cleanup = ledger.cleanup.change() } catch (_: Exception) { throw MailError("storage") }
    }
}

internal class Google(private val app: Context) : SignIn {
    private val mail = "https://www.googleapis.com/auth/gmail.modify"
    private val client get() = Identity.getAuthorizationClient(app)
    override val available = BuildConfig.GOOGLE_REGISTERED

    private suspend fun authorize(email: String?): AuthorizationResult {
        val builder = AuthorizationRequest.builder().setRequestedScopes(listOf(Scope(mail)))
            .setOptOutIncludingGrantedScopes(true)
        if (email != null) builder.setAccount(android.accounts.Account(email, "com.google"))
        else builder.setPrompt(AuthorizationRequest.Prompt.SELECT_ACCOUNT)
        return client.authorize(builder.build()).await()
    }
    private suspend fun grant(result: AuthorizationResult): Grant {
        val token = result.accessToken?.takeIf(String::isNotBlank) ?: throw MailError("unauthorized")
        if (mail in result.grantedScopes) return Grant(token)
        forget(token)
        throw MailError("denied")
    }
    private suspend fun forget(token: String) {
        client.clearToken(ClearTokenRequest.builder().setToken(token).build()).await()
    }

    override suspend fun ask(activity: Activity, email: String?, resolve: suspend (PendingIntent) -> Intent?, late: () -> Unit) =
        translate("signin") {
            val result = authorize(email)
            grant(if (!result.hasResolution()) result else client.getAuthorizationResultFromIntent(
                resolve(requireNotNull(result.pendingIntent)) ?: throw MailError("cancelled")))
        }
    override suspend fun silent(identifier: String) = translate("unauthorized") {
        val result = authorize(identifier)
        if (result.hasResolution()) throw MailError("unauthorized")
        grant(result)
    }
    /** Google keeps tokens in Play services, where an app cannot list them. */
    override suspend fun stored() = emptyList<String>()
    override suspend fun clear(identifier: String) = translate("unauthorized") {
        authorize(identifier).accessToken?.let { forget(it) } ?: Unit
    }
}

internal class Microsoft(private val app: Context) : SignIn {
    private val scopes = listOf("Mail.ReadWrite", "Mail.Send", "User.Read")
    override val available = BuildConfig.MS_CLIENT.isNotEmpty()
    private val client by lazy {
        val redirect = "msauth://${app.packageName}/${Uri.encode(BuildConfig.MS_SIGNATURE)}"
        val config = File(app.noBackupFilesDir, "msal.json")
        config.writeText("""
            {
                "client_id": "${BuildConfig.MS_CLIENT}",
                "redirect_uri": "$redirect",
                "authorization_user_agent": "BROWSER",
                "account_mode": "MULTIPLE",
                "broker_redirect_uri_registered": false,
                "authorities": [{
                    "type": "AAD",
                    "audience": { "type": "AzureADandPersonalMicrosoftAccount" }
                }]
            }
        """.trimIndent())
        PublicClientApplication.createMultipleAccountPublicClientApplication(app, config)
    }

    private fun grant(result: IAuthenticationResult): Grant {
        if (scopes.any { wanted -> result.scope.none { it.substringAfterLast('/').equals(wanted, true) } })
            throw MailError("denied")
        return Grant(result.accessToken, result.account.id)
    }

    override suspend fun ask(activity: Activity, email: String?, resolve: suspend (PendingIntent) -> Intent?, late: () -> Unit) =
        translate("signin") {
            val client = withContext(Dispatchers.IO) { client }
            suspendCancellableCoroutine { answer ->
                val callback = object : AuthenticationCallback {
                    override fun onSuccess(value: IAuthenticationResult) {
                        if (answer.isActive) answer.resumeWith(runCatching { grant(value) }) else late()
                    }
                    override fun onError(error: MsalException) = answer.resumeWithException(error)
                    override fun onCancel() = answer.resumeWithException(MailError("cancelled"))
                }
                client.acquireToken(AcquireTokenParameters.Builder().startAuthorizationFromActivity(activity)
                    .withScopes(scopes).withPrompt(Prompt.SELECT_ACCOUNT).withLoginHint(email)
                    .withCallback(callback).build())
            }
        }
    override suspend fun silent(identifier: String) = withContext(Dispatchers.IO) {
        translate("unauthorized") {
            val account = client.getAccount(identifier)?.takeIf { it.id == identifier } ?: throw MailError("unauthorized")
            grant(client.acquireTokenSilent(AcquireTokenSilentParameters.Builder().forAccount(account)
                .fromAuthority(account.authority).withScopes(scopes).build()))
        }
    }
    override suspend fun stored() = withContext(Dispatchers.IO) { client.accounts.map { it.id } }
    override suspend fun clear(identifier: String) = withContext(Dispatchers.IO) {
        client.getAccount(identifier)?.let { check(it.id == identifier && client.removeAccount(it)) } ?: Unit
    }
}

private inline fun <T> translate(otherwise: String, action: () -> T): T =
    try { action() }
    catch (e: CancellationException) { throw e }
    catch (e: Exception) { throw signInError(e, otherwise) }

/** Says what a person can do about a provider library's error. [otherwise] covers the rest. */
internal fun signInError(error: Throwable, otherwise: String): MailError = when (error) {
    is MailError -> error
    is IOException -> MailError("offline")
    is ApiException -> MailError(when (error.statusCode) {
        CommonStatusCodes.NETWORK_ERROR, CommonStatusCodes.TIMEOUT, CommonStatusCodes.CONNECTION_SUSPENDED_DURING_CALL -> "offline"
        CommonStatusCodes.CANCELED -> "cancelled"
        CommonStatusCodes.SIGN_IN_REQUIRED, CommonStatusCodes.RESOLUTION_REQUIRED -> "unauthorized"
        else -> otherwise
    })
    is MsalUserCancelException -> MailError("cancelled")
    is MsalDeclinedScopeException -> MailError("denied")
    is MsalUiRequiredException -> MailError("unauthorized")
    is MsalServiceException -> MailError(when {
        error.httpStatusCode == 429 -> "rateLimited"
        error.httpStatusCode >= 500 -> "offline"
        error.errorCode == MsalServiceException.ACCESS_DENIED -> "denied"
        else -> otherwise
    })
    is MsalClientException -> MailError(when (error.errorCode) {
        MsalClientException.DEVICE_NETWORK_NOT_AVAILABLE, MsalClientException.IO_ERROR -> "offline"
        else -> otherwise
    })
    else -> MailError(otherwise)
}

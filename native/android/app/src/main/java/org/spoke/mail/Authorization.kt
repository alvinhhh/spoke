package org.spoke.mail

import android.app.Activity
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import com.google.android.gms.auth.api.identity.AuthorizationClient
import com.google.android.gms.auth.api.identity.AuthorizationRequest
import com.google.android.gms.auth.api.identity.AuthorizationResult
import com.google.android.gms.auth.api.identity.ClearTokenRequest
import com.google.android.gms.auth.api.identity.Identity
import com.google.android.gms.common.ConnectionResult
import com.google.android.gms.common.GoogleApiAvailability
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
    /** The provider turned this token down, so the library must not hand it out again. */
    suspend fun refused(token: String)
}

/** Pairs mailboxes with provider sign-ins or app passwords, and removes those that belong to no mailbox. */
internal class Authorization(
    private val ledger: Ledger, private val libraries: Map<Provider, SignIn>,
    private val scope: CoroutineScope, private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    private val attempt = Mutex()
    /** Mailboxes and their sign-ins change together, one at a time. */
    private val lock = RefreshGate()

    /** Mail servers need no registration, so every build can use them. */
    fun available(provider: Provider) = provider.standard || libraries.getValue(provider).available

    suspend fun connect(engine: Engine, provider: Provider, expected: Account? = null,
                        onIncomplete: () -> Unit = {},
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
                enroll(engine, provider, expected, if (microsoft) ledger.microsoft else null, grant.identifier, onIncomplete) {
                    Enrollment(library.offer(grant) { engine.connect(provider, grant.token, expected?.id) })
                }
            }
        } catch (failure: Exception) {
            withContext(NonCancellable) { lock.withLock { reconcile(engine) } }
            throw failure
        }
    }

    /** Only the mode leaves the IO worker. An unreadable record can still be replaced. */
    suspend fun savedSmtpMode(id: String): Boolean? = lock.withLock {
        withContext(io) {
            try { ServerPasswords.usesSeparateSmtpPassword(ledger.passwords.read(id)) }
            catch (e: CancellationException) { throw e }
            catch (_: Exception) { null }
        }
    }

    /** Retry the stored credentials when neither password is supplied. Replace both only after sign-in. */
    suspend fun connect(engine: Engine, servers: MailServerSettings, password: String?, expected: Account? = null,
                        outgoingPassword: String? = null, retrySeparate: Boolean? = null,
                        onIncomplete: () -> Unit = {}): Account = lock.withLock {
        val credentials = when {
            password != null -> ServerPasswords(password, outgoingPassword)
            outgoingPassword == null && expected != null -> passwords(expected.id).also {
                // The record may have changed since the user reviewed the two destinations.
                if (retrySeparate != null && retrySeparate != (it.outgoing != null)) throw MailError("appPassword")
            }
            else -> throw MailError("appPassword")
        }
        enroll(engine, servers.provider, expected, ledger.passwords, credentials.vaultRecord(), onIncomplete) {
            engine.prepareStandard(servers, credentials, expected?.id)
        }
    }

    /** Called under [lock]. JNI can commit a mailbox even when cancellation prevents delivery of its ID. */
    private suspend fun enroll(engine: Engine, provider: Provider, expected: Account?, shelf: Shelf?,
                               secret: String, onIncomplete: () -> Unit, connect: suspend () -> Enrollment): Account {
        val existing = mailboxIds(engine)
        var connectedId: String? = null
        var newPassword = false
        try {
            val enrollment = connect()
            val account = enrollment.account
            val receipt = enrollment.receipt
            connectedId = account.id
            // A receipt identifies an existing mailbox even if it was absent from the snapshot.
            if (receipt != null) existing += account.id
            currentCoroutineContext().ensureActive()
            if (provider.standard && account.id in existing && receipt == null) throw MailError("internal")
            if (shelf != null) withContext(io) {
                try {
                    // A previous rollback can leave a mailbox without a credential.
                    newPassword = provider.standard && (account.id !in existing || account.id !in shelf.ids())
                    currentCoroutineContext().ensureActive()
                    shelf.write(account.id, secret)
                } catch (e: CancellationException) { throw e }
                catch (_: Exception) { throw MailError("storage") }
                if (receipt != null) {
                    // A first password can still be rolled back. A replacement has committed.
                    // Confirm here before returning from IO can discard the result on cancellation.
                    if (newPassword) currentCoroutineContext().ensureActive()
                    withContext(NonCancellable) {
                        engine.resumeStandard(account.id, receipt)
                        newPassword = false
                    }
                }
            }
            if (!provider.standard) reconcile(engine)
            currentCoroutineContext().ensureActive()
            return account
        } catch (failure: Exception) {
            withContext(NonCancellable) {
                var incomplete = false
                try {
                    // Only one enrollment can run. If the result was lost, require one unambiguous new mailbox.
                    val id = connectedId ?: engine.accounts().singleOrNull {
                        !it.sample && it.provider == provider && it.id !in existing && (expected == null || it.id == expected.id)
                    }?.id
                    if (id != null && id !in existing) {
                        // Cancellation may have arrived as reconciliation finished clearing the original record.
                        if (provider == Provider.graph && connectedId != null) runCatching { owe { copy(microsoft = true) } }
                        engine.remove(id, discardUnsent = false)
                    }
                } catch (cleanup: Exception) {
                    failure.addSuppressed(cleanup)
                    // A lost response to Remove can still mean the mailbox is gone.
                    incomplete = runCatching { (mailboxIds(engine) - existing).isNotEmpty() }.getOrDefault(true)
                }
                // Even if unsent mail prevents removal, a canceled enrollment
                // must not leave a new app password available for background sync.
                if (newPassword && connectedId != null) {
                    try {
                        withContext(io) {
                            val ids = ledger.passwords.ids()
                            if (connectedId in ids) ledger.passwords.keepOnly(ids - connectedId)
                        }
                    } catch (cleanup: Exception) {
                        failure.addSuppressed(cleanup)
                        incomplete = true
                    }
                }
                if (incomplete) onIncomplete()
            }
            throw failure
        }
    }
    private suspend fun passwords(id: String) = withContext(io) {
        val record = runCatching { ledger.passwords.read(id) }.getOrElse { throw MailError("appPassword") }
        ServerPasswords.restore(record)
    }

    /** A sync already in flight may replace the offer. Wait for it to finish,
     * then validate the original mailbox and challenge under the same lock. */
    suspend fun confirmAddress(engine: Engine, expected: Account, change: AddressChange, now: () -> Long): Account =
        lock.withLock {
            val current = connected(engine, expected)
            if (current.provider != expected.provider || current.email != expected.email) throw MailError("conflict")
            engine.confirmAddress(current, change, now)
        }

    /** Sends what is due and fetches new mail. With [background], one call fetches several pages in a short time. */
    suspend fun refresh(engine: Engine, account: Account, background: Boolean = false,
                        inboxFirst: Boolean = false): SyncResult = lock.withLock(account.id) {
        val current = connected(engine, account)
        val id = current.id
        if (current.provider.standard) {
            val credentials = passwords(id)
            try { engine.syncStandard(id, credentials, background) } catch (e: MailError) {
                throw when (e.code) { "unauthorized" -> MailError("appPassword"); "denied" -> MailError("serverDenied"); else -> e }
            }
        } else withToken(current) { token ->
            if (background) engine.backgroundSync(id, token)
            else engine.sync(id, token, inboxFirst = inboxFirst && current.provider == Provider.graph &&
                account.provider == current.provider && account.email == current.email)
        }
    }
    suspend fun checkReplies(engine: Engine, account: Account, needed: suspend () -> Boolean) =
        receive(engine, account, needed) { engine.checkReplies(account, it) }

    suspend fun loadMessage(engine: Engine, account: Account, message: Message, onDispatch: () -> Unit = {},
                            needed: () -> Boolean) =
        receive(engine, account, { message.canLoad(account) && needed() }, syncAccount = account.id) {
            // Only the last eligibility check runs on the engine's mailbox lane.
            engine.loadMessage(account, message, it) {
                needed().also { accepted -> if (accepted) onDispatch() }
            }
        }

    /** A reminder or an open message can disappear while waiting for the lock or for a silent sign-in. */
    private suspend fun receive(
        engine: Engine, account: Account, needed: suspend () -> Boolean,
        syncAccount: String? = null, request: suspend (String) -> SyncResult,
    ): SyncResult? = lock.withLock(syncAccount) {
        suspend fun current() = !account.sample && engine.accounts().any {
            it.id == account.id && !it.sample && it.provider == account.provider && it.email == account.email
        } && needed()
        if (!current()) return@withLock null
        suspend fun submit(credential: String) = if (current()) request(credential) else null
        if (account.provider.standard) submit(passwords(account.id).incoming) else withToken(account, ::submit)
    }

    /** Asks the provider for matches that are not on this device yet. Mail servers offer no such search. */
    suspend fun search(engine: Engine, account: Account, query: String): SyncResult = lock.withLock {
        val current = connected(engine, account)
        withToken(current) { token -> engine.remoteSearch(current.id, token, query) }
    }
    private suspend fun connected(engine: Engine, account: Account) =
        engine.accounts().find { it.id == account.id && !it.sample } ?: throw MailError("wrongAccount")
    /** Makes one provider call with a current token for the mailbox. */
    private suspend fun <T> withToken(account: Account, use: suspend (String) -> T): T {
        val library = libraries[account.provider] ?: throw MailError("wrongAccount")
        if (!library.available) throw MailError("unregistered")
        val identifier = if (account.provider == Provider.gmail) account.email else withContext(io) {
            runCatching { ledger.microsoft.read(account.id) }.getOrElse { throw MailError("unauthorized") }
        }
        val grant = library.silent(identifier)
        if (account.provider == Provider.graph && grant.identifier != identifier) throw MailError("otherAccount")
        return library.offer(grant) { use(grant.token) }
    }

    /** Lets the engine [use] a token, and says what it means when the engine turns it down. */
    private suspend fun <T> SignIn.offer(grant: Grant, use: suspend () -> T): T = try { use() } catch (e: MailError) {
        // Otherwise trying again could use the same token until it expires.
        if (e.code == "unauthorized" || e.code == "denied") runCatching { refused(grant.token) }
        throw if (e.code == "wrongAccount") MailError("otherAccount") else e
    }

    /** Returns whether local credential cleanup is complete. [settle] retries unfinished work. */
    suspend fun remove(engine: Engine, account: Account, discardUnsent: Boolean): Boolean {
        lock.withLock {
            if (account.provider == Provider.graph) owe { copy(microsoft = true) }
            try { engine.remove(account.id, discardUnsent) }
            catch (e: MailError) {
                // Deleting files can fail after the mailbox itself is gone.
                if (engine.accounts().any { it.id == account.id }) throw e
            }
        }
        return settle(engine)
    }

    /** Clears sign-ins left by a removed mailbox or an unfinished attempt. Returns whether nothing is owed. */
    suspend fun settle(engine: Engine, onlyIfIdle: Boolean = false): Boolean {
        if (!attempt.tryLock()) return false // An open sign-in settles when it ends.
        return try {
            if (onlyIfIdle) lock.ifIdle { reconcile(engine) } ?: false
            else lock.withLock { reconcile(engine) }
        } finally { attempt.unlock() }
    }

    private suspend fun mailboxIds(engine: Engine) = engine.accounts().mapTo(mutableSetOf()) { it.id }

    private suspend fun reconcile(engine: Engine): Boolean {
        try {
            val ids = mailboxIds(engine)
            val owed = withContext(io) { ledger.passwords.keepOnly(ids); ledger.cleanup }
            if (owed == Cleanup()) return true
            if (owed.microsoft && available(Provider.graph)) {
                val library = libraries.getValue(Provider.graph)
                val kept = withContext(io) {
                    ledger.microsoft.keepOnly(ids)
                    // One unreadable binding stops the check. Its sign-in must not look unused.
                    ledger.microsoft.ids().map(ledger.microsoft::read)
                }
                library.stored().filterNot { it in kept }.forEach { library.clear(it) }
                owe { copy(microsoft = false) }
            }
            // Older versions queued addresses for token eviction. Never request a token to clear it.
            if (owed.google.isNotEmpty()) owe { copy(google = emptySet()) }
            return withContext(io) { ledger.cleanup } == Cleanup()
        } catch (e: CancellationException) { throw e }
        catch (_: Exception) { return false }
    }

    private suspend fun owe(change: Cleanup.() -> Cleanup) = withContext(io) {
        try { ledger.cleanup = ledger.cleanup.change() } catch (_: Exception) { throw MailError("storage") }
    }
}

/** Only ConnectionResult uses these values. The same numbers in an API status can mean something else. */
private fun playServicesError(result: Int?): String? = when (result) {
    ConnectionResult.SERVICE_INVALID -> "playServicesInvalid"
    ConnectionResult.SERVICE_MISSING -> "playServicesMissing"
    ConnectionResult.SERVICE_DISABLED -> "playServicesDisabled"
    ConnectionResult.SERVICE_VERSION_UPDATE_REQUIRED -> "playServicesOutdated"
    ConnectionResult.SERVICE_UPDATING -> "playServicesUpdating"
    else -> null
}

internal class Google(
    private val availability: suspend () -> Int,
    private val client: () -> AuthorizationClient,
) : SignIn {
    constructor(app: Context) : this(
        { withContext(Dispatchers.IO) { GoogleApiAvailability.getInstance().isGooglePlayServicesAvailable(app) } },
        { Identity.getAuthorizationClient(app) },
    )

    private val mail = "https://www.googleapis.com/auth/gmail.modify"
    /** Google's standard pair for identifying an account. The engine needs its permanent ID, because an address can pass to someone else. */
    private val identity = listOf("openid", "email")
    override val available = BuildConfig.GOOGLE_REGISTERED

    private suspend fun authorize(email: String?): AuthorizationResult {
        val builder = AuthorizationRequest.builder().setRequestedScopes((identity + mail).map { Scope(it) })
            .setOptOutIncludingGrantedScopes(true)
        if (email != null) builder.setAccount(android.accounts.Account(email, "com.google"))
        else builder.setPrompt(AuthorizationRequest.Prompt.SELECT_ACCOUNT)
        return client().authorize(builder.build()).await()
    }
    private suspend fun grant(result: AuthorizationResult): Grant {
        val token = result.accessToken?.takeIf(String::isNotBlank) ?: throw MailError("unauthorized")
        // Only mail access is required here. The engine reads the ID itself and refuses a token without one.
        if (mail in result.grantedScopes) return Grant(token)
        runCatching { refused(token) }
        throw MailError("denied")
    }
    override suspend fun refused(token: String) {
        client().clearToken(ClearTokenRequest.builder().setToken(token).build()).await()
    }

    // A device without a Google account can return CANCELED before it has
    // presented a chooser. A dismissal of the consent window is separate.
    private suspend fun chooseAccount(email: String?): AuthorizationResult {
        try {
            return authorize(email)
        } catch (e: CancellationException) {
            currentCoroutineContext().ensureActive()
            throw MailError("googleAccount")
        } catch (e: ApiException) {
            val failure = signInError(e, "signin")
            if (email != null && failure.code in setOf("signin", "unauthorized")) return chooseAccount(null)
            if (failure.code in setOf("cancelled", "unauthorized") ||
                e.statusCode == CommonStatusCodes.INVALID_ACCOUNT) throw MailError("googleAccount")
            throw failure
        }
    }

    override suspend fun ask(activity: Activity, email: String?, resolve: suspend (PendingIntent) -> Intent?, late: () -> Unit) =
        translate("signin") {
            // Check each attempt before creating the client. Only account consent may open a window.
            val status = availability()
            if (status != ConnectionResult.SUCCESS) throw MailError(playServicesError(status) ?: "signin")
            val result = chooseAccount(email)
            grant(if (!result.hasResolution()) result else client().getAuthorizationResultFromIntent(
                resolve(requireNotNull(result.pendingIntent)) ?: throw MailError("cancelled")))
        }
    override suspend fun silent(identifier: String) = translate("unauthorized") {
        val result = authorize(identifier)
        if (result.hasResolution()) throw MailError("unauthorized")
        grant(result)
    }
    /** Play services owns the tokens. Spoke stores no Google sign-in to clear. */
    override suspend fun stored() = emptyList<String>()
    override suspend fun clear(identifier: String) = Unit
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
    /** Signing in again replaces the token here, and a rejected sign-in is cleared as a whole. */
    override suspend fun refused(token: String) {}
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
        // Play services can fail to connect after the initial availability check.
        else -> playServicesError(error.status.connectionResult?.errorCode) ?: otherwise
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

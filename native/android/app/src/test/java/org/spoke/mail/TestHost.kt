package org.spoke.mail

import android.app.Activity
import android.app.Application
import android.app.PendingIntent
import android.content.ContentResolver
import android.content.Intent
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Runnable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.currentTime
import kotlin.coroutines.CoroutineContext

/** Secrets and debts in memory. Reading can be made to fail like a locked keystore. */
internal class FakeLedger : Ledger {
    inner class FakeShelf : Shelf {
        val secrets = mutableMapOf<String, String>()
        val unreadable = mutableSetOf<String>()
        override fun ids() = secrets.keys.toSet()
        override fun read(id: String) = if (id in unreadable) error("locked") else secrets.getValue(id)
        var afterWrite: () -> Unit = {}
        override fun write(id: String, secret: String) {
            check(writable)
            secrets[id] = secret
            afterWrite()
        }
        override fun keepOnly(ids: Set<String>) { if (secrets.keys.any { it !in ids }) check(writable); secrets.keys.retainAll(ids) }
    }
    override val microsoft = FakeShelf()
    override val passwords = FakeShelf()
    var writable = true
    var debts = Cleanup()
    override var cleanup: Cleanup
        get() = debts
        set(value) { check(writable); debts = value }
}

/** A provider library that keeps every sign-in it completes, as Microsoft's does. */
internal class FakeSignIn(override var available: Boolean = true) : SignIn {
    val kept = mutableListOf<String>()
    val refused = mutableListOf<String>()
    var clearing: (String) -> Unit = {}
    /** Answers [ask]. The sign-in is already stored when this runs. */
    var asking: suspend (late: () -> Unit) -> Grant = { throw MailError("cancelled") }
    var asked: String? = null
    override suspend fun ask(activity: Activity, email: String?, resolve: suspend (PendingIntent) -> Intent?, late: () -> Unit): Grant {
        asked = email
        return asking(late)
    }
    var beforeSilent: suspend () -> Unit = {}
    override suspend fun silent(identifier: String): Grant {
        beforeSilent()
        return Grant("token", identifier)
    }
    override suspend fun stored() = kept.toList()
    override suspend fun clear(identifier: String) { clearing(identifier); kept -= identifier }
    override suspend fun refused(token: String) { refused += token }
}

/** Everything the app takes from Android, under the test's control. */
internal open class TestHost(
    override val scope: CoroutineScope, io: CoroutineDispatcher, private val clock: () -> Long,
) : Host {
    val fake = FakeEngine { NOW + clock() }
    val engine = Engine(fake, 1, io)
    val ledger = FakeLedger()
    val google = FakeSignIn()
    val microsoft = FakeSignIn()
    val scheduled = mutableListOf<Long?>()
    var backgroundUnavailable = false
    var settings = Settings(sample = true)
    override val auth = Authorization(ledger, mapOf(Provider.gmail to google, Provider.graph to microsoft), scope, io)
    override val resolver: ContentResolver get() = error("No files in this test")
    override suspend fun engine(sample: Boolean): Engine {
        if (sample && fake.accounts.isEmpty()) fake.install()
        return engine
    }
    override suspend fun settings() = settings
    override fun save(settings: Settings) { this.settings = settings }
    override fun schedule(sample: Boolean, due: Long?) {
        check(!backgroundUnavailable)
        scheduled += due
    }
    override fun unschedule(sample: Boolean) { check(!backgroundUnavailable) }
    override fun now() = NOW + clock()
    override fun elapsed() = 1000 + clock()
}

/** A host on the test's virtual time. */
@OptIn(ExperimentalCoroutinesApi::class)
internal fun TestScope.testHost(): TestHost {
    val dispatcher = StandardTestDispatcher(testScheduler)
    // runTest cancels backgroundScope before draining virtual time. A detached
    // supervisor would keep recurring work alive forever during teardown.
    return TestHost(backgroundScope, dispatcher) {
        TimeUnit.MILLISECONDS.toSeconds(currentTime)
    }
}

internal val FASTMAIL = MailServerSettings(Provider.imap, "sam@fastmail.com", "sam@fastmail.com", "imap.fastmail.com", 993,
    "sam@fastmail.com", "smtp.fastmail.com", 465, startTls = false)
/** A connected mailbox at mail servers, with its app password stored. */
internal fun TestHost.atServers(servers: MailServerSettings = FASTMAIL) =
    Account("${servers.provider}-${servers.hashCode()}", servers.provider, servers.email, servers.email, emptyList(), "", false).also {
        fake.accounts += it; fake.servers[it.id] = servers; ledger.passwords.secrets[it.id] = fake.accepted
    }

/** Runs engine calls where they are made, so a screen has settled when a test looks at it. */
private object Inline : CoroutineDispatcher() {
    override fun dispatch(context: CoroutineContext, block: Runnable) = block.run()
}

/** Starts what the reader offers now. Tests of a held offer keep a [ReplyAnchor] instead. */
internal fun Mailbox.compose(accountId: String, mode: Mode, sender: String? = null) {
    if (mode == Mode.new) compose(accountId, sender)
    else replyAnchor()?.takeIf { it.owner.id == accountId }?.let { reply(it, mode, sender) }
}

/** Replaces the app when a test opens the real activity. */
internal class TestApp : Application(), Host {
    val host = TestHost(CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate), Inline) { 0 }
    override val scope get() = host.scope
    override val auth get() = host.auth
    override val resolver: ContentResolver get() = contentResolver
    override suspend fun engine(sample: Boolean) = host.engine(sample)
    override suspend fun settings() = host.settings()
    override fun save(settings: Settings) = host.save(settings)
    override fun schedule(sample: Boolean, due: Long?) = host.schedule(sample, due)
    override fun unschedule(sample: Boolean) = host.unschedule(sample)
    override fun now() = host.now()
    override fun elapsed() = host.elapsed()
}

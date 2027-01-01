package org.spoke.mail

import androidx.compose.runtime.*
import kotlinx.coroutines.*
import kotlinx.serialization.KSerializer
import kotlinx.serialization.Serializable
import kotlinx.serialization.descriptors.PrimitiveKind
import kotlinx.serialization.descriptors.PrimitiveSerialDescriptor
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder

/** A hint about the client that fetched the image. An unfamiliar category must not hide the load or become UI text. */
@Serializable(with = ImageLoadSource.Wire::class)
internal enum class ImageLoadSource(val note: String?) {
    unknown(null), phone("Possibly a phone"), tablet("Possibly a tablet"), computer("Possibly a computer"),
    proxy("Possibly an image proxy"), scanner("Possibly a scanner"), agent("Possibly an AI agent");

    object Wire : KSerializer<ImageLoadSource> {
        override val descriptor = PrimitiveSerialDescriptor("ImageLoadSource", PrimitiveKind.STRING)
        override fun serialize(encoder: Encoder, value: ImageLoadSource) = encoder.encodeString(value.name)
        override fun deserialize(decoder: Decoder): ImageLoadSource {
            val name = decoder.decodeString()
            return entries.firstOrNull { it.name == name } ?: unknown
        }
    }
}

@Serializable internal data class OpenActivityRow(
    val accountId: String, val eventId: String, val recipient: String?, val recipientCount: Int,
    val subject: String, val firstLoadAt: Long, val lastLoadAt: Long, val sample: Boolean, val threadId: String? = null,
    val lastLoadSource: ImageLoadSource? = null,
) {
    init {
        require(accountId.isNotBlank() && eventId.isNotBlank() && recipientCount >= 0)
        require(firstLoadAt >= 0 && lastLoadAt >= firstLoadAt)
    }
    val recipientLabel get() = when {
        recipientCount == 0 -> "Sent message"
        recipientCount == 1 && !recipient.isNullOrBlank() -> "To $recipient"
        recipientCount == 1 -> "To 1 recipient"
        else -> "To $recipientCount recipients"
    }
}

@Serializable internal data class OpenActivity(
    val accountId: String?, val enabled: Boolean, val partial: Boolean, val rows: List<OpenActivityRow>,
)

/** One visible scope. Cached reads stay local; only opening or refreshing asks an image service. */
internal class RecentOpens(
    private val scope: CoroutineScope,
    private val read: suspend (String?, Boolean, Boolean) -> OpenActivity,
) {
    var accountId by mutableStateOf<String?>(null); private set
    var enabled by mutableStateOf(false); private set
    // Each answer retires the rows before it, even when it reads the same. Navigation accepts only a row now shown.
    var rows by mutableStateOf<List<OpenActivityRow>?>(null, referentialEqualityPolicy()); private set
    var partial by mutableStateOf(false); private set
    var loading by mutableStateOf(false); private set
    var refreshing by mutableStateOf(false); private set
    var problem by mutableStateOf<String?>(null); private set
    private var owners: List<Account>? = null
    private var generation = 0L
    private var reader: Job? = null
    private var refreshRequested = false

    fun select(accountId: String?, accounts: List<Account>, force: Boolean = false) {
        if (!force && owners == accounts && this.accountId == accountId) return
        clear()
        this.accountId = accountId
        owners = accounts.toList()
        if (accounts.isNotEmpty() && (accountId == null || accounts.any { it.id == accountId })) load(status = true)
    }

    /** Retire in-flight answers before removing any visible data. */
    fun clear() {
        generation++
        reader?.cancel(); reader = null; refreshRequested = false
        enabled = false; rows = null; partial = false; problem = null; loading = false; refreshing = false
        owners = null
    }

    fun settingsChanged(account: String) {
        val accounts = owners ?: return
        if (accountId == null || accountId == account) select(accountId, accounts, force = true)
    }

    fun open() {
        if (!enabled || refreshing) return
        refreshRequested = true
        if (reader?.isActive != true) load(status = false)
    }

    fun refresh() = open()

    private fun load(status: Boolean) {
        val version = generation
        val id = accountId
        val accounts = owners ?: return
        loading = true
        reader = scope.launch {
            suspend fun ask(refresh: Boolean, statusOnly: Boolean): OpenActivity {
                val answer = read(id, refresh, statusOnly)
                ensureActive()
                if (version != generation) throw CancellationException()
                if (answer.accountId != id || answer.rows.any { row ->
                    val owner = accounts.find { it.id == row.accountId }
                    owner == null || owner.sample != row.sample || id != null && row.accountId != id
                }) throw MailError("wrongAccount")
                return answer
            }
            fun show(answer: OpenActivity) {
                enabled = answer.enabled
                partial = answer.enabled && answer.partial
                rows = if (answer.enabled) answer.rows.distinctBy { it.accountId to it.eventId }
                    .sortedByDescending { it.lastLoadAt } else null
                problem = null
            }
            try {
                if (status) {
                    val answer = ask(refresh = false, statusOnly = true)
                    enabled = answer.enabled
                    if (!enabled) return@launch
                }
                if (rows == null) {
                    try { show(ask(refresh = false, statusOnly = false)) }
                    catch (e: CancellationException) { throw e }
                    catch (e: Exception) { if (!refreshRequested) throw e else problem = e.code }
                }
                while (enabled && refreshRequested) {
                    refreshRequested = false
                    refreshing = true
                    show(ask(refresh = true, statusOnly = false))
                    refreshing = false
                }
            } catch (e: CancellationException) { throw e }
            catch (e: Exception) { if (version == generation) problem = e.code }
            finally {
                if (version == generation) { loading = false; refreshing = false; refreshRequested = false }
            }
        }
    }
}

/** Mail navigation and a mailbox's tracking settings have independent visible scopes. */
internal class OpenActivityPages(engine: Engine, private val scope: CoroutineScope) {
    private val read: suspend (String?, Boolean, Boolean) -> OpenActivity = engine::openActivity
    val mail = RecentOpens(scope, read)
    private val pages = mutableMapOf<String, RecentOpens>()
    fun of(account: Account) = pages.getOrPut(account.id) { RecentOpens(scope, read) }
    fun isSettingsPage(state: RecentOpens, accountId: String) = pages[accountId] === state
    fun settingsChanged(accountId: String) {
        mail.settingsChanged(accountId)
        pages[accountId]?.settingsChanged(accountId)
    }
    fun clear() { mail.clear(); pages.values.forEach { it.clear() }; pages.clear() }
}

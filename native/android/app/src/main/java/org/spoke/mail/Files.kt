package org.spoke.mail

import android.content.ContentResolver
import android.net.Uri
import android.provider.OpenableColumns
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.util.Base64
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/** The engine stores this much Base64 per draft, so all files share one total. */
private const val DRAFT_BUDGET = 32L * 1024 * 1024
/** Microsoft takes 4 MiB per submission, counted after the message has been encoded twice. */
private const val GRAPH_BUDGET = 2_800_000L
private const val FILE_COUNT = 100

private val Account.limitedByGraph get() = provider == Provider.graph && !sample
internal val Account.fileBudget get() = if (limitedByGraph) GRAPH_BUDGET else DRAFT_BUDGET
internal val Account.fileLimit get() = MailError(if (limitedByGraph) "graphLimit" else "attachmentLimit")
internal fun List<Attachment>.fits(budget: Long) = size <= FILE_COUNT && sumOf { it.data.length.toLong() } <= budget
/** Bytes that can still be added. Base64 turns three bytes into four. */
internal fun List<Attachment>.room(budget: Long) =
    if (size >= FILE_COUNT) 0 else (budget - sumOf { it.data.length.toLong() }).coerceAtLeast(0) / 4 * 3
internal val Attachment.bytes get() = data.length / 4L * 3 - data.takeLast(2).count { it == '=' }

private const val NAME_LENGTH = 180
/** A name the engine accepts: no path, quotes, control characters or text-direction overrides. */
internal fun safeFileName(raw: String): String {
    val name = raw.substringAfterLast('/').substringAfterLast('\\')
        .filter { !it.isISOControl() && it !in '\u202a'..'\u202e' && it !in '\u2066'..'\u2069' }
        .replace(':', '-').replace('"', '\'').trim().trim('.').ifBlank { return "attachment" }
    if (name.length <= NAME_LENGTH) return name
    val extension = name.substringAfterLast('.', "").takeIf { it.length in 1..12 }?.let { ".$it" }.orEmpty()
    return name.take(NAME_LENGTH - extension.length).trimEnd { it.isHighSurrogate() } + extension
}
private val MIME = Regex("""[a-z0-9!#&^_.+-]+/[a-z0-9!#&^_.+-]+""")
/** Files can report types with parameters, which would make the whole message invalid. */
internal fun safeMime(raw: String?) = raw?.substringBefore(';')?.trim()?.lowercase()
    ?.takeIf { it.length <= 127 && MIME.matches(it) } ?: "application/octet-stream"

/** Encodes while reading, and stops once the file is larger than [room]. */
internal fun InputStream.encode(room: Long, expected: Long = 0): String {
    val output = ByteArrayOutputStream((expected / 3 * 4 + 4).toInt())
    Base64.getEncoder().wrap(output).use { encoder ->
        val buffer = ByteArray(8192)
        var total = 0L
        while (true) {
            val count = read(buffer)
            if (count < 0) break
            total += count
            if (total > room) throw MailError("attachmentLimit")
            encoder.write(buffer, 0, count)
        }
    }
    return output.toString("ISO-8859-1")
}

internal suspend fun ContentResolver.pick(uri: Uri, room: Long): Attachment = withContext(Dispatchers.IO) {
    try {
        require(uri.scheme == ContentResolver.SCHEME_CONTENT)
        val columns = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
        val (name, size) = query(uri, columns, null, null, null)?.use { row ->
            if (!row.moveToFirst()) return@use null
            val (title, length) = columns.map(row::getColumnIndex)
            (if (title < 0) null else row.getString(title)) to (if (length < 0 || row.isNull(length)) 0 else row.getLong(length))
        } ?: (null to 0L)
        if (size > room) throw MailError("attachmentLimit")
        val data = requireNotNull(openInputStream(uri)).use { it.encode(room, size) }
        Attachment(safeFileName(name.orEmpty()), safeMime(getType(uri)), data)
    } catch (e: MailError) { throw e }
    catch (e: CancellationException) { throw e }
    catch (_: OutOfMemoryError) { throw MailError("memory") }
    catch (_: Exception) { throw MailError("attachment") }
}

internal suspend fun ContentResolver.export(uri: Uri, file: Attachment) = withContext(Dispatchers.IO) {
    try {
        requireNotNull(openOutputStream(uri, "wt")).use { it.write(Base64.getDecoder().decode(file.data)) }
    } catch (_: OutOfMemoryError) { throw MailError("memory") }
}

/** The picker can return after a rotation, a sync or a change of mailbox. Only the
 * random request ID goes into Android saved state. A process restart cancels it. */
internal class FilePicker {
    private var pending: Choice? = null
    private class Choice(val request: String, val account: String, val message: String, val index: Int, val version: String)

    fun begin(message: Message, index: Int): String? {
        val file = message.fileAt(index) ?: return null
        val request = java.util.UUID.randomUUID().toString()
        pending = Choice(request, message.accountId, message.id, index, file.version)
        return request
    }

    fun take(request: String?, message: Message): Int? {
        val choice = pending?.takeIf { it.request == request } ?: return null
        pending = null
        if (choice.account != message.accountId || choice.message != message.id ||
            choice.version != message.fileAt(choice.index)?.version) return null
        return choice.index
    }
}

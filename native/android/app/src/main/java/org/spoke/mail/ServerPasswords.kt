package org.spoke.mail

/** Only a null outgoing password means sharing. Two equal passwords can still be set separately. */
internal class ServerPasswords(val incoming: String, val outgoing: String? = null) {
    init {
        validate(incoming)
        if (outgoing != null) validate(outgoing)
    }

    override fun toString() = "ServerPasswords(<redacted>)"

    // Legacy passwords cannot contain LF. A final LF makes a truncated second field invalid.
    fun vaultRecord(): String = if (outgoing == null) incoming else "$PREFIX$incoming\n$outgoing\n"

    companion object {
        private const val PREFIX = "\nspoke-passwords-v1\n"
        private val invalid = Regex("""[\p{Cc}\p{Cs}]""") // Controls and unpaired UTF-16 surrogates.

        fun validate(value: String) {
            if (value.length > 1024 || value.isBlank() || invalid.containsMatchIn(value) ||
                value.encodeToByteArray().size > 1024) throw MailError("appPassword")
        }

        // Even an incomplete or unknown pair must never suggest sharing the incoming password.
        fun usesSeparateSmtpPassword(record: String) = record.startsWith('\n')

        /** Only the vault reader may interpret a stored value as a pair. */
        fun restore(record: String): ServerPasswords {
            if (!record.startsWith(PREFIX)) return ServerPasswords(record)
            val fields = record.removePrefix(PREFIX).split('\n', limit = 3)
            if (fields.size != 3 || fields.last().isNotEmpty()) throw MailError("appPassword")
            return ServerPasswords(fields[0], fields[1])
        }
    }
}

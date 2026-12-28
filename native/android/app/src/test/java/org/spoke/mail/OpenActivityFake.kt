package org.spoke.mail

import kotlinx.serialization.json.*

/** Local image-load history. The optional refresh is only a test callback. */
internal class FakeOpenActivity(private val engine: FakeEngine) {
    val rows = mutableListOf<OpenActivityRow>()
    var partial = false
    var refresh: () -> Unit = {}
    var enabled: (Account) -> Boolean = { account ->
        engine.tracking.defaults[account.id]?.let { it.pixel && it.origin != null } == true
    }

    fun answer(request: JsonObject): JsonElement {
        if (request.keys != setOf("op", "accountId", "refresh", "statusOnly")) throw MailError("invalid")
        val id = request.getValue("accountId").jsonPrimitive.contentOrNull
        val refresh = request.getValue("refresh").jsonPrimitive.boolean
        val statusOnly = request.getValue("statusOnly").jsonPrimitive.boolean
        val accounts = engine.accounts.filter { id == null || it.id == id }
        if (id != null && accounts.isEmpty()) throw MailError("unavailable")
        val shown = accounts.filter(enabled).map { it.id }.toSet()
        if (refresh && !statusOnly && accounts.any { it.id in shown && !it.sample }) this.refresh()
        return Json.encodeToJsonElement(OpenActivity(id, shown.isNotEmpty(), partial,
            if (statusOnly) emptyList() else rows.filter { it.accountId in shown }.sortedByDescending { it.lastLoadAt }))
    }
}

package io.intelligence.orbit

import org.json.JSONArray
import org.json.JSONObject
import java.net.URI
import java.util.UUID

internal typealias Obj = JSONObject
internal fun obj(vararg pairs: Pair<String, Any?>) =
    Obj().apply { pairs.forEach { (k, v) -> put(k, v ?: Obj.NULL) } }
internal fun JSONArray.objects() = List(length()) { getJSONObject(it) }
internal fun JSONArray.strings() = List(length()) { getString(it) }
internal fun Obj.list(key: String) = optJSONArray(key) ?: JSONArray()
internal fun Obj.child(key: String) = optJSONObject(key) ?: Obj().also { put(key, it) }
internal fun requestID() = UUID.randomUUID().toString().replace("-", "")
internal fun endpoint(address: String): String {
    val uri = URI(address.trim())
    require(uri.scheme == "https" && !uri.host.isNullOrEmpty() && uri.rawUserInfo == null &&
        uri.rawPath in listOf("", "/") && uri.rawFragment == null && uri.rawQuery == null)
    return uri.resolve("/native").toASCIIString()
}

internal const val LEASE = 86_400_000L
internal val corpusFeatures = setOf("read", "ask", "graph", "index", "resolve")
internal fun Obj.valid(now: Long) = has("validated") && now - getLong("validated") in 0L until LEASE

internal fun Obj.applyDelta(data: Obj, now: Long) {
    val rows = if (data.getBoolean("reset")) Obj() else child("rows")
    data.getJSONArray("deleted").strings().forEach { rows.remove(it) }
    data.getJSONArray("upserts").objects().forEach { rows.put(it.getString("key"), it) }
    put("rows", rows)
    for (field in listOf("features", "cursor", "pending", "targets", "revision", "draft")) {
        put(field, data.get(field))
    }
    val features = list("features").strings()
    if (!features.containsAll(corpusFeatures)) clearIndex()
    if ("goals" !in features) {
        remove("edit")
        remove("outbox")
    }
    put("validated", now)
}

internal fun Obj.clearIndex() {
    remove("docs")
    remove("stamp")
    remove("indexed")
}

internal fun Obj.search(query: String, now: Long): List<Obj> {
    if (!valid(now) || !has("indexed") || now - getLong("indexed") !in 0L until LEASE) return emptyList()
    val words = query.trim().split(Regex("\\s+")).filter(String::isNotEmpty)
    if (words.isEmpty()) return emptyList()
    return list("docs").objects().filter { doc ->
        words.all { word -> listOf("title", "text", "source").any { doc.optString(it).contains(word, true) } }
    }
}

internal fun Obj.stage(title: String, query: String, writes: JSONArray = JSONArray()) {
    require(title.isNotBlank() && query.isNotBlank() && title.length <= 120 && writes.length() <= 21)
    val queue = list("outbox")
    val body = obj("title" to title.trim(), "query" to query.trim(), "request_id" to requestID())
    if (writes.length() > 0) body.put("writes", writes)
    put("outbox", queue.put(body))
}

internal fun Obj.editDraft(text: String, base: String) {
    require(text.length <= 4096)
    put("edit", obj("draft" to text, "revision" to base, "request_id" to requestID()))
}

internal fun Obj.conflict(): Boolean {
    val edit = optJSONObject("edit") ?: return false
    return edit.getString("revision") != getString("revision") && edit.getString("draft") != getString("draft")
}

internal class Rejected(val status: Int) : Exception()

// A rejection belongs to one request. Transport failure interrupts the flush
// so the identical request can be retried after a lost acknowledgement.
internal fun Obj.flushGoals(submit: (Obj) -> Obj, checkpoint: () -> Unit): Rejected? {
    val queue = list("outbox")
    var firstFailure: Rejected? = null
    var index = 0
    while (index < queue.length()) {
        val item = queue.getJSONObject(index)
        try {
            val receipt = submit(item)
            check(receipt.getString("id") == item.getString("request_id"))
        } catch (e: Rejected) {
            if (e.status !in listOf(400, 403, 409)) throw e
            if (firstFailure == null) firstFailure = e
            index++
            continue
        }
        queue.remove(index)
        checkpoint()
    }
    return firstFailure
}

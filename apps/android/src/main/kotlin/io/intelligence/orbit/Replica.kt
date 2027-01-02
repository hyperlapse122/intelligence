package io.intelligence.orbit

import org.json.JSONArray
import org.json.JSONObject
import java.net.URI
import java.util.UUID
import kotlin.math.sqrt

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

internal const val MAX_OFFLINE_SECONDS = 86_400
internal const val DEFAULT_EVENT_LIMIT = 21
internal val corpusFeatures = setOf("read", "ask", "graph", "index", "resolve")
internal fun Obj.lease() = (optJSONObject("limits")?.optInt("offline_seconds", MAX_OFFLINE_SECONDS)
    ?: MAX_OFFLINE_SECONDS).coerceIn(0, MAX_OFFLINE_SECONDS) * 1000L
internal fun Obj.eventLimit(): Int {
    val limits = optJSONObject("limits") ?: return DEFAULT_EVENT_LIMIT
    val available = limits.optInt("budget", 24).coerceAtLeast(1) - 1
    return minOf(limits.optInt("events", DEFAULT_EVENT_LIMIT).coerceIn(0, 256), available)
}
internal fun Obj.valid(now: Long) = has("validated") && now - getLong("validated") in 0L until lease()
internal fun Obj.indexedAt() = optJSONObject("corpus")?.getLong("indexed") ?: optLong("indexed")

internal fun Obj.applyDelta(data: Obj, now: Long) {
    val rows = if (data.getBoolean("reset")) Obj() else child("rows")
    data.getJSONArray("deleted").strings().forEach { rows.remove(it) }
    data.getJSONArray("upserts").objects().forEach { rows.put(it.getString("key"), it) }
    put("rows", rows)
    for (field in listOf("features", "cursor", "pending", "targets", "revision", "draft")) {
        put(field, data.get(field))
    }
    put("admin", data.optBoolean("admin"))
    data.optJSONObject("limits")?.let { put("limits", it) }
    val features = list("features").strings()
    if (lease() == 0L || !features.containsAll(corpusFeatures)) clearIndex()
    if ("goals" !in features) {
        remove("edit")
        remove("outbox")
    }
    put("validated", now)
}

internal fun Obj.clearIndex() {
    remove("corpus")
    remove("docs")
    remove("stamp")
    remove("indexed")
}

internal fun Obj.applyCorpusDelta(data: Obj, now: Long) {
    val previous = optJSONObject("corpus")?.getJSONObject("documents")
    val docs = Obj()
    if (!data.getBoolean("reset") && previous != null) {
        previous.keys().forEach { docs.put(it, previous.getJSONObject(it)) }
    }
    data.getJSONArray("deleted").strings().forEach(docs::remove)
    data.getJSONArray("upserts").objects().forEach { doc ->
        val id = doc.getString("id")
        for (field in listOf("source", "title", "text")) doc.getString(field)
        doc.getJSONArray("vector")
        docs.put(id, doc)
    }
    val corpus = obj("cursor" to data.getString("cursor"), "indexed" to now, "documents" to docs)
    clearIndex()
    put("corpus", corpus)
}

internal fun Obj.search(query: String, now: Long): List<Obj> {
    val indexed = indexedAt()
    if (!valid(now) || indexed == 0L || now - indexed !in 0L until lease()) return emptyList()
    val words = query.trim().split(Regex("\\s+")).filter(String::isNotEmpty)
    if (words.isEmpty()) return emptyList()
    val docs = optJSONObject("corpus")?.getJSONObject("documents")
    val documents = docs?.let { index -> index.keys().asSequence().map(index::getJSONObject).toList() }
        ?: list("docs").objects()
    val matches = documents.map { doc ->
        words.count { word -> listOf("title", "text", "source").any { doc.optString(it).contains(word, true) } }
    }
    val vectors = documents.map { doc ->
        val vector = doc.list("vector")
        DoubleArray(vector.length()) { vector.getDouble(it) }
    }
    val queries = mutableMapOf<Int, DoubleArray>()
    for ((index, vector) in vectors.withIndex()) {
        if (matches[index] == 0 || vector.isEmpty()) continue
        val sum = queries.getOrPut(vector.size) { DoubleArray(vector.size) }
        for (component in vector.indices) sum[component] += vector[component]
    }
    val scores = vectors.map { vector ->
        val termVector = queries[vector.size] ?: return@map 0.0
        val norm = sqrt(vector.sumOf { it * it }) * sqrt(termVector.sumOf { it * it })
        if (norm > 0) vector.indices.sumOf { vector[it] * termVector[it] } / norm else 0.0
    }
    return documents.indices.filter { matches[it] == words.size || scores[it] > 0 }
        .sortedWith(compareByDescending<Int> { matches[it] == words.size }.thenByDescending { scores[it] })
        .map(documents::get)
}

internal fun Obj.stage(title: String, query: String, writes: JSONArray = JSONArray()) {
    require(title.isNotBlank() && query.isNotBlank() && title.length <= 120 && writes.length() <= eventLimit())
    val queue = list("outbox")
    val body = obj("title" to title.trim(), "query" to query.trim(), "request_id" to requestID())
    if (writes.length() > 0) body.put("writes", writes)
    put("outbox", queue.put(body))
}

// Apple and the server count Unicode scalars, not UTF-16 code units.
internal fun String.fitsDraft(): Boolean =
    length <= 8192 && codePointCount(0, length) <= 4096 &&
        codePoints().noneMatch { it in 0xD800..0xDFFF }

internal fun Obj.editDraft(text: String, revision: String, base: String? = null) {
    require(text.fitsDraft())
    val previous = optJSONObject("edit")
    if (previous?.optString("revision") == revision && previous.optString("draft") == text &&
        previous.optString("base_draft", "") == base.orEmpty()) return
    val edit = obj("draft" to text, "revision" to revision, "request_id" to requestID())
    (base ?: getString("draft").takeIf { revision == getString("revision") })
        ?.let { edit.put("base_draft", it) }
    put("edit", edit)
}

internal fun Obj.conflict(): Boolean {
    val edit = optJSONObject("edit") ?: return false
    val revision = getString("revision")
    return edit.getString("revision") != revision && edit.getString("draft") != getString("draft") &&
        (!edit.has("base_draft") || optString("conflict_revision") == revision)
}

internal class Rejected(val status: Int, val queued: Boolean = false) : Exception() {
    val retainLiveScope get() = queued || status == 409
}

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
            if (firstFailure == null) firstFailure = Rejected(e.status, queued = true)
            index++
            continue
        }
        queue.remove(index)
        checkpoint()
    }
    return firstFailure
}

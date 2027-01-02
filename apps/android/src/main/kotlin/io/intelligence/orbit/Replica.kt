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
internal fun Obj.indexLease(): Long {
    val corpus = optJSONObject("corpus") ?: return optLong("legacyLeaseMs").coerceIn(0L, lease())
    return corpus.optLong("leaseMs").coerceIn(0L, lease())
}
internal fun Obj.searchExpiry(local: Boolean): Long {
    val accountExpiry = getLong("validated") + lease()
    return if (local) minOf(accountExpiry, indexedAt() + indexLease()) else accountExpiry
}
internal fun Obj.indexedAt() = optJSONObject("corpus")?.getLong("indexed") ?: optLong("indexed")

internal fun goalAnswer(response: Obj): String {
    val results = response.optJSONObject("results") ?: return ""
    val details = Obj(results.toString())
    val reason = details.optJSONObject("reason")
    val answer = reason?.remove("answer") as? String ?: ""
    if (reason?.length() == 0) details.remove("reason")
    if (details.length() == 0) return answer
    return listOf(answer, "근거 및 단계별 결과\n" + details.toString(2))
        .filter { it.isNotEmpty() }.joinToString("\n\n")
}

internal fun Obj.applyDelta(data: Obj, now: Long) {
    val revision = data.optString("evidence_revision")
    val sameEvidence = optBoolean("agenda_incomplete") && revision.isNotEmpty() && revision == optString("evidence_revision") &&
        data.getJSONArray("features").strings().containsAll(list("features").strings())
    val rows = if (data.getBoolean("reset")) Obj() else child("rows")
    data.getJSONArray("deleted").strings().forEach { rows.remove(it) }
    data.getJSONArray("upserts").objects().forEach { rows.put(it.getString("key"), it) }
    put("rows", rows)
    put("target_groups", data.optJSONObject("target_groups") ?: Obj())
    for (field in listOf("features", "cursor", "pending", "targets", "revision", "draft")) {
        put(field, data.get(field))
    }
    put("evidence_revision", data.optString("evidence_revision"))
    if (data.isNull("zone")) remove("zone") else put("zone", data.getString("zone"))
    if (data.has("reports")) put("reports", data.getJSONArray("reports")) else remove("reports")
    put("admin", data.optBoolean("admin"))
    put("pending_incomplete", data.optBoolean("pending_incomplete"))
    put("agenda_incomplete", data.optBoolean("agenda_incomplete"))
    if (has("docs") && !has("legacyLeaseMs")) {
        put("legacyLeaseMs", if (has("validated")) lease() else 0L)
    }
    data.optJSONObject("limits")?.let { put("limits", it) }
    val features = list("features").strings()
    if (lease() == 0L || (optBoolean("agenda_incomplete") && !sameEvidence) || !features.containsAll(corpusFeatures)) clearIndex()
    if ("goals" !in features) {
        remove("edit")
        remove("outbox")
    }
    put("validated", now)
}

internal fun Obj.clearIndex() {
    remove("corpus")
    remove("legacyLeaseMs")
    remove("docs")
    remove("stamp")
    remove("indexed")
}

internal fun Obj.applyCorpusDelta(data: Obj, now: Long) {
    val previous = optJSONObject("corpus")?.getJSONObject("documents")
    val docs = Obj()
    var invalidated = data.getBoolean("reset") || data.getJSONArray("deleted").length() > 0
    if (!data.getBoolean("reset") && previous != null) {
        previous.keys().forEach { docs.put(it, previous.getJSONObject(it)) }
    }
    data.getJSONArray("deleted").strings().forEach(docs::remove)
    data.getJSONArray("upserts").objects().forEach { doc ->
        val id = doc.getString("id")
        for (field in listOf("source", "title", "text")) doc.getString(field)
        doc.getJSONArray("vector")
        if (docs.has(id)) invalidated = true
        docs.put(id, doc)
    }
    val corpus = obj("cursor" to data.getString("cursor"), "indexed" to now, "leaseMs" to lease(), "documents" to docs,
        "partial" to data.optBoolean("partial"))
    val revision = if (invalidated) UUID.randomUUID().toString()
        else optJSONObject("corpus")?.optString("revision").orEmpty()
    clearIndex()
    put("corpus", corpus.put("revision", revision))
}

internal fun Obj.search(query: String, now: Long): List<Obj> {
    val indexed = indexedAt()
    if (!valid(now) || indexed == 0L || now - indexed !in 0L until indexLease()) return emptyList()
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

internal fun String.validGoalText(limit: Int, multiline: Boolean = false): Boolean =
    length <= 2 * limit && isNotBlank() && codePointCount(0, length) <= limit &&
        codePoints().allMatch { point ->
            (point >= 32 && point !in 127..159 && point !in 0xD800..0xDFFF) ||
                (multiline && (point == 9 || point == 10))
        }

// goals._encoded emits ASCII JSON with a 92-byte fixed create envelope.
internal fun List<Obj>.validEvents(groups: Obj? = null): Boolean {
    fun cost(value: String) = value.fold(0) { sum, unit ->
        sum + when {
            unit.code !in 32..126 -> 6
            unit == '"' || unit == '\\' -> 2
            else -> 1
        }
    }
    val seen = mutableSetOf<List<Any>>()
    return all { event ->
        val target = event.opt("name") as? String ?: return false
        val action = event.optJSONObject("action") ?: return false
        val title = action.opt("title") as? String ?: return false
        val start = action.optLong("start", Long.MIN_VALUE)
        val end = action.optLong("end", Long.MIN_VALUE)
        target.isNotBlank() && title.validGoalText(4096) &&
            start >= -62135596800L && start < end && end <= 253402300799L &&
            92 + cost(target) + cost(title) + start.toString().length + end.toString().length <= 16384 &&
            seen.add(listOf(groups?.optString(target, target) ?: target, title, start, end))
    }
}

internal fun String.validGoalQuery(): Boolean {
    if (!validGoalText(4096, multiline = true)) return false
    val commands = setOf("조사", "연구", "검토", "계획", "research", "review", "plan")
    return ':' !in this || substringBefore(':').trim().lowercase() !in commands || substringAfter(':').isNotBlank()
}

// The editor can change during an online preflight. Event rows are added or removed as units.
internal data class GoalEdit(val title: String, val query: String, val events: List<Obj>, val replacing: String?)

internal fun Obj.stage(title: String, query: String, writes: JSONArray = JSONArray(), replacing: String? = null, team: String = "") {
    require(title.validGoalText(120) && query.validGoalQuery())
    require(writes.length() <= eventLimit())
    val events = List(writes.length()) { writes.getJSONObject(it) }
    require(events.validEvents(optJSONObject("target_groups")))
    if (has("targets")) require(events.all { it.getString("name") in list("targets").strings() })
    val queue = list("outbox")
    val body = obj("title" to title.trim(), "query" to query.trim(), "request_id" to requestID())
    if (writes.length() > 0) body.put("writes", writes)
    val request = Obj(body.toString()).put("action", "submit").put("team", team.ifEmpty { null } ?: Obj.NULL)
    require(request.toString().toByteArray().size <= 1024 * 1024)
    if (replacing == null) {
        put("outbox", queue.put(body))
    } else {
        val index = (0 until queue.length()).firstOrNull {
            queue.getJSONObject(it).getString("request_id") == replacing
        } ?: error("Queue changed")
        put("outbox", queue.put(index, body))
    }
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

internal fun Obj.keepsLiveAnswer(before: Obj): Boolean {
    val revision = optString("evidence_revision")
    val grants = list("features").strings()
    return revision.isNotEmpty() && revision == before.optString("evidence_revision") &&
        grants.containsAll(setOf("goals", "read")) && grants.containsAll(before.list("features").strings())
}

package io.intelligence.orbit

import org.json.JSONObject
import java.time.Instant
import java.time.LocalDateTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle

internal fun calendarStart(input: String, zone: ZoneId): Long? = runCatching {
    val local = LocalDateTime.parse(input.trim().replace(" ", "T"))
    val offsets = zone.rules.getValidOffsets(local)
    if (local.nano != 0 || offsets.isEmpty()) null else local.toEpochSecond(offsets.first())
}.getOrNull()

internal fun calendarDetails(expected: JSONObject, defaultZone: ZoneId = ZoneId.systemDefault()): List<String> {
    val change = expected.optJSONObject("change") ?: expected
    val event = change.optJSONObject("Create") ?: expected.optJSONObject("action")?.takeIf {
        it.optString("kind") == "event" && it.optString("verb") in setOf("create", "update")
    } ?: return emptyList()
    val zone = if (event.has("zone")) runCatching { ZoneId.of(event.getString("zone")) }.getOrNull() ?: return emptyList() else defaultZone
    val formatter = DateTimeFormatter.ofLocalizedDateTime(FormatStyle.MEDIUM).withZone(zone)
    return listOf("start" to "시작", "end" to "종료").mapNotNull { (key, label) ->
        val value = event.opt(key)
        if (value !is Number) null else runCatching {
            val instant = Instant.ofEpochSecond(value.toLong())
            "$label: ${formatter.format(instant)} (${zone.id}, ${zone.rules.getOffset(instant)})"
        }.getOrNull()
    }
}

package io.intelligence.orbit

import org.junit.Assert.*
import org.junit.Test

class InsightTest {
    @Test fun goalChoicesIncludeActionButHabitChoicesKeepName() {
        for (action in listOf("독서", "회의")) {
            val row = obj("kind" to "goal", "name" to "한국어", "action" to action)
            assertEquals("한국어 · $action", relationLabel(row))
        }
        assertEquals("한국어", relationLabel(obj("kind" to "habit", "name" to "한국어")))
    }

    @Test fun measurementReviewKeepsTimeAndOffset() {
        val row = Obj("""{"kind":"health","date":"2027-01-02","value":60}""")
        assertTrue(describe(row).contains("2027-01-02"))
        for (hour in listOf("08", "21")) {
            val timestamp = "2027-01-02T$hour:00:00+09:00"
            assertTrue(describe(row.put("measured_at", timestamp)).contains(timestamp))
        }
    }

    @Test fun refreshPayloadSchedulesOneInvalidation() {
        val payload = Obj(requireNotNull(javaClass.getResource("/orbit-refresh.json")).readText())
        var queued = 0
        handleRefresh(payload.keys().asSequence().associateWith { payload.getString(it) }) { queued++ }
        assertEquals(1, queued)
        handleRefresh(emptyMap()) { queued++ }
        handleRefresh(mapOf("refresh" to "0")) { queued++ }
        assertEquals(1, queued)
    }

    @Test fun measurementIsNumericAndKeepsItsIdAcrossRetries() {
        val values = mapOf("date" to "2027-01-01", "metric" to "거리", "value" to "2.5", "unit" to "km")
        val request = requireNotNull(personalRequest("health", "walk", values))
        assertEquals("save", request.getString("op"))
        val record = request.getJSONObject("record")
        assertEquals("walk", record.getString("id"))
        assertEquals(2.5, record.get("value"))
        assertNull(personalRequest("health", "walk", values + ("value" to "NaN")))
    }

    @Test fun calendarPlanRefersToExistingGoalWithoutSavingAnotherRecord() {
        val fields = mapOf("date" to "2027-01-02", "time" to "15:00", "minutes" to "30", "goal_id" to "walk")
        val request = requireNotNull(personalRequest("plan", "unused", fields))
        assertEquals("plan", request.getString("op"))
        assertEquals("unused", request.getString("operation"))
        assertEquals("walk", request.getString("goal_id"))
        assertEquals(30, request.get("minutes"))
        assertFalse(request.has("record"))
        assertNull(personalRequest("plan", "unused", fields + ("minutes" to "1441")))
        assertNull(personalRequest("plan", "unused", fields - "goal_id"))
    }

    @Test fun editingKeepsIdentityAndOriginalForConflictDetection() {
        val original = obj("kind" to "contact", "id" to "c", "name" to "Ada",
            "relationship" to "Friend", "phone" to "123")
        val fields = mapOf("name" to "Ada", "relationship" to "Friend",
            "email" to "ada@example.org", "phone" to "", "birthday" to "1991-01-01")
        val request = requireNotNull(personalRequest("contact", "c", fields, original))
        assertSame(original, request.get("expected"))
        val record = request.getJSONObject("record")
        assertEquals("c", record.getString("id"))
        assertFalse(record.has("phone"))
        assertEquals("123", original.getString("phone"))
        assertEquals("ada@example.org", record.getString("email"))
        assertNull(personalRequest("contact", "another", fields, original))
    }

    @Test fun sameDayMeasurementEditRetainsTime() {
        val original = obj("kind" to "health", "id" to "w", "date" to "2027-01-02",
            "measured_at" to "2027-01-02T09:00:00Z")
        val values = mapOf("metric" to "Weight", "unit" to "kg", "value" to "65")
        fun edit(date: String) = requireNotNull(personalRequest("health", "w",
            values + ("date" to date), original)).getJSONObject("record")
        assertEquals(original.getString("measured_at"), edit("2027-01-02").getString("measured_at"))
        assertFalse(edit("2027-01-03").has("measured_at"))
    }
}

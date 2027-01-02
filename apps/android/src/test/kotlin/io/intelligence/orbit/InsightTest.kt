package io.intelligence.orbit

import org.junit.Assert.*
import org.junit.Test

class InsightTest {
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
}

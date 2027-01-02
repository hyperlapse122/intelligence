package io.intelligence.orbit

import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import java.time.ZoneId

class CalendarDisplayTest {
    @Test fun rejectsClockGapAndAcceptsOverlap() {
        val zone = ZoneId.of("America/New_York")
        assertNull(calendarStart("2027-03-14 02:30", zone))
        assertEquals(java.time.Instant.parse("2027-03-14T07:30:00Z").epochSecond, calendarStart("2027-03-14 03:30", zone))
        assertEquals(java.time.Instant.parse("2027-11-07T05:30:00Z").epochSecond, calendarStart("2027-11-07 01:30", zone))
        assertNull(calendarStart("2027-04-01 12:30:00.125", zone))
        assertNull(calendarStart("invalid", zone))
    }
    @Test fun showsDatesForBothCalendarShapesAndIgnoresOtherActions() {
        val zone = ZoneId.of("UTC")
        val create = JSONObject("""{"change":{"Create":{"start":0,"end":3600,"zone":"Asia/Seoul"}}}""")
        val details = calendarDetails(create, zone)
        assertEquals(2, details.size)
        val update = JSONObject("""{"action":{"kind":"event","verb":"update","start":0,"end":3600}}""")
        assertEquals(2, calendarDetails(update, zone).size)
        assertTrue(details.all { it.contains("Asia/Seoul") })
        assertEquals(1, calendarDetails(JSONObject("""{"action":{"kind":"event","verb":"create","start":0}}"""), zone).size)
        assertTrue(calendarDetails(JSONObject("""{"Cancel":{"start":0}}"""), zone).isEmpty())
        assertTrue(calendarDetails(JSONObject("""{"Create":{"start":0,"zone":"bad"}}"""), zone).isEmpty())
    }
    @Test fun repeatedClockTimesHaveDistinctOffsets() {
        val data = JSONObject("""{"Create":{"start":1825565400,"end":1825569000,"zone":"America/New_York"}}""")
        val times = calendarDetails(data)
        assertTrue(times.first().contains("-04:00"))
        assertTrue(times.last().contains("-05:00"))
    }
}

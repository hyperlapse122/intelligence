package io.intelligence.orbit

import org.json.JSONArray
import org.junit.Assert.*
import org.junit.Test

class ReplicaTest {
    private fun delta(reset: Boolean, permissions: Set<String> = corpusFeatures + "goals") =
        obj("cursor" to "next", "reset" to reset, "features" to JSONArray(permissions),
            "pending" to JSONArray(), "targets" to JSONArray(), "revision" to "v1", "draft" to "",
            "upserts" to JSONArray(), "deleted" to JSONArray())

    @Test fun onlySecureOrigins() {
        assertEquals("https://example.org:123/native", endpoint("https://example.org:123/"))
        for (origin in listOf("http://example.org", "https://x@y", "https://x/path", "https://x?q=1")) {
            assertThrows(IllegalArgumentException::class.java) { endpoint(origin) }
        }
    }

    @Test fun mergeDeletionAndRecoveryAfterLostCursor() {
        val state = Obj()
        val initial = delta(true)
        initial.getJSONArray("upserts").put(obj("key" to "a")).put(obj("key" to "b"))
        state.applyDelta(initial, 123)
        val update = delta(false)
        update.getJSONArray("deleted").put("b")
        update.getJSONArray("upserts").put(obj("key" to "a", "status" to "completed"))
        state.applyDelta(update, 124)
        assertEquals(1, state.child("rows").length())
        assertEquals("completed",state.child("rows").getJSONObject("a").getString("status"))
        state.applyDelta(delta(true),125)
        assertEquals(0,state.child("rows").length())
    }

    @Test fun fullTextSearchExpiresEvenWhenAgendaRefreshes() {
        val state = obj("docs" to JSONArray().put(obj("title" to "Atlas", "text" to "기획 회의")), "indexed" to 100)
        state.applyDelta(delta(true), 200)
        assertEquals(1,state.search("기획 atlas", 230).size)
        assertTrue(state.search("기획", 100 + LEASE).isEmpty())
        assertTrue(state.search("기획", 90).isEmpty())
        state.applyDelta(delta(false,corpusFeatures - "resolve"),250)
        assertFalse(state.has("docs"))
    }

    @Test fun replayUsesSavedIdAndConflictKeepsBothVersions() {
        val state = Obj()
        state.applyDelta(delta(true),100)
        state.stage("계획","회의")
        state.editDraft("내 초안","v1")
        val stored = Obj(state.toString())
        stored.applyDelta(delta(false).put("revision","v2").put("draft","서버 초안"),110)
        assertTrue(stored.conflict())
        assertEquals("내 초안",stored.getJSONObject("edit").getString("draft"))
        assertEquals("서버 초안",stored.getString("draft"))
        assertEquals(state.list("outbox").getJSONObject(0).getString("request_id"),
            stored.list("outbox").getJSONObject(0).getString("request_id"))
        stored.applyDelta(delta(false,corpusFeatures),120)
        assertFalse(stored.has("outbox"))
        assertFalse(stored.has("edit"))
    }

    @Test fun rejectedItemDoesNotBlockLaterGoalsAndOnlyMatchingReceiptDequeues() {
        val state = Obj()
        state.stage("first", "one")
        state.stage("second", "two")
        var persisted = ""
        val error = state.flushGoals({ item ->
            if (item.getString("title") == "first") throw Rejected(400)
            obj("id" to item.getString("request_id"))
        }, { persisted = state.toString() })
        assertEquals(400, error?.status)
        val restored = Obj(persisted)
        assertEquals("first",restored.list("outbox").objects().single().getString("title"))
        assertThrows(IllegalStateException::class.java) {
            restored.flushGoals({ obj("id" to "wrong") }, { fail() })
        }
        assertThrows(java.io.IOException::class.java) {
            restored.flushGoals({ throw java.io.IOException() }, { fail() })
        }
        assertEquals(1,restored.list("outbox").length())
    }
}

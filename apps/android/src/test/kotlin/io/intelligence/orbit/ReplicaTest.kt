package io.intelligence.orbit

import org.json.JSONArray
import org.junit.Assert.*
import org.junit.Test

class ReplicaTest {
    @Test fun delayedGoalSaveOnlyMatchesUnchangedEditor() {
        val rows = mutableListOf(obj("name" to "home"))
        val sent = GoalEdit("회의", "준비", rows.toList(), "old")
        assertEquals(sent, GoalEdit("회의", "준비", rows.toList(), "old"))
        assertNotEquals(sent, sent.copy(title = "다음 회의"))
        assertNotEquals(sent, sent.copy(query = "준비 자료"))
        assertNotEquals(sent, sent.copy(replacing = null))
        rows.clear()
        assertNotEquals(sent, sent.copy(events = rows.toList()))
    }

    @Test fun liveManualAnswerRequiresUnchangedEvidenceAndGrants() {
        val before = obj("features" to JSONArray(listOf("goals","read","ask")), "evidence_revision" to "v1")
        assertTrue(before.keepsLiveAnswer(before))
        assertFalse(Obj(before.toString()).put("evidence_revision", "v2").keepsLiveAnswer(before))
        assertFalse(Obj(before.toString()).put("features", JSONArray(listOf("goals","read"))).keepsLiveAnswer(before))
        assertFalse(Obj().keepsLiveAnswer(before))
    }

    @Test fun partialCoverageClearsOnHealthyDelta() {
        val state = Obj()
        val delta = obj("reset" to false, "cursor" to "one", "deleted" to JSONArray(), "upserts" to JSONArray())
        state.applyCorpusDelta(delta.put("partial", true), 100)
        assertTrue(state.getJSONObject("corpus").getBoolean("partial"))
        delta.remove("partial")
        state.applyCorpusDelta(delta, 200)
        assertFalse(state.getJSONObject("corpus").getBoolean("partial"))
    }

    @Test fun removedEvidenceInvalidatesLiveViewsButAdditionsDoNot() {
        val state = Obj()
        fun apply(reset: Boolean, add: String, remove: String? = null): String {
            val doc = obj("id" to add, "title" to add, "source" to "notes", "text" to add, "vector" to JSONArray())
            state.applyCorpusDelta(obj("reset" to reset, "cursor" to add,
                "deleted" to JSONArray(listOfNotNull(remove)), "upserts" to JSONArray().put(doc)), 1)
            return state.getJSONObject("corpus").getString("revision")
        }
        val initial = apply(true, "a")
        assertEquals(initial, apply(false, "b"))
        val removed = apply(false, "c", "a")
        assertNotEquals(initial, removed)
        assertNotEquals(removed, apply(false, "b"))
    }

    @Test fun manualAnswerIncludesCitationsAndAdditionalSteps() {
        val response = Obj("""{"results":{"reason":{"answer":"Atlas [0]","evidence":[{"quote":"Ada"}]},"consolidate":{"memories":["Bob"]}}}""")
        val text = goalAnswer(response)
        assertTrue(text.startsWith("Atlas [0]"))
        assertTrue(text.contains("Ada") && text.contains("Bob"))
        assertEquals(text, goalAnswer(response))
    }

    private fun delta(reset: Boolean, permissions: Set<String> = corpusFeatures + "goals") =
        obj("cursor" to "next", "reset" to reset, "features" to JSONArray(permissions),
            "pending" to JSONArray(), "targets" to JSONArray(), "revision" to "v1", "draft" to "",
            "upserts" to JSONArray(), "deleted" to JSONArray())

    @Test fun sharedDraftCountsEmojiAsOneScalar() {
        val original = "a".repeat(4090) + "🎯".repeat(6)
        val shorter = original.dropLast(2)
        val state = obj("draft" to original, "revision" to "v1")
        assertTrue(original.fitsDraft())
        assertTrue("🎯".repeat(4096).fitsDraft())
        assertFalse(original.dropLast(1).fitsDraft())
        state.editDraft(shorter, "v1")
        val edit = state.getJSONObject("edit")
        assertEquals(original, edit.getString("base_draft"))
        assertEquals(shorter, edit.getString("draft"))
        assertThrows(IllegalArgumentException::class.java) { state.editDraft(original + "a", "v1") }
        assertSame(edit, state.getJSONObject("edit"))
    }

    @Test fun stagePreservesScalarBoundariesAndRejectsInvalidText() {
        val state = obj("limits" to obj("events" to 2))
        val title = "🌍".repeat(60) + "important"
        val query = "a".repeat(4094) + "🌍?"
        state.stage(title, query)
        val first = state.list("outbox").getJSONObject(0)
        assertEquals(title, first.getString("title"))
        assertEquals(query, first.getString("query"))
        for (invalid in listOf("계획: ", "Review:", query + "!", "a\rb", " ", "🌍".dropLast(1))) {
            assertThrows(IllegalArgumentException::class.java) { state.stage(title, invalid) }
        }
        assertThrows(IllegalArgumentException::class.java) { state.stage("a".repeat(121), query) }
        assertThrows(IllegalArgumentException::class.java) {
            state.stage(title, query, JSONArray().put(obj("action" to obj("title" to "a\nb"))))
        }
        assertEquals(1, state.list("outbox").length())
    }

    private fun testEvent(title: String) = obj("name" to "home",
        "action" to obj("title" to title, "start" to 1L, "end" to 2L))

    @Test fun eventSizeAndDuplicatesAreCheckedBeforeQueueing() {
        val state = obj("limits" to obj("events" to 2))
        for (items in listOf(listOf(testEvent("🌍".repeat(1400))), listOf(testEvent("A"), testEvent("A")))) {
            assertFalse(items.validEvents())
            assertThrows(IllegalArgumentException::class.java) { state.stage("a", "b", JSONArray(items)) }
        }
        assertFalse(state.has("outbox"))
        assertTrue(listOf(testEvent("A"), testEvent("B")).validEvents())
        val aliases = listOf(testEvent("A"), testEvent("A").put("name", "other"))
        assertFalse(aliases.validEvents(obj("other" to "home")))
    }

    @Test fun removedCalendarAllowsOnlyCorrectedResubmission() {
        val state = obj("limits" to obj("events" to 2), "targets" to JSONArray().put("home"))
        val batch = JSONArray().put(testEvent("A"))
        state.stage("one", "read", batch)
        val id = state.list("outbox").getJSONObject(0).getString("request_id")
        state.put("targets", JSONArray())
        assertThrows(IllegalArgumentException::class.java) { state.stage("one", "read", batch, id) }
        state.stage("one", "read", replacing = id)
        assertFalse(state.list("outbox").getJSONObject(0).has("writes"))
    }

    @Test fun correctionReplacesOnlyTheMatchingPendingGoal() {
        val state = obj()
        state.stage("first", "read")
        state.stage("second", "plan")
        val queue = state.list("outbox")
        val id = queue.getJSONObject(0).getString("request_id")
        state.stage("corrected", "read again", replacing = id)
        assertNotEquals(id, queue.getJSONObject(0).getString("request_id"))
        assertEquals("corrected", queue.getJSONObject(0).getString("title"))
        assertEquals("second", queue.getJSONObject(1).getString("title"))
        assertThrows(IllegalStateException::class.java) { state.stage("duplicate", "read again", replacing = id) }
        assertEquals(2, queue.length())
        state.stage("duplicate", "read again", replacing = null)
        assertEquals(3, queue.length())
        assertNotEquals(id, queue.getJSONObject(2).getString("request_id"))
    }

    @Test fun newCalendarGoalsReserveOneReadStep() {
        val limits = obj("events" to 3, "budget" to 2)
        val state = obj("limits" to limits)
        assertEquals(1, state.eventLimit())
        state.stage("one", "read", JSONArray().put(testEvent("test")))
        assertThrows(IllegalArgumentException::class.java) {
            state.stage("two", "read", JSONArray().put(obj()).put(obj()))
        }
        limits.put("budget", 1)
        assertEquals(0, state.eventLimit())
        assertEquals(1, state.list("outbox").length())
    }

    @Test fun onlySecureOrigins() {
        assertEquals("https://example.org:123/native", endpoint("https://example.org:123/"))
        for (origin in listOf("http://example.org", "https://x@y", "https://x/path", "https://x?q=1")) {
            assertThrows(IllegalArgumentException::class.java) { endpoint(origin) }
        }
    }

    @Test fun personalZoneSurvivesApprovalDeltaOnlyWhenPresent() {
        val state = Obj()
        state.applyDelta(delta(true).put("zone", "Asia/Seoul"), 123)
        val expected = Obj("""{"action":{"kind":"event","verb":"create","start":0}}""")
        val display = calendarDetails(expected, java.time.ZoneId.of(state.getString("zone")))
        assertTrue(display.single().contains("Asia/Seoul"))
        state.applyDelta(delta(false), 124)
        assertFalse(state.has("zone"))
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

    @Test fun personalReadResetKeepsTeamQueue() {
        val scopes = Obj()
        val personal = scopes.child("")
        personal.child("rows").put("a", Obj())
        personal.put("docs", JSONArray()).put("edit", Obj())
        scopes.child("lab").put("outbox", JSONArray().put("pending"))
        personal.applyDelta(delta(true, emptySet()).put("limits", obj("offline_seconds" to 0)), 200)
        assertEquals(0, personal.child("rows").length())
        assertFalse(personal.has("docs"))
        assertFalse(personal.has("edit"))
        assertEquals(listOf("pending"), scopes.child("lab").list("outbox").strings())
    }

    @Test fun unchangedPartialAgendaKeepsIndexCursorButDoesNotRenewLease() {
        val state = Obj()
        val partial = delta(false).put("agenda_incomplete", true).put("evidence_revision","v1")
            .put("limits", obj("offline_seconds" to 60))
        state.applyDelta(partial, 100)
        state.put("corpus", obj("partial" to true, "cursor" to "saved", "indexed" to 100))
        state.applyDelta(partial, 200)
        assertEquals("saved", state.getJSONObject("corpus").getString("cursor"))
        assertEquals(100L, state.indexedAt())
        state.applyDelta(partial.put("evidence_revision", "v2"), 300)
        assertFalse(state.has("corpus"))
    }

    @Test fun unavailableSourcesClearSearchWithoutRenewingTheIndex() {
        val state = obj("corpus" to Obj(), "indexed" to 100)
        state.applyDelta(delta(true).put("agenda_incomplete", true), 200)
        assertFalse(state.has("corpus"))
        assertFalse(state.has("indexed"))
    }

    @Test fun liveSearchUsesAccountExpiryWithoutFreshIndex() {
        val state = Obj()
        state.applyDelta(delta(true).put("limits", obj("offline_seconds" to 60)), 100000)
        assertEquals(160000L, state.searchExpiry(local = false))
        assertEquals(0L, state.searchExpiry(local = true))
        state.applyCorpusDelta(delta(true), 100000)
        state.applyDelta(delta(false), 170000)
        assertEquals(230000L, state.searchExpiry(local = false))
        assertEquals(160000L, state.searchExpiry(local = true))
    }

    @Test fun agendaCannotExtendExpiredCorpus() {
        val state = Obj()
        state.applyDelta(delta(true).put("limits", obj("offline_seconds" to 60)), 100000)
        val doc = obj("id" to "1", "title" to "old", "source" to "notes", "text" to "old", "vector" to JSONArray())
        val update = delta(true).put("partial", true).put("upserts", JSONArray().put(doc))
        state.applyCorpusDelta(update, 100000)
        assertEquals(1, state.search("old", 159999).size)
        assertTrue(state.search("old", 160000).isEmpty())
        val restored = Obj(state.toString())
        restored.applyDelta(delta(false).put("limits", obj("offline_seconds" to 86400)), 161000)
        assertTrue(restored.search("old", 161001).isEmpty())
        restored.applyCorpusDelta(update, 161002)
        assertEquals(1, restored.search("old", 161003).size)
        restored.getJSONObject("corpus").remove("leaseMs")
        assertTrue(restored.search("old", 161004).isEmpty())
    }

    @Test fun fullTextSearchExpiresEvenWhenAgendaRefreshes() {
        val state = obj("validated" to 100, "limits" to obj("offline_seconds" to 1), "docs" to JSONArray().put(obj("title" to "Atlas", "text" to "기획 회의")), "indexed" to 100)
        state.applyDelta(delta(true).put("limits", obj("offline_seconds" to 1)), 200)
        assertEquals(1,state.search("기획 atlas", 230).size)
        assertTrue(state.search("기획", 1100).isEmpty())
        assertTrue(state.search("기획", 90).isEmpty())
        state.applyDelta(delta(false,corpusFeatures - "resolve"),250)
        assertFalse(state.has("docs"))
    }

    @Test fun searchCombinesTermVectorsAndKeepsExactLexicalMatches() {
        val state = Obj()
        state.applyDelta(delta(true), 100)
        val docs = JSONArray(listOf(
            obj("id" to "a", "title" to "atlas", "source" to "a", "text" to "", "vector" to JSONArray(listOf(1, 0))),
            obj("id" to "b", "title" to "launch", "source" to "b", "text" to "", "vector" to JSONArray(listOf(0, 1))),
            obj("id" to "c", "title" to "roadmap", "source" to "c", "text" to "", "vector" to JSONArray(listOf(1, 1))),
            obj("id" to "d", "title" to "atlas launch", "source" to "d", "text" to "", "vector" to JSONArray()),
            obj("id" to "e", "title" to "unrelated", "source" to "e", "text" to "", "vector" to JSONArray(listOf(-1, 0))),
        ))
        state.applyCorpusDelta(obj("reset" to true, "cursor" to "one", "deleted" to JSONArray(), "upserts" to docs), 101)
        val ids = state.search("atlas launch", 102).map { it.getString("id") }
        assertEquals(listOf("d", "c"), ids.take(2))
        assertEquals(setOf("a", "b", "c", "d"), ids.toSet())
        assertTrue(state.search("missing", 102).isEmpty())
    }

    @Test fun goalStagingUsesTheServerEventLimit() {
        val state = Obj()
        state.applyDelta(delta(true).put("targets", JSONArray().put("home")).put("limits", obj("events" to 1)), 100)
        val one = JSONArray().put(testEvent("test"))
        state.stage("meeting", "prepare", one)
        assertThrows(IllegalArgumentException::class.java) {
            state.stage("meeting", "prepare", JSONArray().put(Obj()).put(Obj()))
        }
        assertEquals(1, state.list("outbox").length())
    }

    @Test fun replayUsesSavedIdAndConflictKeepsBothVersions() {
        val state = Obj()
        state.applyDelta(delta(true),100)
        state.stage("계획","회의")
        state.editDraft("내 초안","v1")
        val stored = Obj(state.toString())
        stored.getJSONObject("edit").remove("base_draft")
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

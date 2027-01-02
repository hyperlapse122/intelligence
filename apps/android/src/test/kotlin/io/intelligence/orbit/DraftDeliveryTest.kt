package io.intelligence.orbit

import org.json.JSONArray
import org.junit.Assert.*
import org.junit.Test

class DraftDeliveryTest {
    private class Vault : Storage {
        var contents = "{}"
        override fun load() = Obj(contents)
        override fun save(state: Obj) { contents = state.toString() }
        override fun erase() { contents = "{}" }
    }

    @Test fun queuedGoalShouldNotBeBlockedByAnUnrelatedDraftConflict() {
        val vault = Vault()
        var submitCount = 0
        val orbit = Orbit(vault, { _, body, _ ->
            when (body.getString("action")) {
                "delta" -> obj("person" to "owner", "teams" to JSONArray(),
                    "reset" to true, "cursor" to "head", "upserts" to JSONArray(),
                    "deleted" to JSONArray(), "features" to JSONArray(listOf("read", "goals")),
                    "pending" to JSONArray(), "targets" to JSONArray(),
                    "draft" to "changed by device B", "revision" to "r2",
                    "limits" to obj("offline_seconds" to 0, "events" to 3))
                "save_draft" -> throw Rejected(409)
                "submit" -> {
                    submitCount++
                    obj("id" to body.getString("request_id"))
                }
                else -> error("Unexpected request")
            }
        }, {})
        val root = obj("token" to "fixture", "person" to "owner", "url" to "https://example.org/native")
        val personal = root.child("scopes").child("")
        personal.put("revision", "r1").put("draft", "base")
        personal.put("limits", obj("offline_seconds" to 0, "events" to 3))
        personal.editDraft("changed by device A", "r1", "base")
        orbit.save(root)
        assertThrows(Rejected::class.java) { orbit.sync(vault.load(), "") }
        val reloaded = vault.load()
        val scope = reloaded.child("scopes").child("")
        assertEquals("r2", scope.getString("conflict_revision"))
        scope.stage("Independent goal", "Find Atlas")
        orbit.save(reloaded)
        orbit.refreshPairedScopes(vault.load())
        assertEquals("A valid goal must submit despite the draft conflict", 1, submitCount)
    }
}

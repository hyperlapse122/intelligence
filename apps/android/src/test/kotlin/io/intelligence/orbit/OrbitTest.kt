package io.intelligence.orbit

import org.json.JSONArray
import org.junit.Assert.*
import org.junit.Test
import java.io.IOException

class OrbitTest {
    private class Memory : Storage {
        var json = "{}"
        override fun load() = Obj(json)
        override fun save(state: Obj) { json = state.toString() }
        override fun erase() { json = "{}" }
    }

    private val vault = Memory()
    private var generation = "one"
    private var interrupt = false
    private var corpusDenied = false
    private var accountDenied = false
    private var offlineSeconds = 86400
    private var draft = "server"
    private var revision = "r1"
    private var mergeConflict = false

    private fun server(url: String, body: Obj, token: String?): Obj {
        check(url == "https://example.org/native" && token == "fixture")
        check(body.isNull("team"))
        if (accountDenied) throw Rejected(403)
        return when (body.getString("action")) {
            "delta" -> obj("person" to "test","teams" to JSONArray(),
                "reset" to (body.getString("cursor") == ""), "cursor" to "first",
                "upserts" to JSONArray(),"deleted" to JSONArray(),"features" to JSONArray(corpusFeatures + "goals"),
                "pending" to JSONArray(),"targets" to JSONArray(),"draft" to draft,"revision" to revision,
                "limits" to obj("events" to 3, "offline_seconds" to offlineSeconds))
            "corpus_delta" -> {
                if (interrupt) throw IOException()
                if (corpusDenied) throw Rejected(403)
                val cursor = body.getString("cursor")
                val reset = cursor.isEmpty() || generation == "three"
                if (cursor == generation) return obj("cursor" to generation, "reset" to false,
                    "upserts" to JSONArray(), "deleted" to JSONArray())
                check(reset || cursor == "one" && generation == "two")
                val docs = JSONArray().put(doc("a", generation))
                if (reset) docs.put(doc("b", generation))
                obj("cursor" to generation, "reset" to reset, "upserts" to docs,
                    "deleted" to if (reset) JSONArray() else JSONArray().put("b"))
            }
            "save_draft" -> {
                check(body.getString("base_draft") == "server")
                check(body.getString("draft") == "device\nserver")
                check(body.getString("revision") == "r1")
                if (mergeConflict) throw Rejected(409)
                obj("draft" to "device\nserver changes", "revision" to "r3")
            }
            else -> error("unexpected operation")
        }
    }

    private fun doc(id: String, title: String) =
        obj("id" to id, "title" to title, "text" to "", "source" to "fixture", "vector" to JSONArray())

    private fun initial() = obj("token" to "fixture","person" to "test","url" to "https://example.org/native")
    private fun current() = vault.load().getJSONObject("scopes").getJSONObject("")

    @Test fun corpusDeltaRetainsTheLastCommitOnDisconnectAndPurgesOnRevocation() {
        val client = Orbit(vault, ::server) {}
        client.sync(initial(),"")
        assertEquals(2,current().search("one",System.currentTimeMillis()).size)
        generation = "two"
        interrupt = true
        assertThrows(IOException::class.java) { client.sync(vault.load(),"") }
        assertEquals(2,current().search("one",System.currentTimeMillis()).size)
        interrupt = false
        client.sync(vault.load(),"")
        assertEquals(1,current().search("two",System.currentTimeMillis()).size)
        assertTrue(current().search("one",System.currentTimeMillis()).isEmpty())
        corpusDenied = true
        assertThrows(Rejected::class.java) { client.sync(vault.load(),"") }
        assertTrue(current().search("two",System.currentTimeMillis()).isEmpty())
        assertEquals("test", vault.load().getString("person"))
        accountDenied = true
        assertThrows(Rejected::class.java) { client.sync(vault.load(),"") }
        assertEquals("{}",vault.json)
    }


    @Test fun remoteCorpusRevocationAppliesEvenWhenLocalDraftConflicts() {
        val client = Orbit(vault, ::server) {}
        val root = initial()
        client.sync(root, "")
        val scope = root.child("scopes").child("")
        scope.editDraft("device\nserver", "r1")
        client.save(root)
        draft = "another editor"
        revision = "r2"
        mergeConflict = true
        generation = "two"
        assertThrows(Rejected::class.java) { client.sync(vault.load(), "") }
        assertTrue(current().optJSONObject("edit") != null)
        assertEquals("r2", current().getString("conflict_revision"))
        assertEquals("Old documents after revocation", 0, current().search("one", System.currentTimeMillis()).size)
    }

    @Test fun serverResetReplacesThePriorCorpus() {
        val client = Orbit(vault, ::server) {}
        client.sync(initial(), "")
        generation = "three"
        client.sync(vault.load(), "")
        assertEquals(2, current().search("three", System.currentTimeMillis()).size)
        assertTrue(current().search("one", System.currentTimeMillis()).isEmpty())
    }

    @Test fun onlineOnlyRevokesTheStoredReplicaAndStillReturnsAFreshDraft() {
        val client = Orbit(vault, ::server) {}
        client.sync(initial(), "")
        offlineSeconds = 0
        corpusDenied = true
        val live = vault.load()
        client.sync(live, "")
        assertEquals("server", live.child("scopes").child("").getString("draft"))
        assertFalse(current().valid(System.currentTimeMillis()))
        assertFalse(current().has("draft"))
        assertFalse(current().has("corpus"))
        assertEquals(3, current().eventLimit())
    }

    @Test fun directActionsRefreshLiveStateAfterOnlineOnlyPreflight() {
        offlineSeconds = 0
        for (action in listOf("decide", "run")) {
            var applied = false
            val client = Orbit(vault, { url, body, token ->
                if (body.getString("action") == action) {
                    applied = true
                    obj("ok" to true)
                } else server(url, body, token).also {
                    if (!applied) it.put("pending", JSONArray().put(obj("id" to "pending")))
                }
            }) {}
            val root = initial()
            val scope = root.child("scopes").child("")
            client.delta(root, "", scope)
            assertEquals(1, scope.list("pending").length())
            client.call(root, "", action)
            client.sync(root, "", preflight = true, remoteAction = action)
            assertEquals(0, scope.getJSONArray("pending").length())
            assertFalse(current().has("pending"))
        }
    }

    @Test fun onlineOnlyRetryReusesReceiptAfterLostResponse() {
        offlineSeconds = 0
        val requests = mutableListOf<String>()
        val client = Orbit(vault, { url, body, token ->
            if (body.getString("action") == "submit") {
                val id = body.getString("request_id")
                requests.add(id)
                if (requests.size == 1) throw IOException()
                obj("id" to id)
            } else server(url, body, token)
        }) {}
        val root = initial()
        client.sync(root, "")
        root.child("scopes").child("").stage("Atlas", "Question")
        client.save(root)
        assertThrows(IOException::class.java) { client.sync(vault.load(), "") }
        assertEquals(1, current().list("outbox").length())
        client.sync(vault.load(), "")
        assertEquals(2, requests.size)
        assertEquals(requests.first(), requests.last())
        assertFalse(current().has("outbox"))
    }

    @Test fun zeroLeaseRetainsPendingWritesAcrossDisconnectUntilAcknowledgedOrRevoked() {
        var goals = true
        val client = Orbit(vault, { url, body, token ->
            when (body.getString("action")) {
                "save_draft" -> if (interrupt) throw IOException() else server(url, body, token)
                "submit" -> throw Rejected(400)
                "delta" -> server(url, body, token).also {
                    if (!goals) it.put("features", JSONArray())
                }
                else -> server(url, body, token)
            }
        }) {}
        val root = initial()
        client.sync(root, "")
        val scope = root.child("scopes").child("")
        scope.editDraft("device\nserver", "r1")
        scope.stage("Goal", "Question")
        client.save(root)
        offlineSeconds = 0
        interrupt = true
        assertThrows(IOException::class.java) { client.sync(vault.load(), "") }
        assertEquals(setOf("limits", "edit", "outbox"), current().keys().asSequence().toSet())
        assertEquals(scope.getJSONObject("edit").toString(), current().getJSONObject("edit").toString())
        assertEquals(scope.list("outbox").toString(), current().list("outbox").toString())
        interrupt = false
        val live = vault.load()
        val rejection = assertThrows(Rejected::class.java) { client.sync(live, "") }
        assertEquals(400, rejection.status)
        assertTrue(rejection.retainLiveScope)
        assertTrue(live.child("scopes").child("").has("validated"))
        assertFalse(current().has("validated"))
        assertFalse(Rejected(403).retainLiveScope)
        assertFalse(current().has("edit"))
        assertEquals(scope.list("outbox").toString(), current().list("outbox").toString())
        goals = false
        client.sync(vault.load(), "")
        assertFalse(current().has("outbox"))
    }

    @Test fun blockedQueuesDoNotStarveOtherTeamsAndRevocationStopsRefresh() {
        val root = initial()
        val scopes = root.child("scopes")
        scopes.child("").stage("Personal", "Question")
        scopes.child("ops").stage("Team", "Question")
        scopes.child("eng")
        var personalStatus = 400
        val client = Orbit(vault, { url, body, token ->
            val team = body.optString("team", "")
            when (body.getString("action")) {
                "delta" -> server(url, Obj(body.toString()).put("team", Obj.NULL), token)
                    .put("teams", JSONArray(listOf("ops", "eng")))
                    .put("features", JSONArray(listOf("goals")))
                "submit" -> throw Rejected(if (team.isEmpty()) personalStatus else 409)
                else -> error("unexpected request")
            }
        }) {}
        client.save(root)
        client.refreshPairedScopes(vault.load())
        val stored = vault.load().child("scopes")
        assertEquals("server", stored.getJSONObject("eng").getString("draft"))
        for (team in listOf("", "ops")) {
            assertTrue(stored.getJSONObject(team).has("validated"))
            assertEquals(1, stored.getJSONObject(team).list("outbox").length())
        }
        personalStatus = 403
        draft = "after denial"
        client.refreshPairedScopes(vault.load())
        assertEquals("after denial", vault.load().child("scopes").child("eng").getString("draft"))
        assertEquals(1, current().list("outbox").length())
        accountDenied = true
        assertEquals(403, assertThrows(Rejected::class.java) { client.refreshPairedScopes(vault.load()) }.status)
        assertEquals("{}", vault.json)
    }

    @Test fun transientFailureStillDrainsHealthyTeamAndSignalsRetry() {
        for (failure in listOf(Rejected(500), IOException("timeout"))) {
            val root = initial().put("teams", JSONArray(listOf("lab")))
            root.child("scopes").child("lab").stage("Weekly report", "Atlas")
            var submissions = 0
            val client = Orbit(vault, { url, body, token ->
                if (body.isNull("team")) throw failure
                when (body.getString("action")) {
                    "delta" -> server(url, Obj(body.toString()).put("team", Obj.NULL), token)
                        .put("teams", JSONArray(listOf("lab")))
                        .put("features", JSONArray(listOf("goals")))
                    "submit" -> {
                        submissions++
                        obj("id" to body.getString("request_id"))
                    }
                    else -> error("unexpected request")
                }
            }) {}
            client.save(root)
            repeat(2) {
                assertThrows(failure.javaClass) { client.refreshPairedScopes(vault.load()) }
            }
            assertEquals(1, submissions)
            assertEquals(0, vault.load().child("scopes").child("lab").list("outbox").length())
        }
    }

    @Test fun serverMergedDraftReplacesTheQueuedEditAndUnsafeMergeKeepsBothVersions() {
        val client = Orbit(vault, ::server) {}
        client.sync(initial(), "")
        val root = vault.load()
        root.child("scopes").child("").editDraft("device\nserver", "r1")
        client.save(root)
        revision = "r2"
        draft = "server changes"
        mergeConflict = true
        assertThrows(Rejected::class.java) { client.sync(vault.load(), "") }
        assertTrue(current().conflict())
        assertEquals("device\nserver", current().getJSONObject("edit").getString("draft"))
        assertEquals("server changes", current().getString("draft"))
        mergeConflict = false
        revision = "r2-new"
        client.sync(vault.load(), "")
        assertFalse(current().has("edit"))
        assertEquals("device\nserver changes", current().getString("draft"))
        assertEquals("r3", current().getString("revision"))
    }

    @Test fun cacheRoundTripBindsContentsToTheDeviceKey() {
        val keygen = javax.crypto.KeyGenerator.getInstance("AES").apply { init(256) }
        val key = keygen.generateKey()
        val original = obj("draft" to "private reminder", "token" to "fixture")
        val raw = EncryptedState.encode(original, key)
        assertFalse(String(raw, Charsets.UTF_8).contains("private reminder"))
        assertFalse(raw.contentEquals(EncryptedState.encode(original, key)))
        assertEquals(original.getString("draft"), EncryptedState.decode(raw, key).getString("draft"))
        assertThrows(javax.crypto.AEADBadTagException::class.java) {
            EncryptedState.decode(raw, keygen.generateKey())
        }
        raw[raw.lastIndex] = (raw.last().toInt() xor 1).toByte()
        assertThrows(javax.crypto.AEADBadTagException::class.java) { EncryptedState.decode(raw, key) }
    }
}

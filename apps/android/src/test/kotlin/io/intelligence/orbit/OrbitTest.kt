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

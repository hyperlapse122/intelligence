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
    private var denied = false

    private fun server(url: String, body: Obj, token: String?): Obj {
        check(url == "https://example.org/native" && token == "fixture")
        check(body.isNull("team"))
        if (denied) throw Rejected(403)
        return when (body.getString("action")) {
            "delta" -> obj("person" to "test","teams" to JSONArray(),
                "reset" to (body.getString("cursor") == ""), "cursor" to "first",
                "upserts" to JSONArray(),"deleted" to JSONArray(),"features" to JSONArray(corpusFeatures + "goals"),
                "pending" to JSONArray(),"targets" to JSONArray(),"draft" to "server","revision" to "r1")
            "corpus" -> {
                val offset = body.getInt("offset")
                if (offset != 0 && interrupt) throw IOException()
                if (offset > 0) check(body.getString("stamp") == generation)
                obj("stamp" to generation, "unchanged" to false,
                    "documents" to JSONArray().put(obj("title" to generation, "text" to "row $offset")),
                    "next" to if (offset == 0) 1 else null)
            }
            else -> error("unexpected operation")
        }
    }

    @Test fun interruptedDownloadNeverPublishesMixedGenerationsAndRevocationErases() {
        val client = Orbit(vault, ::server) {}
        val initial = obj("token" to "fixture","person" to "test","url" to "https://example.org/native")
        client.sync(initial,"")
        fun current() = vault.load().getJSONObject("scopes").getJSONObject("")
        assertEquals(2,current().search("one",System.currentTimeMillis()).size)
        generation = "two"
        interrupt = true
        assertThrows(IOException::class.java) { client.sync(vault.load(),"") }
        assertFalse(current().has("docs"))
        assertFalse(current().has("stamp"))
        interrupt = false
        client.sync(vault.load(),"")
        assertEquals(2,current().search("two",System.currentTimeMillis()).size)
        denied = true
        assertThrows(Rejected::class.java) { client.sync(vault.load(),"") }
        assertEquals("{}",vault.json)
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

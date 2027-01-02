package io.intelligence.orbit

import android.content.Context
import androidx.work.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONArray
import java.net.URL
import java.util.concurrent.TimeUnit
import javax.net.ssl.HttpsURLConnection



private fun post(url: String, body: Obj, token: String? = null): Obj {
    val connection = URL(url).openConnection() as HttpsURLConnection
    try {
        connection.instanceFollowRedirects = false
        connection.useCaches = false
        connection.connectTimeout = 10000
        connection.readTimeout = 30000
        connection.requestMethod = "POST"
        connection.doOutput = true
        connection.setRequestProperty("Content-Type", "application/json")
        if (token != null) connection.setRequestProperty("Authorization", "Bearer $token")
        connection.outputStream.use { it.write(body.toString().toByteArray()) }
        if (connection.responseCode != 200) throw Rejected(connection.responseCode)
        return Obj(connection.inputStream.bufferedReader().use { it.readText() })
    } finally { connection.disconnect() }
}

internal class Orbit(
    private val vault: Storage,
    private val send: (String, Obj, String?) -> Obj,
    private val schedule: (Boolean) -> Unit,
) {
    constructor(context: Context) : this(Vault(context), ::post, { enabled ->
        val manager = WorkManager.getInstance(context)
        if (enabled) {
            val work = PeriodicWorkRequestBuilder<Refresh>(30, TimeUnit.MINUTES)
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build()).build()
            manager.enqueueUniquePeriodicWork("orbit", ExistingPeriodicWorkPolicy.UPDATE, work)
        } else manager.cancelUniqueWork("orbit")
    })

    companion object { private val lock = Mutex() }

    suspend fun <T> transaction(block: Orbit.(Obj) -> T): T = withContext(Dispatchers.IO) {
        lock.withLock { block(vault.load()) }
    }

    fun pair(root: Obj, address: String, code: String) {
        require(!root.has("token"))
        val url = endpoint(address)
        val response = send(url, obj("action" to "pair", "name" to "Android · " + android.os.Build.MODEL, "code" to code.trim()), null)
        root.put("url", url).put("token", response.getString("token")).put("person", response.getString("person"))
        save(root)
        schedule(true)
    }

    fun erase() {
        vault.erase()
        schedule(false)
    }

    fun save(root: Obj) = vault.save(root)
    fun call(root: Obj, team: String, action: String, args: Obj = Obj()): Obj {
        val body = Obj(args.toString()).put("action", action).put("team", if (team.isEmpty()) Obj.NULL else team)
        return send(root.getString("url"), body, root.getString("token"))
    }

    private fun delta(root: Obj, team: String, scope: Obj) {
        val reply = try {
            call(root, team, "delta", obj("cursor" to scope.optString("cursor")))
        } catch (error: Rejected) {
            if (error.status == 403) {
                if (team.isEmpty()) erase()
                else {
                    root.child("scopes").remove(team)
                    root.put("teams", JSONArray(root.list("teams").strings() - team))
                    save(root)
                }
            }
            throw error
        }
        check(reply.getString("person") == root.getString("person"))
        val teams = reply.list("teams").strings()
        root.put("teams", JSONArray(teams))
        val scopes = root.child("scopes")
        scopes.keys().asSequence().toList().filter { it.isNotEmpty() && it !in teams }.forEach { scopes.remove(it) }
        check(team.isEmpty() || team in teams)
        scope.applyDelta(reply, System.currentTimeMillis())
        save(root)
    }

    fun sync(root: Obj, team: String) {
        if (!root.has("token")) return
        val scope = root.child("scopes").child(team)
        delta(root, team, scope)
        val edit = scope.optJSONObject("edit")
        if (edit != null && !scope.conflict()) {
            if (edit.getString("draft") != scope.getString("draft")) {
                try {
                    val saved = call(root, team, "save_draft", edit)
                    scope.put("revision", saved.getString("revision")).put("draft", edit.getString("draft"))
                } catch (e: Rejected) {
                    if (e.status == 409) delta(root, team, scope)
                    throw e
                }
            }
            scope.remove("edit")
            save(root)
        }
        val pending = scope.list("outbox").length()
        val rejected = scope.flushGoals(
            submit = { call(root, team, "submit", it) },
            checkpoint = { save(root) }
        )
        if (scope.list("outbox").length() < pending) delta(root, team, scope)
        refreshCorpus(root, team, scope)
        if (rejected != null) throw rejected
    }

    private fun refreshCorpus(root: Obj, team: String, scope: Obj) {
        if (!scope.list("features").strings().containsAll(corpusFeatures)) return
        var offset = 0
        var stamp = scope.optString("stamp")
        val documents = JSONArray()
        try {
            while (true) {
                val page = call(root, team, "corpus", obj("offset" to offset, "stamp" to stamp))
                if (page.getBoolean("unchanged")) break
                if (offset > 0) check(stamp == page.getString("stamp"))
                stamp = page.getString("stamp")
                if (offset == 0) {
                    scope.clearIndex()
                    save(root)
                }
                page.getJSONArray("documents").objects().forEach { documents.put(it) }
                if (page.isNull("next")) {
                    scope.put("docs", documents).put("stamp", stamp)
                    break
                }
                offset = page.getInt("next").also { check(it > offset) }
            }
            scope.put("indexed", System.currentTimeMillis())
            save(root)
        } catch (e: Rejected) {
            if (e.status == 403 || e.status == 409) {
                scope.clearIndex()
                save(root)
            }
            throw e
        }
    }
}

class Refresh(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result = try {
        Orbit(applicationContext).transaction { root ->
            sync(root, "")
            root.list("teams").strings().filter { root.child("scopes").has(it) }.forEach { sync(root, it) }
        }
        Result.success()
    } catch (_: java.io.IOException) { Result.retry() }
      catch (_: Rejected) { Result.success() }
}

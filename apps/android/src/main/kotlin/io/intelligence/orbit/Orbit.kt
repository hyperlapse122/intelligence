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
        } else {
            manager.cancelUniqueWork("orbit")
            PushSync.scheduleRegistration(context, replace = true)
        }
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
        root.put("device", response.getString("device"))
        save(root)
        schedule(true)
    }

    fun erase() {
        vault.erase()
        schedule(false)
    }

    fun save(root: Obj) {
        val scopes = root.child("scopes")
        val online = scopes.keys().asSequence().filter { scopes.getJSONObject(it).lease() == 0L }.toList()
        if (online.isEmpty()) {
            vault.save(root)
            return
        }
        val stored = Obj(root.toString())
        val storedScopes = stored.child("scopes")
        for (team in online) {
            val scope = scopes.getJSONObject(team)
            val pending = obj("limits" to scope.getJSONObject("limits"))
            scope.optJSONObject("edit")?.let {
                pending.put("edit", it)
                pending.put("conflict_revision", scope.opt("conflict_revision"))
            }
            scope.optJSONArray("outbox")?.takeIf { it.length() > 0 }?.let { pending.put("outbox", it) }
            storedScopes.put(team, pending)
        }
        vault.save(stored)
    }
    private class TransportFailure(cause: java.io.IOException) : java.io.IOException(cause)

    fun call(root: Obj, team: String, action: String, args: Obj = Obj()): Obj {
        val body = Obj(args.toString()).put("action", action).put("team", if (team.isEmpty()) Obj.NULL else team)
        return try {
            send(root.getString("url"), body, root.getString("token"))
        } catch (error: java.io.IOException) {
            throw TransportFailure(error)
        }
    }

    fun delta(root: Obj, team: String, scope: Obj) {
        val reply = try {
            call(root, team, "delta", obj("cursor" to scope.optString("cursor")))
        } catch (error: Rejected) {
            if (error.status == 403) {
                if (team.isEmpty()) {
                    erase()
                    root.keys().asSequence().toList().forEach(root::remove)
                }
                else {
                    root.child("scopes").remove(team)
                    root.put("teams", JSONArray(root.list("teams").strings() - team))
                    save(root)
                }
            }
            throw error
        }
        check(reply.getString("person") == root.getString("person"))
        if (reply.has("device")) root.put("device", reply.getString("device"))
        val teams = reply.list("teams").strings()
        root.put("teams", JSONArray(teams))
        val scopes = root.child("scopes")
        scopes.keys().asSequence().toList().filter { it.isNotEmpty() && it !in teams }.forEach { scopes.remove(it) }
        if (team.isNotEmpty() && team !in teams) {
            save(root)
            throw Rejected(403)
        }
        scope.applyDelta(reply, System.currentTimeMillis())
        save(root)
    }

    fun sync(root: Obj, team: String, preflight: Boolean = false, remoteAction: String? = null) {
        if (!root.has("token")) return
        val scope = root.child("scopes").child(team)
        // A preflight only describes the state before a direct server mutation.
        if (!preflight || remoteAction == "decide" || remoteAction == "run") delta(root, team, scope)
        var draftFailure: Rejected? = null
        val edit = scope.optJSONObject("edit")
        if (edit != null && !scope.conflict()) {
            if (edit.getString("draft") != scope.getString("draft")) {
                try {
                    val saved = call(root, team, "save_draft", edit)
                    scope.put("revision", saved.getString("revision"))
                        .put("draft", saved.optString("draft", edit.getString("draft")))
                } catch (e: Rejected) {
                    if (e.status == 403 || e.status == 409) delta(root, team, scope)
                    if (e.status == 409) {
                        scope.put("conflict_revision", scope.getString("revision"))
                        save(root)
                    }
                    if (e.status !in setOf(400, 403, 409)) throw e
                    draftFailure = e
                }
            }
            if (draftFailure == null) {
                scope.remove("edit")
                scope.remove("conflict_revision")
                save(root)
            }
        }
        // A draft conflict does not block unrelated goals or document revocations.
        val pending = scope.list("outbox").length()
        val rejected = scope.flushGoals(
            submit = { call(root, team, "submit", it) },
            checkpoint = { save(root) }
        )
        if (scope.list("outbox").length() < pending || rejected?.status == 403) delta(root, team, scope)
        refreshCorpus(root, team, scope)
        if (rejected != null) throw rejected
        if (draftFailure != null) throw draftFailure
    }

    fun refreshPairedScopes(root: Obj) {
        var retry: Exception? = null
        fun refresh(team: String) {
            try {
                sync(root, team)
            } catch (e: Rejected) {
                // A denied personal delta erases the account. A denied write
                // or team delta leaves other authorized scopes usable.
                if (!root.has("token")) throw e
                if (e.status >= 500) retry = e
                else if (e.status !in setOf(400, 403, 409)) throw e
            } catch (error: TransportFailure) {
                // A transport error is scoped. Local storage errors must still stop the worker.
                retry = error
            }
        }
        refresh("")
        for (team in root.list("teams").strings()) {
            if (root.child("scopes").has(team)) refresh(team)
        }
        retry?.let { throw it }
    }

    private fun refreshCorpus(root: Obj, team: String, scope: Obj) {
        if (scope.lease() == 0L || !scope.list("features").strings().containsAll(corpusFeatures)) return
        val cursor = scope.optJSONObject("corpus")?.getString("cursor").orEmpty()
        try {
            val reply = call(root, team, "corpus_delta", obj("cursor" to cursor))
            scope.applyCorpusDelta(reply, System.currentTimeMillis())
            save(root)
        } catch (e: Rejected) {
            if (e.status == 403) {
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
            refreshPairedScopes(root)
        }
        PushSync.scheduleRegistration(applicationContext)
        Result.success()
    } catch (_: java.io.IOException) { Result.retry() }
      catch (e: Rejected) { if (e.status >= 500) Result.retry() else Result.success() }
}

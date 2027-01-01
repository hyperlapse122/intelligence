package io.intelligence.orbit

import android.app.Application
import androidx.compose.runtime.*
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.*
import org.json.JSONArray
import java.io.IOException

internal class OrbitModel(app: Application) : AndroidViewModel(app) {
    private val orbit = Orbit(app)
    var person by mutableStateOf("")
    var team by mutableStateOf("")
    var teams by mutableStateOf(emptyList<String>())
    var scope by mutableStateOf(Obj())
    var busy by mutableStateOf(false)
    var message by mutableStateOf("")
    var output by mutableStateOf("")
    var ready by mutableStateOf(false)
    var hits by mutableStateOf(emptyList<Obj>())
    private var expiry: Job? = null

    private suspend fun read() {
        val state = orbit.transaction { it }
        person = state.optString("person")
        teams = state.list("teams").strings()
        if (team !in teams) team = ""
        val cached = state.child("scopes").child(team)
        val now = System.currentTimeMillis()
        scope = if (cached.valid(now)) cached else Obj()
        ready = true
        expiry?.cancel()
        if (scope.has("validated")) expiry = viewModelScope.launch {
            val until = scope.getLong("validated") + LEASE
            val searchUntil = scope.optLong("indexed", 0L) + LEASE
            if (searchUntil in (now + 1) until until) {
                delay(searchUntil - now)
                hits = emptyList()
            }
            delay((until - System.currentTimeMillis()).coerceAtLeast(1))
            hits = emptyList()
            output = ""
            scope = Obj()
            message = "오프라인 사용 시간이 지났습니다. 다시 동기화해 주세요."
        }
    }

    private fun perform(refresh: Boolean = true, action: Orbit.(Obj, Obj) -> Unit = { _, _ -> }) {
        if (busy) return
        busy = true
        output = ""
        hits = emptyList()
        message = ""
        viewModelScope.launch {
            try {
                orbit.transaction { root ->
                    val current = root.child("scopes").child(team)
                    action(root, current)
                    if (refresh) sync(root, team)
                }
                if (refresh) message = "동기화를 마쳤습니다."
            } catch (e: Rejected) {
                message = when (e.status) {
                    403 -> "연결 코드 또는 접근 권한을 확인해 주세요."
                    409 -> "다른 기기에서 변경했습니다. 새 내용을 확인해 주세요."
                    400 -> "입력한 내용이나 전송 대기 항목을 확인해 주세요."
                    else -> "서버 오류가 발생했습니다. 다시 동기화해 주세요."
                }
            } catch (_: IOException) {
                message = "서버에 연결할 수 없습니다. 저장한 항목은 연결 후 다시 전송합니다."
            } catch (e: CancellationException) { throw e }
              catch (_: Exception) { message = "처리하지 못했습니다. 주소와 입력 내용을 확인해 주세요." }
            finally {
                try { read() } catch (_: Exception) { ready = true; message = "기기 저장소를 열 수 없습니다." }
                busy = false
            }
        }
    }

    fun resume() {
        if (busy) return
        viewModelScope.launch {
            try { read() } catch (_: Exception) { ready = true; message = "기기 저장소를 열 수 없습니다." }
            if (person.isNotEmpty()) perform()
        }
    }
    fun connect(address: String, code: String) = perform { root, _ -> pair(root, address, code) }
    fun disconnect() = perform(false) { _, _ -> erase() }
    fun select(name: String) {
        if (busy) return
        team = name
        scope = Obj()
        perform()
    }
    fun refresh() = perform()
    fun queue(title: String, query: String, writes: JSONArray, saved: () -> Unit) = perform { root, state ->
        check(state.valid(System.currentTimeMillis()) && "goals" in state.list("features").strings())
        state.stage(title, query, writes)
        save(root)
        viewModelScope.launch { saved() }
    }
    fun discard(id: String) = perform(false) { root, state ->
        state.put("outbox", JSONArray(state.list("outbox").objects().filterNot { it.getString("request_id") == id }))
        save(root)
    }
    fun draft(text: String?, revision: String) = perform { root, state ->
        check(state.valid(System.currentTimeMillis()))
        if (text == null) state.remove("edit") else state.editDraft(text, revision)
        save(root)
    }
    fun request(action: String, args: Obj) = perform(refresh = action !in listOf("search", "result")) { root, _ ->
        val result = call(root, team, action, args)
        if (action == "search") {
            val answer = result.getString("text")
            viewModelScope.launch { output = answer }
        } else if (action == "run" || action == "result") {
            val results = result.optJSONObject("results")
            val answer = results?.optJSONObject("reason")?.optString("answer") ?: results?.toString(2).orEmpty()
            viewModelScope.launch { output = answer }
        }
    }
    fun search(query: String) = perform(false) { _, state ->
        val found = state.search(query, System.currentTimeMillis())
        viewModelScope.launch {
            hits = found
            message = if (found.isEmpty()) "이 기기에 저장된 자료에서 찾지 못했습니다." else "검색 결과 ${found.size}건"
        }
    }
}

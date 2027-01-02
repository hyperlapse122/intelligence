package io.intelligence.orbit

import android.app.Application
import android.net.ConnectivityManager
import android.net.Network
import android.net.Uri
import androidx.compose.runtime.*
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.*
import org.json.JSONArray
import java.io.IOException

internal class OrbitModel(app: Application) : AndroidViewModel(app) {
    private val orbit = Orbit(app)
    var deviceLabel by mutableStateOf("")
        private set
    var person by mutableStateOf("")
    var team by mutableStateOf("")
    var teams by mutableStateOf(emptyList<String>())
    var scope by mutableStateOf(Obj())
    var busy by mutableStateOf(false)
    var message by mutableStateOf("")
    var output by mutableStateOf("")
    private var manual = false
    private var publication: Obj? = null
    var ready by mutableStateOf(false)
    var resultQuery by mutableStateOf(null as String?)
    private var localHits = false
    var hits by mutableStateOf(emptyList<Obj>())
    var captureFile by mutableStateOf<CaptureFile?>(null)
        private set
    var captureLoading by mutableStateOf(false)
        private set
    var captureMessage by mutableStateOf("")
        private set
    var captureRoute by mutableIntStateOf(0)
        private set
    var pendingShare by mutableStateOf(false)
        private set
    val hasCapture: Boolean get() = captureLoading || captureFile != null || captureMessage.isNotEmpty()
    var pushOptIn by mutableStateOf(false)
        private set
    var connected by mutableStateOf(false)
        private set
    private var captureRead: Job? = null
    private var captureRequest = requestID()
    private var expiry: Job? = null
    private val connectivity = app.getSystemService(ConnectivityManager::class.java)
    private val network = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            viewModelScope.launch { connected = true }
        }
        override fun onLost(network: Network) {
            viewModelScope.launch {
                connected = connectivity.activeNetwork != null
                if (scope.lease() == 0L && !connected) {
                    scope = Obj()
                    output = ""
                }
            }
        }
    }

    init { connectivity.registerDefaultNetworkCallback(network) }

    override fun onCleared() {
        connectivity.unregisterNetworkCallback(network)
    }

    private fun show(state: Obj, live: Obj? = null) {
        val liveTeam = team
        val previousPerson = person
        person = state.optString("person")
        deviceLabel = state.optString("device").take(12)
        if (previousPerson.isNotEmpty() && previousPerson != person) clearCapture()
        pushOptIn = state.optBoolean("fcm_enabled")
        connected = connectivity.activeNetwork != null
        teams = state.list("teams").strings()
        if (team !in teams) team = ""
        val cached = state.child("scopes").child(team)
        val now = System.currentTimeMillis()
        val fresh = publication
        publication = null
        val previousEvidence = scope.optString("evidence_revision")
        val previousRevision = scope.optJSONObject("corpus")?.optString("revision")
        scope = when {
            cached.valid(now) -> cached
            team == liveTeam && live?.has("validated") == true && live.lease() == 0L &&
                connectivity.activeNetwork != null -> live
            else -> Obj()
        }
        if (previousEvidence != scope.optString("evidence_revision") ||
            (previousRevision != null && previousRevision != scope.optJSONObject("corpus")?.optString("revision"))) {
            hits = emptyList()
            if (fresh == null || !scope.keepsLiveAnswer(fresh)) output = ""
        }
        ready = true
        expiry?.cancel()
        if (scope.valid(now)) expiry = viewModelScope.launch {
            val until = scope.getLong("validated") + scope.lease()
            val searchUntil = scope.searchExpiry(localHits)
            if (searchUntil <= now) hits = emptyList()
            if (searchUntil in (now + 1) until until) {
                delay(searchUntil - now)
                if (localHits) hits = emptyList()
            }
            delay((until - System.currentTimeMillis()).coerceAtLeast(1))
            hits = emptyList()
            output = ""
            scope = Obj()
            message = "오프라인 사용 시간이 지났습니다. 다시 동기화해 주세요."
        }
    }

    private fun perform(
        refresh: Boolean = true,
        onlineAccess: Boolean = refresh,
        remoteAction: String? = null,
        keepAnswer: Boolean = false,
        onSynced: () -> Unit = {},
        onComplete: () -> Unit = {},
        onRejected: (Int) -> Unit = {},
        action: Orbit.(Obj, Obj) -> Unit = { _, _ -> },
    ) {
        if (busy) return
        busy = true
        val prior = if (keepAnswer && manual) scope else null
        val answer = output
        val owner = person
        manual = false
        resultQuery = null
        output = ""
        hits = emptyList()
        message = ""
        val activeTeam = team
        var live: Obj? = null
        var online = scope.lease() == 0L
        viewModelScope.launch {
            try {
                orbit.transaction { root ->
                    val current = root.child("scopes").child(activeTeam)
                    online = current.lease() == 0L
                    val preflight = onlineAccess && online && root.has("token")
                    try {
                        if (preflight) delta(root, activeTeam, current)
                        action(root, current)
                        if (refresh) sync(root, activeTeam, preflight, remoteAction)
                        live = current
                    } catch (e: Rejected) {
                        if (e.retainLiveScope) live = current
                        throw e
                    }
                }
                if (refresh) {
                    onSynced()
                    message = "동기화를 마쳤습니다."
                }
                onComplete()
            } catch (e: Rejected) {
                onRejected(e.status)
                message = when (e.status) {
                    403 -> "연결 코드 또는 접근 권한을 확인해 주세요."
                    409 -> "다른 기기에서 변경했습니다. 새 내용을 확인해 주세요."
                    400 -> "입력한 내용이나 전송 대기 항목을 확인해 주세요."
                    else -> "서버 오류가 발생했습니다. 다시 동기화해 주세요."
                }
            } catch (_: IOException) {
                message = if (online) "서버에 연결할 수 없습니다. 연결을 확인하고 다시 시도해 주세요."
                    else "서버에 연결할 수 없습니다. 저장한 항목은 연결 후 다시 전송합니다."
            } catch (e: CancellationException) { throw e }
              catch (_: Exception) { message = "처리하지 못했습니다. 주소와 입력 내용을 확인해 주세요." }
            finally {
                try {
                    val state = orbit.transaction { it }
                    show(state, live.takeIf { activeTeam == team && state.has("token") })
                    if (prior != null && live != null && owner == person && activeTeam == team &&
                        scope.keepsLiveAnswer(prior) && state.has("token")) {
                        output = answer
                        manual = true
                    }
                } catch (_: Exception) { ready = true; message = "기기 저장소를 열 수 없습니다." }
                busy = false
            }
        }
    }

    fun resume() {
        if (busy) return
        if (person.isNotEmpty() && manual && output.isNotEmpty()) {
            perform(keepAnswer = true, onSynced = { PushSync.scheduleRegistration(getApplication()) })
            return
        }
        viewModelScope.launch {
            try { show(orbit.transaction { it }) } catch (_: Exception) { ready = true; message = "기기 저장소를 열 수 없습니다." }
            if (person.isNotEmpty()) perform(onSynced = { PushSync.scheduleRegistration(getApplication()) })
        }
    }
    fun connect(address: String, code: String) = perform { root, _ -> pair(root, address, code) }
    fun disconnect() = perform(false, onComplete = { clearCapture() }) { _, _ -> erase() }
    fun select(name: String) {
        if (busy) return
        team = name
        scope = Obj()
        perform()
    }
    fun refresh() = perform(keepAnswer = true)
    fun queue(title: String, query: String, writes: JSONArray, replacing: String? = null, saved: () -> Unit) {
        perform { root, state ->
            check((state.valid(System.currentTimeMillis()) || state.lease() == 0L) &&
                "goals" in state.list("features").strings())
            state.stage(title, query, writes, replacing, team)
            save(root)
            viewModelScope.launch { saved() }
        }
    }
    fun discard(id: String) = perform(false, onlineAccess = true) { root, state ->
        state.put("outbox", JSONArray(state.list("outbox").objects().filterNot { it.getString("request_id") == id }))
        save(root)
    }
    fun draft(text: String?, revision: String, base: String) = perform { root, state ->
        check(state.valid(System.currentTimeMillis()) || state.lease() == 0L)
        if (text == null) state.remove("edit") else state.editDraft(text, revision, base)
        save(root)
    }
    fun request(action: String, args: Obj) = perform(
        refresh = action !in listOf("search", "hybrid", "result"), onlineAccess = true,
        remoteAction = action,
    ) { root, state ->
        val result = try {
            call(root, team, action, args)
        } catch (e: Rejected) {
            if (e.status == 403) {
                if (action == "hybrid") {
                    state.clearIndex()
                    save(root)
                }
                delta(root, team, state)
            }
            throw e
        }
        if (action == "hybrid") {
            val found = result.getJSONArray("items").objects()
            viewModelScope.launch {
                resultQuery = args.getString("query")
                localHits = false
                hits = found
                message = if (found.isEmpty()) "서버에서 관련 자료를 찾지 못했습니다." else "검색 결과 ${found.size}건"
            }
        } else if (action == "search") {
            val answer = result.getString("text")
            viewModelScope.launch { resultQuery = args.getString("query"); output = answer }
        } else if (action == "run" || action == "result") {
            val answer = goalAnswer(result)
            viewModelScope.launch {
                output = answer
                manual = action == "run"
                if (manual) publication = obj(
                    "features" to scope.list("features"),
                    "evidence_revision" to result.optString("evidence_revision")
                )
            }
        }
    }
    fun <T> online(
        action: String,
        args: Obj = Obj(),
        decode: (Obj) -> T,
        onConflict: () -> Unit = {},
        receive: (T) -> Unit,
    ) = onlineRequest(action, { args }, decode, onConflict, receive)

    private fun <T> onlineRequest(
        action: String,
        args: () -> Obj,
        decode: (Obj) -> T,
        onConflict: () -> Unit = {},
        receive: (T) -> Unit,
    ) {
        var reply: (() -> Unit)? = null
        val activeTeam = team
        perform(refresh = false, onlineAccess = true, onComplete = { reply?.invoke() },
            onRejected = { if (it == 409) onConflict() }) { root, state ->
            val payload = args()
            val result = try {
                call(root, activeTeam, action, payload)
            } catch (error: Rejected) {
                if (error.status == 403) delta(root, activeTeam, state)
                throw error
            }
            if (action == "personal_insights" && payload.optString("op") == "plan") {
                delta(root, activeTeam, state)
            }
            val value = decode(result)
            reply = { receive(value) }
        }
    }

    fun selectCapture(uri: Uri, fromShare: Boolean = false) = loadCapture(fromShare) {
        CaptureFile.open(getApplication<Application>().contentResolver, uri)
    }

    fun shareText(text: String) = loadCapture(fromShare = true) { CaptureFile.sharedText(text) }

    private fun loadCapture(fromShare: Boolean, read: () -> CaptureFile) {
        if (fromShare) {
            pendingShare = true
            captureRoute++
        }
        captureRead?.cancel()
        captureFile = null
        captureRequest = requestID()
        captureMessage = ""
        captureLoading = true
        captureRead = viewModelScope.launch {
            try {
                captureFile = withContext(Dispatchers.IO) { read() }
            } catch (error: InvalidCapture) {
                captureMessage = if (error.tooLarge) "640 KiB 이하인 파일을 선택하세요."
                    else "내용이 있는 파일을 선택하세요."
            } catch (error: CancellationException) {
                throw error
            } catch (_: Exception) {
                captureMessage = "파일을 열 수 없습니다. 파일을 다시 선택하세요."
            }
            captureLoading = false
        }
    }

    fun routeShare() { pendingShare = false }

    fun clearCapture() {
        pendingShare = false
        captureRead?.cancel()
        captureFile = null
        captureLoading = false
        captureMessage = ""
        captureRequest = requestID()
    }

    fun changedCapture() { captureRequest = requestID() }

    fun submitCapture(description: String, saved: () -> Unit) {
        val file = captureFile ?: return
        if (team.isNotEmpty()) return
        val request = captureRequest
        onlineRequest("capture", { file.arguments(request, description) }, { it.getString("id") }) {
            if (captureRequest == request) {
                clearCapture()
                captureMessage = "${file.name} 파일을 개인 자료에 저장했습니다."
                saved()
            }
        }
    }

    fun updatePushPreference(enabled: Boolean) {
        if (team.isNotEmpty()) return
        perform(false, onComplete = { PushSync.scheduleRegistration(getApplication(), replace = true) }) { root, _ ->
            root.put("fcm_enabled", enabled)
            save(root)
        }
    }

    fun search(query: String) = perform(false) { _, state ->
        val found = state.search(query, System.currentTimeMillis())
        viewModelScope.launch {
            resultQuery = query
            localHits = true
            hits = found
            val summary = if (found.isEmpty()) "이 기기에 저장된 자료에서 찾지 못했습니다." else "검색 결과 ${found.size}건"
            message = if (state.optJSONObject("corpus")?.optBoolean("partial") == true)
                "$summary · 일부 자료를 동기화하지 못해 기기 검색 결과에서 빠질 수 있습니다."
            else summary
        }
    }
}

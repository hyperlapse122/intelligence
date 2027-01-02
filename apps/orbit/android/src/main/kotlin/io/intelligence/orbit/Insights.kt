package io.intelligence.orbit

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.*
import androidx.compose.ui.unit.dp

@Composable
private fun Field(label: String, value: String, enabled: Boolean, limit: Int = 256, edit: (String) -> Unit) {
    OutlinedTextField(value, { edit(it.take(limit)) }, Modifier.fillMaxWidth(), enabled = enabled,
        label = { Text(label) }, maxLines = 4)
}

@Composable
private fun Choice(label: String, options: Map<String, String>, selected: String, enabled: Boolean, select: (String) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        OutlinedButton({ open = true }, enabled = enabled) { Text("$label · ${options[selected] ?: "선택"} ▾") }
        DropdownMenu(open, { open = false }) {
            options.forEach { (id, name) ->
                DropdownMenuItem({ Text(name) }, { open = false; select(id) })
            }
        }
    }
}

@Composable
private fun ConfirmRemoval(label: String, detail: String, enabled: Boolean, accept: () -> Unit) {
    var confirming by remember { mutableStateOf(false) }
    TextButton({ confirming = true }, enabled = enabled) { Text(label) }
    if (confirming) AlertDialog(
        onDismissRequest = { confirming = false },
        title = { Text(label) },
        text = { Text(detail) },
        confirmButton = {
            TextButton({ confirming = false; accept() }, enabled = enabled) { Text(label) }
        },
        dismissButton = { TextButton({ confirming = false }) { Text("돌아가기") } },
    )
}

@Composable
private fun SourceButton(m: OrbitModel, citation: Obj) {
    var source by remember(citation) { mutableStateOf<String?>(null) }
    TextButton({
        if (source != null) source = null
        else m.online("resolve", obj("citation" to citation), { it.getString("text") }) { source = it }
    }, enabled = !m.busy) { Text(if (source == null) "출처 보기" else "출처 접기") }
    source?.let { SelectionContainer { Text(it) } }
}

@Composable
internal fun ResearchPanel(m: OrbitModel, evidence: Pair<String, String?>) {
    var goals by remember(evidence) { mutableStateOf<List<Obj>?>(null) }
    var query by rememberSaveable { mutableStateOf("") }
    val ceiling = minOf(100, m.scope.optJSONObject("limits")?.optInt("budget", 24) ?: 24)
    var budget by rememberSaveable(ceiling) { mutableStateOf(minOf(16, ceiling).toString()) }
    var days by rememberSaveable { mutableStateOf("30") }
    val creationKey = rememberSaveable(query, budget, days) { requestID() }
    val load = {
        goals = null
        m.online("autonomy", obj("op" to "list"), { it.list("goals").objects() }) { goals = it }
    }
    key(evidence) { LoadOnline(m, load) }
    fun submit(args: Obj, success: () -> Unit = {}) {
        m.online("autonomy", args, { it }) { next ->
            goals = listOf(next) + goals.orEmpty().filterNot { it.getString("id") == next.getString("id") }
            success()
        }
    }
    LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        item {
            Heading("새 조사")
            Text("설정에 따라 조사 주제와 의견을 AI 모델에 보냅니다.")
            Field("조사 주제", query, !m.busy, 1024) { query = it }
            Field("예산 (1~${ceiling}단위)", budget, !m.busy, 3) { budget = it }
            Field("기간 (1~365일)", days, !m.busy, 3) { days = it }
            Button({
                submit(obj("op" to "create", "request_id" to creationKey, "query" to query.trim(), "budget" to budget.toInt(),
                    "horizon_days" to days.toInt())) { query = "" }
            }, enabled = !m.busy && query.isNotBlank() && budget.toIntOrNull() in 1..ceiling &&
                days.toIntOrNull() in 1..365) { Text("조사 추가") }
            TextButton(load, enabled = !m.busy) { Text("조사 목록 새로고침") }
            if (goals?.isEmpty() == true) Text("등록한 조사가 없습니다.")
        }
        items(goals.orEmpty(), key = { it.getString("id") }) { goal ->
            val id = goal.getString("id")
            val state = goal.getString("status")
            var note by rememberSaveable { mutableStateOf("") }
            val expected = org.json.JSONArray().put(goal.getInt("revision")).put(goal.getInt("spent")).put(state)
            fun change(op: String) = submit(obj("op" to op, "id" to id, "expected" to expected))
            Heading(goal.getString("query"))
            Text("${goalState(state)} · 예산 ${goal.getInt("spent")}/${goal.getInt("budget")}단위 사용")
            val revise = goal.optBoolean("can_revise",
                state !in setOf("expired", "cancelled", "exhausted") &&
                    goal.getInt("spent") < goal.getInt("budget") &&
                    System.currentTimeMillis() / 1000 < goal.optLong("deadline"))
            if (goal.optBoolean("stale")) Text(if (revise) "근거 자료가 바뀌었습니다. 계획을 다시 세워 주세요." else "근거 자료가 바뀌어 이전 결과를 숨겼습니다.")
            goal.list("steps").objects().forEach {
                val stage = when (it.getString("agent")) {
                    "planner" -> "계획"
                    "researcher" -> "자료 조사"
                    "reviewer" -> "검토"
                    else -> "추천"
                }
                Text("$stage · ${goalState(it.getString("status"))} · ${it.getString("query")}")
                it.optJSONArray("result")?.strings()?.forEach { question -> Text(question) }
                it.optJSONObject("result")?.let { result ->
                    result.optString("answer").takeIf { answer -> answer.isNotBlank() }?.let { answer ->
                        SelectionContainer { Text(answer) }
                    }
                    result.list("memories").objects().forEach { memory ->
                        Text(listOf("subject", "predicate", "object").joinToString(" → ") { key -> memory.optString(key) })
                    }
                    for (field in listOf("evidence", "suggestions")) {
                        result.list(field).objects().forEach { item ->
                            Text(item.optString("quote", item.optString("evidence")))
                            item.optJSONObject("citation")?.let { citation -> SourceButton(m, citation) }
                        }
                    }
                }
            }
            goal.list("recommendations").strings().forEach { Text("추천 · $it") }
            if (state == "ready" && !goal.optBoolean("stale")) {
                Button({ change("run") }, enabled = !m.busy) { Text("한 단계 실행") }
            }
            if (state == "ready" || state == "running") {
                TextButton({ change("pause") }, enabled = !m.busy) { Text("일시 중지") }
            }
            if (state != "cancelled" && state != "expired") {
                ConfirmRemoval("조사 취소", "조사 단계, 결과, 의견을 삭제합니다.", !m.busy) { change("cancel") }
            }
            if (state == "paused" && !goal.optBoolean("stale")) TextButton({ change("resume") }, enabled = !m.busy) { Text("재개") }
            if (revise) {
                Text("계획을 다시 세우면 기존 단계를 교체하고 남은 예산과 기한을 유지합니다.")
                TextButton({ change("replan") }, enabled = !m.busy) { Text("계획 다시 세우기") }
                if ("feedback" in m.scope.list("features").strings()) {
                    Field("계획에 반영할 의견", note, !m.busy, 512) { note = it }
                    TextButton({
                        submit(obj("op" to "feedback", "id" to id, "expected" to expected, "text" to note.trim())) { note = "" }
                    }, enabled = !m.busy && note.isNotBlank()) { Text("의견 반영해 다시 세우기") }
                }
            }
            HorizontalDivider()
        }
    }
}

private val reports = mapOf("pre" to "회의 준비", "post" to "회의 결과", "map" to "팀 관계",
    "decisions" to "결정 사항", "risks" to "위험과 의존 관계", "onboarding" to "신규 구성원 안내")
private val permissions = mapOf("read" to "읽기", "ai" to "AI", "analyze" to "분석", "ask" to "질문",
    "index" to "색인", "graph" to "관계", "resolve" to "출처 확인", "reason" to "추론",
    "external" to "외부 전송", "audit" to "감사")

@Composable
internal fun TeamPanel(m: OrbitModel) {
    val allowed = m.scope.list("reports").strings()
    val features = m.scope.list("features").strings()
    val options = buildMap {
        putAll(reports.filterKeys { it in allowed })
        put("policy", "내 권한")
        if ("audit" in allowed) put("audit", "내 감사 기록 (관리자)")
    }
    var op by remember { mutableStateOf(options.keys.first()) }
    var query by remember { mutableStateOf("") }
    var synthesize by remember { mutableStateOf(false) }
    var rows by remember { mutableStateOf<List<Obj>?>(null) }
    val content = op in reports
    fun load(after: Long = 0) {
        val args = obj("op" to op)
        if (content) args.put("query", query.trim()).put("synthesize", synthesize)
        if (after > 0) args.put("after", after)
        rows = null
        m.online("team_insights", args, { it.list("items").objects() }) { rows = it }
    }
    LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        item {
            Choice("보고서", options, op, !m.busy) { op = it; rows = null; synthesize = false }
            if (content) {
                Field("문서 제목 또는 내용 (선택)", query, !m.busy, 512) { query = it; rows = null }
                if ("ai" in features) {
                    Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                        Checkbox(synthesize, { synthesize = it; rows = null },
                            Modifier.semantics { contentDescription = "AI 요약 요청" }, enabled = !m.busy)
                        Text("AI 요약 요청 (설정된 모델에 발췌문 전송)")
                    }
                }
            }
            Button({ load() }, enabled = !m.busy) { Text("${options[op]} 보기") }
            if (rows?.isEmpty() == true) Text("표시할 항목이 없습니다.")
        }
        items(rows.orEmpty()) { row ->
            val title = row.getString("title")
            val body = row.getString("text")
            val policy = op == "policy"
            Heading(if (policy) permissions[title] ?: title else title)
            Text(if (policy) if (body == "Allowed") "허용" else "차단" else body)
            if (row.optString("kind") == "synthesis") Text("AI 요약")
            row.optJSONObject("citation")?.let { citation ->
                SourceButton(m, citation)
            }
            HorizontalDivider()
        }
        if (op == "audit" && rows?.size == 100) item {
            TextButton({ load(rows!!.last().getLong("sequence")) }, enabled = !m.busy) { Text("다음 기록 보기") }
        }
    }
}

private val kinds = mapOf("goal" to "생활 목표", "habit" to "습관", "habit_log" to "습관 실천",
    "health" to "건강 측정", "exercise" to "운동", "expense" to "지출", "subscription" to "구독",
    "trip" to "여행", "contact" to "연락처")
private val fields = mapOf(
    "goal" to listOf("name", "action", "target_date"),
    "habit" to listOf("name"),
    "habit_log" to listOf("habit_id", "date"),
    "health" to listOf("date", "metric", "value", "unit"),
    "exercise" to listOf("date", "activity", "minutes"),
    "expense" to listOf("date", "name", "amount", "currency"),
    "subscription" to listOf("name", "amount", "currency", "cadence", "next_date"),
    "trip" to listOf("location", "zone", "start_date", "end_date"),
    "contact" to listOf("name", "relationship", "email", "phone", "birthday"),
    "plan" to listOf("goal_id", "date", "time", "minutes"),
)
private val optionalFields = setOf("target_date", "email", "phone", "birthday")
private val labels = mapOf("target_date" to "목표일", "email" to "이메일", "phone" to "전화번호",
    "birthday" to "생일", "name" to "이름", "action" to "일정 제목", "date" to "날짜",
    "metric" to "측정 항목", "value" to "측정값", "unit" to "단위", "activity" to "운동 종류",
    "minutes" to "소요 시간 (1~1440분)", "amount" to "금액", "currency" to "통화 코드 (예시 KRW)",
    "cadence" to "결제 주기", "next_date" to "다음 결제일", "location" to "여행지",
    "zone" to "시간대 (예시 Asia/Seoul)", "start_date" to "시작일", "end_date" to "종료일",
    "relationship" to "관계", "time" to "시작 시간 (HH:MM)", "goal_id" to "생활 목표", "habit_id" to "습관")
private val cadences = mapOf("weekly" to "매주", "monthly" to "매월", "yearly" to "매년")

internal fun personalRequest(kind: String, id: String, values: Map<String, String>, original: Obj? = null, generation: Long = 0): Obj? {
    if (original != null && (original.optString("kind") != kind || original.optString("id") != id)) return null
    val data = Obj()
    for (key in fields.getValue(kind)) {
        val raw = values[key]?.trim().orEmpty()
        if (raw.isEmpty()) {
            if (key in optionalFields) continue
            return null
        }
        when (key) {
            "minutes" -> data.put(key, raw.toIntOrNull()?.takeIf { it in 1..1440 } ?: return null)
            "value" -> data.put(key, raw.toDoubleOrNull()?.takeIf { it in -1e15..1e15 } ?: return null)
            "currency" -> data.put(key, raw.uppercase())
            else -> data.put(key, raw)
        }
    }
    if (kind == "health" && original != null && original.optString("date") == data.getString("date")) {
        original.opt("measured_at")?.let { data.put("measured_at", it) }
    }
    return if (kind == "plan") data.put("op", "plan").put("operation", id)
        else obj("op" to "save", "generation" to generation, "expected" to (original ?: Obj.NULL), "record" to data.put("kind", kind).put("id", id))
}

internal fun describe(row: Obj): String {
    val kind = row.getString("kind")
    return fields.getValue(kind).filter { row.has(it) }.joinToString(" · ") {
        if (it == "date" && !row.isNull("measured_at")) return@joinToString row.getString("measured_at")
        val value = row.get(it).toString()
        if (it == "cadence") cadences[value] ?: value else value
    }
}

internal fun relationLabel(row: Obj): String {
    val name = row.getString("name")
    return if (row.optString("kind") == "goal") "$name · ${row.getString("action")}" else name
}

private fun summaryLines(summary: Obj) = buildList {
    add("${summary.getString("date")} · ${summary.getString("zone")}")
    summary.list("habits").objects().forEach {
        val today = if (it.getBoolean("completed_today")) "실천 완료" else "미완료"
        add("${it.getString("name")} · $today · ${it.getInt("streak")}일 연속 · 최근 7일 중 ${it.getInt("completed_last_7_days")}일")
    }
    add("최근 7일 운동 ${summary.getJSONObject("exercise").getInt("minutes")}분")
    val spending = summary.getJSONObject("spending")
    spending.keys().forEach { add("이번 달 지출 ${spending.getString(it)} $it") }
    summary.optJSONObject("travel")?.let { add("여행 · ${describe(it)}") }
    for (key in listOf("health", "subscriptions", "contacts", "goals")) {
        summary.list(key).objects().forEach {
            val prefix = if (key == "subscriptions") "${it.getString("renewal_date")} 결제 예정"
                else kinds[it.getString("kind")]
            add("$prefix · ${describe(it)}")
        }
    }
    summary.list("plans").objects().forEach {
        add("${it.getString("time")} · ${it.getJSONObject("change").getJSONObject("Create").getString("title")} · ${it.getInt("minutes")}분 · ${it.getString("zone")}")
    }
}

@Composable
internal fun PersonalPanel(m: OrbitModel) {
    val modes = buildMap {
        if ("analyze" in m.scope.list("features").strings()) put("summary", "오늘 요약")
        put("records", "기록 목록")
        putAll(kinds)
        put("plan", "일정 제안")
        put("import_health", "건강·운동 기록 가져오기")
    }
    var selected by rememberSaveable { mutableStateOf(modes.keys.first()) }
    var editing by remember { mutableStateOf<Pair<Obj, Long>?>(null) }
    val mode = editing?.first?.getString("kind") ?: selected.takeIf { it in modes } ?: modes.keys.first()
    PersonalForm(m, modes, mode, editing, { editing = it }) { selected = it }
}

@Composable
private fun PersonalForm(m: OrbitModel, modes: Map<String, String>, mode: String,
    editing: Pair<Obj, Long>?, editRecord: (Pair<Obj, Long>?) -> Unit, select: (String) -> Unit) {
    val original = editing?.first
    key(mode, original) {
        var message by remember { mutableStateOf("") }
        var id by remember { mutableStateOf(original?.getString("id") ?: requestID()) }
        val values = remember {
            mutableStateMapOf<String, String>().apply {
                if (original != null) for (field in fields.getValue(mode)) {
                    if (original.has(field)) put(field, original.get(field).toString())
                }
            }
        }
        var options by remember { mutableStateOf<Map<String, String>?>(null) }
        var lines by remember { mutableStateOf<List<String>?>(null) }
        var generations by remember { mutableStateOf(Obj()) }
        var saved by remember { mutableStateOf<List<Obj>?>(null) }
        var raw by remember { mutableStateOf("") }
        var preview by remember { mutableStateOf<Obj?>(null) }
        val relation = when (mode) { "habit_log" -> "habit"; "plan" -> "goal"; else -> null }
        val load = {
            if (mode == "records") {
                saved = null
                m.online("personal_insights", obj("op" to "list"), { it }) {
                    generations = it.optJSONObject("generations") ?: Obj()
                    saved = it.list("items").objects()
                }
            } else if (relation != null) {
                m.online("personal_insights", obj("op" to "list", "kind" to relation), {
                    it.list("items").objects().associate { row -> row.getString("id") to relationLabel(row) }
                }) { options = it }
            } else if (mode == "summary") {
                lines = null
                m.online("personal_insights", obj("op" to "summary"), ::summaryLines) { lines = it }
            }
            Unit
        }
        if (relation != null || mode == "summary" || mode == "records") LoadOnline(m, load)
        LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            item {
                if (original == null) Choice("개인 기록", modes, mode, !m.busy, select)
                else {
                    Heading("${kinds[mode]} 수정")
                    TextButton({ editRecord(null) }, enabled = !m.busy) { Text("수정 취소") }
                }
                if (message.isNotBlank()) Text(message, Modifier.semantics { liveRegion = LiveRegionMode.Polite })
                if (mode == "summary") TextButton(load, enabled = !m.busy) { Text("오늘 요약 새로고침") }
            }
            if (mode == "records") {
                item {
                    TextButton(load, enabled = !m.busy) { Text("기록 새로고침") }
                    if (saved?.isEmpty() == true) Text("저장한 기록이 없습니다.")
                }
                items(saved.orEmpty(), key = { it.getString("kind") + ":" + it.getString("id") }) { row ->
                    val kind = row.getString("kind")
                    val detail = if (kind in fields) describe(row) else kind
                    Text(kinds[kind] ?: kind)
                    Text(detail)
                    val generation = generations.optLong("$kind:${row.getString("id")}")
                    if (kind in kinds) TextButton({ editRecord(row to generation) }, enabled = !m.busy) { Text("기록 수정") }
                    ConfirmRemoval("기록 삭제", detail, !m.busy) {
                        m.online("personal_insights", obj("op" to "delete", "kind" to kind,
                            "id" to row.getString("id"), "expected" to row, "generation" to generation), { it }) {
                            if (it.optBoolean("restored")) {
                                message = "다른 기기에서 복원한 기록을 유지했습니다. 기록을 새로고침해 주세요."
                            } else {
                                saved = saved?.filterNot { current -> current === row }
                                message = if (it.getBoolean("deleted")) "기록을 삭제했습니다." else "이미 삭제된 기록입니다."
                            }
                        }
                    }
                    HorizontalDivider()
                }
            }
            items(lines.orEmpty()) { Text(it) }
            if (mode == "import_health") {
                item {
                    Text("CSV, JSON 배열 또는 FHIR 기록을 붙여 넣으세요. 개인 서버에서 최대 500건을 확인합니다.")
                    Field("건강·운동 기록", raw, !m.busy, Int.MAX_VALUE) { raw = it; preview = null; message = "" }
                    Button({
                        m.online("personal_insights", obj("op" to "preview_health", "text" to raw),
                            { it }) { preview = it }
                    }, enabled = !m.busy && raw.isNotBlank()) { Text("미리 보기") }
                }
                preview?.let { snapshot ->
                    val batch = snapshot.getJSONArray("items")
                    val existing = snapshot.getJSONArray("existing")
                    val matches = (0 until batch.length()).count { batch.getJSONObject(it).has("legacy_id") }
                    val replacements = (0 until batch.length()).count { existing.getBoolean(it) } - matches
                    item { Text("새 기록 ${batch.length() - replacements - matches}건 · 기존 기록 덮어쓰기 ${replacements}건") }
                    items(batch.length()) { index ->
                        val action = when {
                            batch.getJSONObject(index).has("legacy_id") -> "출처 확인"
                            existing.getBoolean(index) -> "덮어쓰기"
                            else -> "추가"
                        }
                        Text("$action · ${describe(batch.getJSONObject(index))}")
                    }
                    item {
                        fun save(separate: Boolean) {
                            val args = obj("op" to "import_health", "records" to batch,
                                "version" to snapshot.getString("version"), "keep_separate" to separate)
                            m.online("personal_insights", args, { it.getJSONArray("items").length() }) {
                                raw = ""; preview = null; message = "개인 기록 ${it}건을 저장했습니다."
                            }
                        }
                        if (matches > 0) {
                            Text("출처 확인 ${matches}건은 출처가 없는 이전 기록과 ID 및 측정값이 일치합니다. 모두 같은 출처라면 연결하세요. 별도로 저장하면 두 기록이 모두 남습니다.")
                            Button({ save(false) }, enabled = !m.busy) { Text("기존 기록에 출처 연결 후 저장") }
                            TextButton({ save(true) }, enabled = !m.busy) { Text("별도 기록으로 저장") }
                        } else {
                            Button({ save(false) }, enabled = !m.busy) { Text("${batch.length()}건 저장") }
                        }
                    }
                }
            }
            if (mode in fields) item {
                if (mode == "plan") Text("여행 중에는 여행지 시간을 사용합니다. 승인하면 일정에 추가됩니다.")
                fields.getValue(mode).forEach { field ->
                    val label = labels.getValue(field) + if (field in optionalFields) " (선택)" else ""
                    val edit = { value: String ->
                        values[field] = value
                        if (original == null) id = requestID()
                        message = ""
                    }
                    when (field) {
                        "habit_id", "goal_id" -> {
                            if (options.isNullOrEmpty()) {
                                if (options == null) TextButton(load, enabled = !m.busy) { Text("$label 불러오기") }
                                else Text("먼저 개인 기록에서 '$label' 항목을 추가하세요.")
                            } else Choice(label, options!!, values[field].orEmpty(), !m.busy, edit)
                        }
                        "cadence" -> Choice(label, cadences, values[field].orEmpty(), !m.busy, edit)
                        else -> Field(if (field.endsWith("date") || field == "birthday") "$label (YYYY-MM-DD)" else label,
                            values[field].orEmpty(), !m.busy, 512, edit)
                    }
                }
                val request = personalRequest(mode, id, values, original, editing?.second ?: 0L)
                Button({
                    m.online("personal_insights", requireNotNull(request), { it }) { reply ->
                        message = if (mode == "plan" && !reply.optBoolean("pending"))
                            "이미 처리한 요청입니다. 다시 제안하려면 일정을 확인해 주세요."
                        else if (mode == "plan")
                            "${reply.getString("date")} ${reply.getString("time")} (${reply.getString("zone")}) 일정을 제안했습니다. 승인 탭에서 확인하세요."
                            else "개인 기록을 저장했습니다."
                        if (original != null) editRecord(null)
                        else {
                            values.clear()
                            id = requestID()
                        }
                    }
                }, enabled = !m.busy && request != null) { Text(if (mode == "plan") "일정 제안" else if (original != null) "수정 저장" else "개인 기록 저장") }
            }
        }
    }
}

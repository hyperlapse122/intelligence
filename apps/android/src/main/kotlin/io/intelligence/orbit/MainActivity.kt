package io.intelligence.orbit

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.*
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import java.time.*
import java.time.format.DateTimeFormatter

class MainActivity : ComponentActivity() {
    private val model: OrbitModel by viewModels()
    override fun onResume() { super.onResume(); model.resume() }
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            val scheme = if (isSystemInDarkTheme()) darkColorScheme(primary = Color(0xFFB8BFFF))
                         else lightColorScheme(primary = Color(0xFF404BB5), surface = Color(0xFFFAF9FF))
            MaterialTheme(colorScheme = scheme) {
                Surface(Modifier.fillMaxSize()) {
                    Box(Modifier.safeDrawingPadding().imePadding(),contentAlignment = Alignment.TopCenter) {
                        when {
                            !model.ready -> CircularProgressIndicator()
                            model.person.isEmpty() -> Pairing(model)
                            else -> key(model.person,model.team) { Workspace(model, intent.getIntExtra("page", 0).coerceIn(0,3)) }
                        }
                    }
                }
            }
        }
    }
}

@Composable private fun Status(m: OrbitModel) {
    if (m.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
    if (m.message.isNotEmpty()) Text(m.message, Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
}

@Composable private fun Pairing(m: OrbitModel) {
    var address by rememberSaveable { mutableStateOf("") }
    var code by remember { mutableStateOf("") }
    val ink = MaterialTheme.colorScheme.primary
    Column(Modifier.widthIn(max = 500.dp).fillMaxSize().verticalScroll(rememberScrollState())
        .padding(horizontal = 26.dp, vertical = 36.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Canvas(Modifier.size(38.dp)) {
                drawCircle(ink, size.width * .41f, style = Stroke(2.dp.toPx()))
                drawCircle(ink, size.width * .13f)
                drawCircle(ink, size.width * .1f, Offset(size.width * .82f, size.height * .24f))
            }
            Text("Intelligence Orbit", style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold)
        }
        Spacer(Modifier.height(24.dp))
        Text("기기 연결", style = MaterialTheme.typography.headlineLarge, fontWeight = FontWeight.Bold)
        Text("웹의 개인 공간에서 기능 권한을 열고 연결 코드를 발급하세요. 코드는 5분 동안 한 번만 사용할 수 있습니다.",
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        OutlinedTextField(address, { address = it }, Modifier.fillMaxWidth(), singleLine = true,
            label = { Text("서버 주소") }, placeholder = { Text("https://orbit.example.com") },
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri))
        OutlinedTextField(code, { code = it }, Modifier.fillMaxWidth(), singleLine = true,
            label = { Text("연결 코드") }, visualTransformation = PasswordVisualTransformation(),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password))
        Button({ m.connect(address, code) }, Modifier.fillMaxWidth().heightIn(min = 52.dp),
            enabled = !m.busy && address.isNotBlank() && code.isNotBlank()) { Text("이 기기 연결") }
        Status(m)
    }
}

@Composable private fun Workspace(m: OrbitModel, initial: Int) {
    var menu by remember { mutableStateOf(false) }
    var confirm by remember { mutableStateOf(false) }
    var tab by rememberSaveable { mutableIntStateOf(if (m.team.isEmpty()) initial else 0) }
    val tabs = if (m.team.isEmpty()) listOf("일정","검색","목표","초안","승인") else listOf("검색","목표","초안")
    val scope = m.scope
    Column(Modifier.widthIn(max = 840.dp).fillMaxSize().padding(horizontal = 16.dp),verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Row(Modifier.fillMaxWidth(),verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.weight(1f)) {
                TextButton({ menu = true }, enabled = !m.busy) { Text(m.team.ifEmpty { "개인 공간" } + " ▾") }
                DropdownMenu(menu,{ menu = false }) {
                    for (name in listOf("") + m.teams) DropdownMenuItem({ Text(name.ifEmpty { "개인 공간" }) },{ menu=false; m.select(name) })
                    HorizontalDivider()
                    DropdownMenuItem({ Text("기기 연결 해제") },{ menu=false; confirm=true })
                }
            }
            TextButton({ m.refresh() }, enabled = !m.busy) { Text("동기화") }
        }
        Status(m)
        if (!scope.has("validated")) {
            Text("공간을 열려면 서버에 연결해 동기화하세요.")
            return@Column
        }
        PrimaryScrollableTabRow(tab, edgePadding = 0.dp) {
            tabs.forEachIndexed { index, label -> Tab(tab == index,{ if (tab != index) { m.output = ""; m.hits = emptyList(); tab = index } },text = { Text(label) }) }
        }
        val page = tabs[tab]
        val rows = scope.getJSONObject("rows")
        val values = rows.keys().asSequence().map { rows.getJSONObject(it) }.filter {
            it.getString("collection") == if (page == "일정") "agenda" else "goals"
        }.map { it.getJSONObject("value") }.toList()
        if (page in listOf("목표","초안") && "goals" !in scope.list("features").strings()) Text("목표 권한이 꺼져 있습니다.")
        else when (page) {
            "검색" -> Search(m)
            "일정" -> LazyColumn {
                item { Heading("이번 주 일정과 할 일") }
                if (values.isEmpty()) item { Text("이번 주 일정이 없습니다.") }
                items(values.sortedBy { it.getLong("start") }) { row ->
                    val date = Instant.ofEpochSecond(row.getLong("start")).atZone(ZoneId.systemDefault())
                    val state = when (row.optString("status")) { "completed" -> "완료"; "overdue" -> "기한 지남"; else -> "예정" }
                    ListItem(headlineContent = { Text(row.getString("title")) }, supportingContent = {
                        Text(date.format(DateTimeFormatter.ofPattern("M월 d일 HH:mm")) + " · " + state)
                    })
                }
            }
            "목표" -> Goals(m, values)
            "초안" -> Draft(m)
            "승인" -> Decisions(m)
        }
    }
    if (confirm) AlertDialog(onDismissRequest = { confirm=false },title = { Text("이 기기에서 연결을 해제할까요?") },
        text = { Text("저장된 자료와 아직 전송하지 않은 변경 사항이 이 기기에서 삭제됩니다.") },
        confirmButton = { TextButton({ confirm=false; m.disconnect() }) { Text("연결 해제") } },
        dismissButton = { TextButton({ confirm=false }) { Text("취소") } })
}

@Composable private fun Heading(text: String) = Text(text, Modifier.padding(vertical = 12.dp).semantics { heading() },
    style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)

@Composable private fun Search(m: OrbitModel) {
    var query by remember { mutableStateOf("") }
    val features = m.scope.list("features").strings()
    val documentSearch = features.containsAll(corpusFeatures)
    val offlineSearch = documentSearch && m.scope.lease() > 0L
    val canSearch = !m.busy && query.isNotBlank()
    val searchServer = { m.request("hybrid", obj("query" to query)) }
    OutlinedTextField(query, { query = it }, Modifier.fillMaxWidth(),
        label = { Text(if (documentSearch) "검색어" else "질문") },
        trailingIcon = {
            if (offlineSearch) TextButton({ m.search(query) }, enabled = canSearch) { Text("기기에서 검색") }
            else if (documentSearch) TextButton(searchServer, enabled = canSearch) { Text("서버에서 검색") }
        })
    if (offlineSearch) TextButton(searchServer, enabled = canSearch) { Text("서버에서 검색") }
    if ("ask" in features) {
        TextButton({ m.request("search", obj("query" to query)) }, enabled = canSearch) {
            Text("서버에서 질문하기")
        }
    }
    LazyColumn {
        if (m.output.isNotEmpty()) item { Text(m.output) }
        items(m.hits) { doc ->
            var open by remember(doc) { mutableStateOf(false) }
            Text(doc.getString("source"), color = MaterialTheme.colorScheme.primary)
            Heading(doc.getString("title"))
            Text(doc.getString("text"),maxLines = if (open) Int.MAX_VALUE else 4)
            TextButton({ open = !open }) { Text(if (open) "접기" else "전체 보기") }
            HorizontalDivider()
        }
    }
}

@Composable private fun Draft(m: OrbitModel) {
    val s = m.scope
    val revision = s.getString("revision")
    val serverDraft = s.getString("draft")
    val edit = s.optJSONObject("edit")
    val base = edit?.getString("draft") ?: serverDraft
    val baseRevision = edit?.getString("revision") ?: revision
    val baseDraft = edit?.optString("base_draft", serverDraft) ?: serverDraft
    var text by remember { mutableStateOf(base) }
    var original by remember { mutableStateOf(base) }
    var basedOn by remember { mutableStateOf(baseRevision) }
    var basedOnDraft by remember { mutableStateOf(baseDraft) }
    LaunchedEffect(base, baseRevision, baseDraft) {
        if (text == original || text == base) {
            text = base
            original = base
            basedOn = baseRevision
            basedOnDraft = baseDraft
        }
    }
    val conflict = s.conflict()
    Column(Modifier.verticalScroll(rememberScrollState()),verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Heading("공유 초안")
        OutlinedTextField(text, { if (it.length <= 4096) text = it }, Modifier.fillMaxWidth(),
            enabled = !m.busy, minLines = 5, label = { Text("이 기기의 초안") })
        if (conflict) {
            Text("다른 기기가 저장한 초안",fontWeight = FontWeight.Bold)
            Text(serverDraft)
            OutlinedButton({
                text = serverDraft
                original = serverDraft
                basedOn = revision
                basedOnDraft = serverDraft
                m.draft(null, revision, serverDraft)
            }, enabled = !m.busy) { Text("서버 초안 사용") }
        }
        Button({
            original = text
            if (conflict) m.draft(text, revision, serverDraft) else m.draft(text, basedOn, basedOnDraft)
        }, enabled = !m.busy) {
            Text(when {
                conflict -> "내 내용으로 교체"
                s.lease() == 0L -> "서버에 저장"
                else -> "저장 후 동기화"
            })
        }
    }
}

@Composable private fun Goals(m: OrbitModel, rows: List<Obj>) {
    var title by remember { mutableStateOf("") }
    var query by remember { mutableStateOf("") }
    val targets = m.scope.list("targets").strings()
    val eventLimit = m.scope.eventLimit()
    val events = remember { mutableStateListOf<Obj>() }
    LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item {
            Heading("새 목표")
            OutlinedTextField(title,{ title=it.take(120) },Modifier.fillMaxWidth(),label = { Text("목표 이름") })
            OutlinedTextField(query,{ query=it.take(4096) },Modifier.fillMaxWidth(),label = { Text("요청 내용") })
        }
        items(events) { event ->
            ListItem(headlineContent = { Text(event.getJSONObject("action").getString("title")) },
                supportingContent = { Text(event.getString("name") + " · " + Instant.ofEpochSecond(event.getJSONObject("action").getLong("start")).atZone(ZoneId.systemDefault()).toLocalDateTime()) },
                trailingContent = { TextButton({ events.remove(event) }) { Text("삭제") } })
        }
        if (targets.isNotEmpty() && events.size < eventLimit) item { AddEvent(targets) { events.add(it) } }
        item {
            if (targets.isNotEmpty() && events.size >= eventLimit) {
                Text("일정은 최대 ${eventLimit}개까지 추가할 수 있습니다.")
            }
            Button({ m.queue(title, query, JSONArray(events)) { title=""; query=""; events.clear() } },
                enabled = !m.busy && title.isNotBlank() && query.isNotBlank() && events.size <= eventLimit) {
                Text(if (m.scope.lease() == 0L) "서버에 전송" else "저장 후 전송")
            }
            if (m.output.isNotEmpty()) Text(m.output)
            Heading("전송 대기 및 실행 기록")
        }
        items(m.scope.list("outbox").objects()) { item ->
            ListItem(headlineContent = { Text(item.getString("title")) },supportingContent = { Text("전송 대기 중") },
                trailingContent = { TextButton({ m.discard(item.getString("request_id")) },enabled = !m.busy) { Text("재시도 중지") } })
        }
        items(rows.sortedByDescending { it.optLong("expires") }) { row ->
            val args = obj("id" to row.getString("id"))
            val state = row.getString("state")
            Text(row.getString("title"),style = MaterialTheme.typography.titleMedium)
            Text(mapOf("completed" to "완료","pending" to "대기 중","running" to "실행 중","expired" to "만료","cancelled" to "취소","exhausted" to "예산 소진")[state] ?: state)
            if (state == "pending") TextButton({ m.request("run", args) },enabled = !m.busy) { Text("지금 실행") }
            if (row.optBoolean("has_result")) TextButton({ m.request("result", args) },enabled = !m.busy) { Text("결과 보기") }
            HorizontalDivider()
        }
    }
}

@Composable private fun AddEvent(targets: List<String>, add: (Obj) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    var title by remember { mutableStateOf("") }
    var target by remember(targets) { mutableStateOf(targets.first()) }
    var start by remember { mutableStateOf("") }
    var minutes by remember { mutableStateOf("60") }
    if (!expanded) TextButton({ expanded = true }) { Text("일정 제안 추가") }
    else Column {
        Text("실행 후 일정마다 승인이 필요합니다.")
        targets.forEach { name -> FilterChip(target == name, { target=name }, { Text(name) }) }
        OutlinedTextField(title,{ title=it },label = { Text("일정 이름") })
        OutlinedTextField(start,{ start=it },label = { Text("시작 · 기기 시간대") },placeholder = { Text("2027-01-02 13:30") })
        OutlinedTextField(minutes,{ minutes=it },label = { Text("소요 시간(분)") },keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
        val instant = runCatching { LocalDateTime.parse(start.trim().replace(" ","T")).atZone(ZoneId.systemDefault()).toEpochSecond() }.getOrNull()
        val duration = minutes.toLongOrNull() ?: 0L
        Row {
            Button({
                val action = obj("kind" to "event","verb" to "create","title" to title,"start" to instant,"end" to (requireNotNull(instant) + duration * 60))
                add(obj("name" to target,"action" to action))
                expanded=false; title=""; start=""
            },enabled = title.isNotBlank() && instant != null && duration in 1..10080) { Text("목록에 추가") }
            TextButton({ expanded=false }) { Text("취소") }
        }
    }
}

@Composable private fun Decisions(m: OrbitModel) {
    val rows = m.scope.list("pending").objects()
    LazyColumn {
        if (rows.isEmpty()) item { Text("승인 요청이 없습니다.") }
        items(rows) { row ->
            Heading(row.getString("title"))
            Text(row.getJSONObject("expected").toString(2))
            Row {
                for (approve in listOf(true,false)) {
                    OutlinedButton({
                        m.request("decide",obj("id" to row.getString("id"),"kind" to row.getString("kind"),
                            "expected" to row.getJSONObject("expected"),"approve" to approve))
                    },enabled = !m.busy) { Text(if (approve) "승인" else "거절") }
                }
            }
        }
    }
}

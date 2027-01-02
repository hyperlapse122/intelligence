package io.intelligence.orbit

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.OpenDocument
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp

@Composable
internal fun LoadOnline(m: OrbitModel, load: () -> Unit) {
    var attempted by remember(m.connected) { mutableStateOf(false) }
    LaunchedEffect(m.connected, m.busy) {
        if (m.connected && !m.busy && !attempted) {
            attempted = true
            load()
        }
    }
}

@Composable
internal fun OrbitChat(m: OrbitModel, evidence: Pair<String, String?>) {
    val draft = rememberSaveable { mutableStateOf("") }
    key(evidence) { ChatResults(m, draft) }
}

@Composable
private fun ChatResults(m: OrbitModel, draft: MutableState<String>) {
    var query by draft
    var history by remember { mutableStateOf<List<ChatTurn>?>(null) }
    var recent by remember { mutableStateOf(emptyList<ChatTurn>()) }
    val load = {
        m.online("chat_history", decode = { reply -> reply.getJSONArray("items").objects().map { ChatTurn.from(it) } }) {
            history = it
            recent = emptyList()
        }
    }
    LoadOnline(m, load)
    LaunchedEffect(m.connected) {
        if (!m.connected) { history = null; recent = emptyList() }
    }

    LazyColumn(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item {
            OutlinedTextField(query, { query = it.take(4096) }, Modifier.fillMaxWidth(),
                enabled = !m.busy, label = { Text("질문") }, maxLines = 4)
            Button({
                val submitted = query.trim()
                m.online("chat", obj("query" to submitted), { ChatTurn.from(it, submitted) }) {
                    recent = listOf(it) + recent
                    query = ""
                }
            }, enabled = m.connected && !m.busy && query.isNotBlank()) { Text("질문 보내기") }
            if (!m.connected) Text("질문하려면 서버에 연결하세요.")
        }
        if (m.connected) {
            items(recent) { Turn(it) }
            item {
                Heading("이전 대화")
                if (history == null && !m.busy) TextButton(load) { Text("이전 대화 불러오기") }
                if (history?.isEmpty() == true && recent.isEmpty()) Text("이전 대화가 없습니다.")
            }
            items(history.orEmpty().asReversed()) { Turn(it) }
        }
    }
}

@Composable
private fun Turn(turn: ChatTurn) {
    var expanded by remember(turn) { mutableStateOf(false) }
    ListItem(headlineContent = { Text(turn.query) }, supportingContent = {
        SelectionContainer { Text(turn.text) }
    })
    if (turn.sources.isNotEmpty()) {
        TextButton({ expanded = !expanded }) {
            Text(if (expanded) "출처 접기" else "출처 ${turn.sources.size}개 보기")
        }
        if (expanded) turn.sources.forEach { source ->
            ListItem(headlineContent = { Text(source.title) }, supportingContent = {
                Column {
                    Text(source.source, style = MaterialTheme.typography.labelMedium)
                    SelectionContainer { Text(source.text) }
                }
            })
        }
    }
    HorizontalDivider()
}

@Composable
internal fun OrbitGraph(m: OrbitModel) {
    var filter by rememberSaveable { mutableStateOf("") }
    var appliedFilter by remember { mutableStateOf("") }
    var graph by remember { mutableStateOf<GraphPage?>(null) }
    var trail by remember { mutableStateOf(emptyList<String>()) }
    fun load(term: String, node: String? = null, visited: List<String> = emptyList()) {
        val args = obj("filter" to term, "offset" to 0)
        if (node != null) args.put("node", node)
        m.online("neighborhood", args, { GraphPage.from(it, 0) }) { reply ->
            graph = reply
            appliedFilter = term
            trail = visited
        }
    }

    fun more(page: GraphPage, args: Obj) {
        m.online("neighborhood", args, { GraphPage.from(it, args.getInt("offset")) }, onConflict = {
            graph = null
            trail = emptyList()
        }) { reply ->
            graph = reply.copy(edges = page.edges + reply.edges, offset = 0)
        }
    }
    LoadOnline(m) { load(filter.trim()) }
    LaunchedEffect(m.connected) {
        if (!m.connected) { graph = null; trail = emptyList() }
    }
    val canLoad = m.connected && !m.busy
    fun follow(node: String) {
        val current = graph?.node
        if (node != current) load(appliedFilter, node, visited = trail + listOfNotNull(current))
    }

    LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        item {
            OutlinedTextField(filter, { filter = it.take(4096) }, Modifier.fillMaxWidth(),
                singleLine = true, label = { Text("이름으로 찾기") })
            Button({ load(filter.trim()) }, enabled = canLoad) { Text("이름 찾기") }
            if (!m.connected) Text("관계를 보려면 서버에 연결하세요.")
        }
        if (!m.connected) return@LazyColumn
        graph?.let { page ->
            item {
                if (trail.isNotEmpty()) TextButton({
                    load(appliedFilter, trail.last(), visited = trail.dropLast(1))
                }, enabled = canLoad) { Text("이전 항목 보기") }
                if (page.node != null) {
                    Heading(page.node)
                    Text("연결 ${page.links}개")
                } else Text("일치하는 이름이 없습니다.")
            }
            items(page.edges) { edge ->
                val other = if (edge.subject == page.node) edge.target else edge.subject
                ListItem(headlineContent = { Text("${edge.subject} → ${edge.target}") },
                    supportingContent = { Text(edge.predicate) })
                if (other != page.node) TextButton({ follow(other) }, enabled = canLoad) {
                    Text("$other 관계 보기")
                }
                HorizontalDivider()
            }
            page.requestNext(appliedFilter)?.let { args ->
                item { TextButton({ more(page, args) }, enabled = canLoad) { Text("관계 더 보기") } }
            }
            if (page.names.isNotEmpty()) item { Heading("탐색할 이름") }
            items(page.names.filter { it != page.node }, key = { "name:$it" }) { name ->
                TextButton({ follow(name) }, enabled = canLoad) { Text(name) }
            }
        }
    }
}

@Composable
internal fun ActivityCenter(
    m: OrbitModel,
    goals: List<Obj>,
    openApprovals: () -> Unit,
    openGoals: () -> Unit,
) {
    val context = LocalContext.current
    val configured = remember(context) { PushSync.available(context) }
    var activity by remember { mutableStateOf<WorkspaceActivity?>(null) }
    val load = { m.online("activity", decode = WorkspaceActivity::from) { activity = it } }
    LoadOnline(m, load)
    LaunchedEffect(m.connected) { if (!m.connected) activity = null }
    val current = activity.takeIf { m.connected }
    val titles = goals.associateBy { it.optString("id") }
    LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        item {
            TextButton(load, enabled = !m.busy && m.connected) { Text("활동 새로고침") }
            if (!m.connected) Text("활동을 보려면 서버에 연결하세요.")
            current?.let { data ->
                ListItem(headlineContent = { Text(if (data.notify) "알림 권한 켜짐" else "알림 권한 꺼짐") })
                if (m.team.isEmpty() && configured) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text("이 기기에서 백그라운드 동기화 받기", Modifier.weight(1f))
                        Switch(m.pushOptIn, m::updatePushPreference, enabled = !m.busy && (data.notify || m.pushOptIn),
                            modifier = Modifier.semantics {
                                contentDescription = "이 기기에서 백그라운드 동기화 받기"
                            })
                    }
                    if (!data.notify) Text("받으려면 웹의 개인 공간에서 알림 권한을 켜세요.")
                }
                data.approvals?.let { count ->
                    if (m.team.isEmpty()) {
                        Text("승인 대기 ${count}건")
                        if (data.pendingIncomplete) Text("일부 출처를 확인할 수 없어 확인된 승인 요청만 표시합니다.")
                        TextButton(openApprovals) { Text("승인 목록 보기") }
                    }
                }
                if ("goals" in m.scope.list("features").strings()) {
                    Heading("목표 실행")
                    TextButton(openGoals) { Text("목표 보기") }
                    if (data.goals.isEmpty()) Text("실행 기록이 없습니다.")
                }
            }
        }
        items(current?.goals.orEmpty(), key = { it.id }) { goal ->
            ListItem(headlineContent = { Text(titles[goal.id]?.optString("title") ?: goal.id) },
                supportingContent = {
                    Column {
                        Text(goalState(goal.state))
                        Text("예산 사용량 ${goal.spent}")
                    }
                })
        }
    }
}

internal fun goalState(state: String) = when (state) {
    "completed" -> "완료"
    "ready" -> "실행 가능"
    "paused" -> "일시 중지"
    "pending" -> "대기 중"
    "running" -> "실행 중"
    "expired" -> "만료"
    "cancelled" -> "취소"
    "exhausted" -> "예산 소진"
    "failed" -> "실패"
    else -> state
}

@Composable
internal fun CapturePanel(m: OrbitModel, allowed: Boolean) {
    var description by rememberSaveable(m.captureRoute) { mutableStateOf("") }
    val picker = rememberLauncherForActivityResult(OpenDocument()) { uri ->
        if (uri != null) {
            description = ""
            m.selectCapture(uri)
        }
    }
    val file = m.captureFile
    val enabled = allowed && !m.busy && !m.captureLoading
    LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        item {
            if (!allowed) {
                Text("개인 자료를 추가하려면 웹의 개인 공간에서 자료 저장 권한을 켜세요.")
                if (m.hasCapture) TextButton({ description = ""; m.clearCapture() }) { Text("선택 취소") }
            } else {
                Text("파일, 사진 또는 오디오를 선택하세요. 최대 640 KiB까지 저장할 수 있습니다.")
                TextButton({ picker.launch(arrayOf("*/*")) }, enabled = enabled) { Text("파일 선택") }
                TextButton({ picker.launch(arrayOf("image/*")) }, enabled = enabled) { Text("사진 선택") }
                TextButton({ picker.launch(arrayOf("audio/*")) }, enabled = enabled) { Text("오디오 선택") }
                if (m.captureLoading) Text("파일을 읽는 중입니다.")
                if (file != null) {
                    Heading(file.name)
                    TextButton({ description = ""; m.clearCapture() }, enabled = enabled) { Text("선택 취소") }
                    val tooLong = description.trim().exceedsDescriptionLimit()
                    OutlinedTextField(description, { description = it; m.changedCapture() },
                        isError = tooLong,
                        modifier = Modifier.fillMaxWidth(), enabled = enabled,
                        label = { Text(if (file.requiresDescription) "검색용 설명(필수)" else "검색용 설명(선택)") })
                    if (tooLong) Text("설명을 2,048자 이내로 줄여 주세요.")
                    Button({ m.submitCapture(description) { description = "" } },
                        enabled = enabled && m.connected && !tooLong && (!file.requiresDescription || description.isNotBlank())) {
                        Text("개인 자료에 저장")
                    }
                    if (!m.connected) Text("파일을 저장하려면 서버에 연결하세요.")
                }
            }
            if (m.captureMessage.isNotEmpty()) Text(m.captureMessage, Modifier.semantics {
                liveRegion = LiveRegionMode.Polite
            })
        }
    }
}

@Composable
internal fun AdminPanel(m: OrbitModel) {
    var directory by remember { mutableStateOf<Directory?>(null) }
    var selectedTeam by rememberSaveable { mutableStateOf<String?>(null) }
    var menu by remember { mutableStateOf(false) }
    var change by remember { mutableStateOf<Pair<DirectoryUser, Boolean>?>(null) }
    val load = { m.online("admin", decode = Directory::from) { directory = it } }
    LoadOnline(m, load)
    LaunchedEffect(m.connected) {
        if (!m.connected) { directory = null; change = null; menu = false }
    }
    val data = directory.takeIf { m.connected }
    val team = data?.teams?.firstOrNull { it.name == selectedTeam } ?: data?.teams?.firstOrNull()
    LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        item {
            TextButton(load, enabled = !m.busy && m.connected) { Text("조직 정보 새로고침") }
            if (!m.connected) Text("조직을 관리하려면 서버에 연결하세요.")
            data?.let { Heading(it.organization) }
            if (data != null && team == null) Text("등록된 팀이 없습니다.")
            if (data != null && team != null) {
                Box {
                    OutlinedButton({ menu = true }, enabled = !m.busy) { Text("팀 선택: ${team.name}") }
                    DropdownMenu(menu, { menu = false }) {
                        data.teams.forEach { option ->
                            DropdownMenuItem({ Text(option.name) }, { selectedTeam = option.name; menu = false })
                        }
                    }
                }
                Heading("팀 구성원")
            }
        }
        if (team != null && data != null) items(data.users, key = { it.name }) { user ->
            val member = user.name in team.members
            ListItem(
                headlineContent = { Text(user.name) },
                supportingContent = {
                    Column {
                        Text(if (member) "구성원" else "팀에 속하지 않음")
                        if (user.admin) Text("관리자")
                        if (!user.active) Text("비활성 계정")
                    }
                },
            )
            TextButton({ change = user to !member }, enabled = !m.busy) {
                Text(if (member) "${user.name} 제외" else "${user.name} 추가")
            }
            HorizontalDivider()
        }
    }
    change?.let { (user, include) ->
        if (data != null && team != null) AlertDialog(
            onDismissRequest = { change = null },
            title = { Text(if (include) "팀에 구성원을 추가할까요?" else "팀에서 구성원을 제외할까요?") },
            text = { Text(if (include) "${user.name} 님에게 ${team.name} 팀 접근 권한을 부여합니다."
                else "${user.name} 님의 ${team.name} 팀 접근 권한을 해제합니다.\n연결된 기기가 변경을 확인하면 이 팀의 미전송 초안과 전송 대기 목록이 삭제됩니다. 다시 추가해도 복구할 수 없습니다.") },
            confirmButton = {
                TextButton({
                    change = null
                    directory = null
                    m.online("admin", obj("operation" to "member", "group" to team.name, "target" to user.name,
                        "value" to include, "revision" to data.revision), Directory::from) { directory = it }
                }, enabled = !m.busy) { Text(if (include) "구성원 추가" else "구성원 제외") }
            },
            dismissButton = { TextButton({ change = null }) { Text("취소") } },
        )
    }
}

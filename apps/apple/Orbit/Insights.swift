import SwiftUI

func insightDate(_ date: Date, time: Bool = false) -> String {
    let formatter = DateFormatter()
    formatter.locale = Locale(identifier:"en_US_POSIX")
    formatter.dateFormat = time ? "HH:mm" : "yyyy-MM-dd"
    return formatter.string(from:date)
}

private let labels = [
    "ready":"실행 대기","running":"진행 중","paused":"일시 정지","completed":"완료","exhausted":"예산 소진",
    "expired":"기간 만료","cancelled":"취소됨","pending":"대기","failed":"실패","planner":"계획",
    "researcher":"조사","reviewer":"검토","advisor":"추천","status":"상태","query":"질문","agent":"역할",
    "result":"결과","cost":"사용량","attempts":"시도","model":"모델","steps":"단계","feedback":"의견",
    "recommendations":"추천","habits":"습관","health":"건강","exercise":"운동","spending":"지출",
    "subscriptions":"구독","travel":"여행","zone":"시간대","contacts":"연락처","goals":"목표","plans":"일정 제안",
    "name":"이름","date":"날짜","time":"시간","value":"측정값","unit":"단위","metric":"측정 항목","measured_at":"측정 시각",
    "minutes":"시간(분)","activity":"운동명","currency":"통화","amount":"금액","location":"장소",
    "action":"할 일","relationship":"관계","habit":"습관","habit_log":"습관 실천","expense":"지출",
    "subscription":"구독","trip":"여행","contact":"연락처","goal":"목표","next_date":"다음 결제일",
    "start_date":"시작일","end_date":"종료일","target_date":"목표일","cadence":"결제 주기","phone":"전화번호",
    "email":"이메일","birthday":"생일","synthesis":"종합 분석","Allowed":"허용","Denied":"거부"
]

private func details(_ value: Any) -> String {
    if let dict = value as? Object {
        return dict.keys.sorted().compactMap { key in
            guard let item = dict[key], !(item is NSNull), key != "id" else { return nil }
            return (labels[key] ?? key) + "  " + details(item)
        }.joined(separator:"\n")
    }
    if let items = value as? [Any] { return items.isEmpty ? "없음" : items.map(details).joined(separator:"\n\n") }
    if value is NSNull { return "없음" }
    return String(describing:value)
}

// Keep only the unsent form across evidence updates. Account and permission
// changes still replace the entire panel, including the creation request ID.
struct InsightPanel: View {
    let store: Store
    let page: Page
    @State private var query = ""
    @State private var budget = 16
    @State private var days = 30
    @State private var creationKey = UUID().uuidString
    @State private var feedbackDrafts: [String:String] = [:]

    var body: some View {
        InsightContent(store:store, page:page, query:$query, budget:$budget,
                       days:$days, creationKey:$creationKey, feedbackDrafts:$feedbackDrafts)
            .id(page == .research ? store.evidenceRevision.uuidString : "")
    }
}

private struct InsightContent: View {
    let store: Store
    let page: Page
    @State private var rows: [Object] = []
    @State private var selected: Object = [:]
    @Binding var query: String
    @Binding var budget: Int
    @Binding var days: Int
    @Binding var creationKey: String
    @Binding var feedbackDrafts: [String:String]
    @State private var cancel = false
    @State private var operation = "policy"
    @State private var synthesize = false
    @State private var notice = ""
    @State private var loaded = false
    @State private var day = Date()
    @State private var duration = 30
    @State private var editing: RecordForm?
    @State private var generations: [String:Int] = [:]
    @State private var deletion: Int?
    @State private var summary: Object = [:]
    private let operations = ["map","pre","post","decisions","risks","onboarding","policy","audit"]
    private let titles = ["관계도","회의 준비","회의 정리","결정 기록","위험과 의존 관계","온보딩","접근 정책","감사 기록"]

    private func send(_ op: String, _ fields: Object = [:], apply: @escaping (Object) -> Void) {
        let generation = store.generation
        let action = page == .research ? "autonomy" : page == .personal ? "personal_insights" : "team_insights"
        Task { @MainActor in
            guard store.online, store.generation == generation, page.allowed(store) else { return }
            await store.perform {
                notice = ""
                do {
                    var args = fields
                    args["op"] = op
                    let value = try await store.call(op == "resolve" ? "resolve" : action, op == "resolve" ? fields : args)
                    guard store.online, store.generation == generation, page.allowed(store) else { return }
                    if action == "personal_insights", op == "plan", let account = store.account {
                        store.snapshot = try await store.delta(account)
                        guard store.online, store.generation == generation, page.allowed(store) else { return }
                    }
                    apply(value)
                } catch {
                    if case Problem.restricted = error { rows = []; selected = [:]; summary = [:] }
                    throw error
                }
            }
        }
    }

    var body: some View {
        Form {
            if !notice.isEmpty { Text(notice).foregroundStyle(.secondary) }
            switch page {
            case .research: research
            case .personal: personal
            default: team
            }
        }.formStyle(.grouped)
        .task(id:store.busy) {
            if !loaded && !store.busy && page != .teamReport { loaded = true; reload() }
        }
        .toolbar {
            Button { reload() } label: { Label("목록 갱신",systemImage:"arrow.triangle.2.circlepath") }
        }
        .sheet(item:$editing) { form in
            RecordEditor(form:form,habits:rows.filter { $0["kind"] as? String == "habit" }) { record in
                send("save",["record":record,"include_generation":true,"generation":form.generation,"expected":form.record.isEmpty ? NSNull() as Any : form.record]) { response in
                    let saved = response["record"] as? Object ?? response
                    editing = nil
                    rows.removeAll { $0["id"] as? String == saved["id"] as? String && $0["kind"] as? String == saved["kind"] as? String }
                    if let version = response["generation"] as? Int,
                       let kind = saved["kind"] as? String, let id = saved["id"] as? String {
                        generations["\(kind):\(id)"] = version
                    }
                    rows.append(saved)
                    summary = [:]
                    notice = "개인 기록을 저장했습니다."
                }
            }.disabled(store.busy).safeAreaInset(edge:.top) {
                if !store.message.isEmpty { Text(store.message).padding() }
            }
        }
    }

    private func reload() {
        if page == .teamReport { report(); return }
        send("list") { data in
            deletion = nil
            generations = data["generations"] as? [String:Int] ?? [:]
            rows = data[page == .research ? "goals" : "items"] as? [Object] ?? []
            selected = [:]; summary = [:]
            if rows.isEmpty { notice = "아직 등록한 항목이 없습니다." }
        }
    }

    private func goal(_ op: String, _ args: Object) {
        var request = args
        if op == "create" {
            request["request_id"] = creationKey
        } else if op != "get", let revision = selected["revision"], let spent = selected["spent"], let status = selected["status"] {
            request["expected"] = [revision, spent, status]
        }
        send(op,request) { result in
            selected = result
            rows.removeAll { $0["id"] as? String == result["id"] as? String }
            rows.insert(result,at:0)
            if op == "create" { creationKey = UUID().uuidString; query = "" }
            if let id = result["id"] as? String, op == "cancel" || op == "feedback" {
                feedbackDrafts[id] = nil
            }
        }
    }

    @ViewBuilder private var research: some View {
        let ceiling = min(100, (store.snapshot?["limits"] as? Object)?["budget"] as? Int ?? 24)
        Section("새 조사") {
            Text("설정에 따라 조사 주제와 의견을 AI 모델에 보냅니다.").font(.footnote)
            TextField("조사할 질문",text:$query,axis:.vertical).lineLimit(2...6)
                .onChange(of: query) { creationKey = UUID().uuidString }
            Stepper("예산 \(budget)단위",value:$budget,in:1...ceiling)
                .onChange(of: ceiling, initial: true) { budget = min(budget, ceiling) }
            Stepper("기간 \(days)일",value:$days,in:1...365)
                .onChange(of: days) { creationKey = UUID().uuidString }
                .onChange(of: budget) { creationKey = UUID().uuidString }
            Button("조사 계획 만들기") { goal("create",["query":query,"budget":budget,"horizon_days":days]) }
                .disabled(query.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
        }
        if let id = selected["id"] as? String {
            let status = selected["status"] as? String ?? ""
            let revise = canReviseResearch(selected)
            Section(selected["query"] as? String ?? "조사 내용") {
                LabeledContent("상태",value:labels[status] ?? status)
                LabeledContent("사용량",value:"\(selected["spent"] as? Int ?? 0) / \(selected["budget"] as? Int ?? 0)")
                if let end = selected["deadline"] as? Double { LabeledContent("마감",value:Date(timeIntervalSince1970:end).formatted()) }
                if selected["stale"] as? Bool == true { Text(revise ? "근거가 변경됐습니다. 계획을 다시 세워 주세요." : "근거가 변경되어 이전 결과를 숨겼습니다.") }
                if status == "ready", selected["stale"] as? Bool != true { Button("한 단계 실행") { goal("run",["id":id]) } }
                if ["ready","running"].contains(status) { Button("일시 정지") { goal("pause",["id":id]) } }
                if status == "paused", selected["stale"] as? Bool != true { Button("계속하기") { goal("resume",["id":id]) } }
                if revise {
                    Button("계획 다시 세우기") { goal("replan",["id":id]) }
                    if (store.snapshot?["features"] as? [String] ?? []).contains("feedback") {
                        Text("설정에 따라 이 의견을 AI 모델에 보냅니다.").font(.footnote)
                        let feedback = feedbackDrafts[id] ?? ""
                        TextField("계획에 반영할 의견",text:Binding(
                            get: { feedbackDrafts[id] ?? "" },
                            set: { feedbackDrafts[id] = $0 }
                        ),axis:.vertical)
                        Button("의견 반영하기") { goal("feedback",["id":id,"text":feedback]) }
                            .disabled(feedback.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
                    }
                }
                if status != "cancelled" {
                    Button("조사 취소",role:.destructive) { cancel = true }
                        .confirmationDialog("조사 단계와 결과, 의견, 추천을 모두 삭제할까요?",isPresented:$cancel,titleVisibility:.visible) {
                            Button("조사 취소",role:.destructive) { goal("cancel",["id":id]) }
                        }
                }
            }
            ForEach(["steps","recommendations","feedback"],id: \.self) { key in
                if let values = selected[key] as? [Any], !values.isEmpty {
                    Section(labels[key] ?? key) {
                        ForEach(values.indices,id: \.self) { i in Text(details(values[i])).textSelection(.enabled) }
                    }
                }
            }
        }
        Section("조사 목록") {
            ForEach(rows.indices,id: \.self) { i in
                Button(rows[i]["query"] as? String ?? "조사") { goal("get",["id":rows[i]["id"] as? String ?? ""]) }
            }
        }
    }

    @State private var nextAudit: Int?
    @State private var sourceText: String?
    @State private var sourceIndex: Int?

    private var reportSelection: (String, String, Bool) { (operation, query, synthesize) }

    private func clearReport() {
        rows = []
        notice = ""
        nextAudit = nil
        sourceText = nil
        sourceIndex = nil
    }

    private func report(after: Int? = nil) {
        var args: Object = [:]
        if !["audit","policy"].contains(operation) {
            if !query.isEmpty { args["query"] = query }
            if synthesize { args["synthesize"] = true }
        }
        if let after { args["after"] = after }
        sourceText = nil
        let requested = reportSelection
        send(operation,args) { result in
            guard reportSelection == requested else { return }
            let batch = result["items"] as? [Object] ?? []
            nextAudit = batch.count == 100 ? batch.last?["sequence"] as? Int : nil
            if after == nil { rows = batch } else { rows += batch }
            if batch.isEmpty { notice = "표시할 결과가 없습니다." }
        }
    }

    @ViewBuilder private var team: some View {
        Section(store.team ?? "팀") {
            let available = store.snapshot?["reports"] as? [String] ?? ["policy"]
            Picker("보기",selection:$operation) {
                ForEach(operations.indices.filter { available.contains(operations[$0]) },id: \.self) { i in Text(titles[i]).tag(operations[i]) }
            }.onAppear {
                if !loaded { operation = available.contains("pre") ? "pre" : "policy"; loaded = true }
            }.onChange(of:operation) { _,_ in synthesize = false; clearReport() }
            if !["audit","policy"].contains(operation) {
                TextField("프로젝트 또는 회의 이름",text:$query)
                    .onChange(of:query) { _,_ in clearReport() }
                Toggle("AI로 주요 항목 선정",isOn:$synthesize)
                    .onChange(of:synthesize) { _,_ in clearReport() }
                Text("선택하면 조회할 때 설정된 AI 모델에 팀 자료의 발췌문을 보냅니다.").font(.footnote)
            }
            Button("조회") { report() }.buttonStyle(.borderedProminent)
        }
        ForEach(rows.indices,id: \.self) { i in
            let row = rows[i]
            Section((row["kind"] as? String == "synthesis" ? "종합 분석 · " : "") + (row["title"] as? String ?? "")) {
                let text = row["text"] as? String ?? ""
                Text(operation == "policy" ? (labels[text] ?? text) : text).textSelection(.enabled)
                if let citation = row["citation"] {
                    if sourceIndex == i, let sourceText {
                        Text(sourceText).textSelection(.enabled)
                        Button("출처 접기") { self.sourceText = nil }
                    } else {
                        Button("출처 보기") {
                            let current = reportSelection
                            send("resolve", ["citation": citation]) { result in
                                guard current == reportSelection else { return }
                                sourceIndex = i
                                sourceText = result["text"] as? String
                            }
                        }
                    }
                }
            }
        }
        if operation == "audit", let sequence = nextAudit {
            Button("다음 기록") { report(after:sequence) }
        }
    }

    @State private var planOperations: [String:String] = [:]

    @ViewBuilder private var personal: some View {
        Section("기준일") {
            DatePicker("날짜",selection:$day,displayedComponents:.date)
            if (store.snapshot?["features"] as? [String] ?? []).contains("analyze") {
                Button("하루 요약 보기") { send("summary",["date":insightDate(day)]) { summary = $0 } }
            }
        }
        ForEach(summary.keys.sorted(),id: \.self) { key in
            DisclosureGroup(labels[key] ?? key) { Text(details(summary[key] ?? "")).textSelection(.enabled) }
        }
        #if os(iOS)
        HealthPreview(store:store) { imported, versions in
            func key(_ row: Object) -> String {
                (row["kind"] as? String ?? "") + ":" + (row["id"] as? String ?? "")
            }
            let keys = Set(imported.map(key))
            deletion = nil
            rows.removeAll { keys.contains(key($0)) }
            for id in keys { generations[id] = versions[id] }
            rows += imported
            summary = [:]
        }
        #endif
        Section("개인 기록") {
            Button("새 기록 추가") { editing = RecordForm(record:[:], generation:0) }
            ForEach(rows.indices,id: \.self) { i in
                let row = rows[i]
                let kind = row["kind"] as? String ?? ""
                let id = row["id"] as? String ?? ""
                DisclosureGroup((labels[kind] ?? kind) + " · " + (row["name"] as? String ?? row["date"] as? String ?? row["location"] as? String ?? "")) {
                    Text(details(row.filter { $0.key != "kind" })).textSelection(.enabled)
                    Button("수정") { editing = RecordForm(record:row, generation:generations["\(kind):\(id)"] ?? 0) }
                    if kind == "goal" {
                        DatePicker("제안할 날짜와 시간",selection:$day)
                        Stepper("\(duration)분",value:$duration,in:1...1440)
                        Button("일정 승인 요청") {
                            let key = [id,insightDate(day),insightDate(day,time:true),String(duration)].joined(separator:"|")
                            let operation = planOperations[key] ?? requestID()
                            planOperations[key] = operation
                            send("plan",["operation":operation,"goal_id":id,"date":insightDate(day),"time":insightDate(day,time:true),"minutes":duration]) { plan in
                                planOperations[key] = nil
                                notice = plan["pending"] as? Bool == true
                                    ? "승인 요청에서 일정을 확인하세요. " + (plan["zone"] as? String ?? "")
                                    : "이미 처리한 요청입니다. 다시 제안하려면 일정을 확인해 주세요."
                            }
                        }
                    }
                    Button("기록 삭제",role:.destructive) { deletion = i }
                }
            }
        }.confirmationDialog("이 기록을 삭제할까요?",isPresented:Binding(get:{ deletion != nil },set:{ if !$0 { deletion = nil } }),titleVisibility:.visible,presenting:deletion) { i in
            Button("삭제",role:.destructive) {
                guard rows.indices.contains(i) else { return }
                guard let kind = rows[i]["kind"] as? String, let id = rows[i]["id"] as? String else { return }
                let generation = generations["\(kind):\(id)"] ?? 0
                send("delete",["expected":rows[i],"kind":kind,"id":id,"generation":generation]) { result in
                    if result["restored"] as? Bool == true {
                        notice = "다른 기기에서 복원한 기록을 유지했습니다. 기록을 새로고침해 주세요."
                    } else {
                        rows.remove(at:i); summary = [:]
                    }
                }
            }
        }
    }
}

private struct RecordForm: Identifiable {
    let id = requestID()
    let record: Object
    let generation: Int
}

private struct RecordEditor: View {
    let form: RecordForm
    let habits: [Object]
    let save: (Object) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var kind = "habit"
    @State private var fields: [String:String] = [:]
    private let schema = ["habit":["name"],"habit_log":["habit_id","date"],"health":["date","metric","value","unit"],
                          "exercise":["date","activity","minutes"],"expense":["date","name","amount","currency"],
                          "subscription":["name","amount","currency","cadence","next_date"],
                          "trip":["location","zone","start_date","end_date"],"contact":["name","relationship","email","phone","birthday"],
                          "goal":["name","action","target_date"]]
    private var record: Object? {
        var result: Object = ["kind":kind,"id":form.record["id"] as? String ?? form.id]
        for key in schema[kind] ?? [] {
            let value = fields[key,default:""].trimmingCharacters(in:.whitespacesAndNewlines)
            if value.isEmpty {
                if ["email","phone","birthday","target_date"].contains(key) { continue }
                return nil
            }
            if key == "minutes" {
                guard let n = Int(value), (1...1440).contains(n) else { return nil }
                result[key] = n
            } else if key == "value" {
                guard let n = Double(value), n.isFinite else { return nil }
                result[key] = n
            } else { result[key] = value }
        }
        if kind == "health", let date = result["date"] as? String,
           date == form.record["date"] as? String {
            result["measured_at"] = form.record["measured_at"]
        }
        return result
    }
    var body: some View {
        NavigationStack {
            Form {
                Picker("종류",selection:$kind) {
                    ForEach(schema.keys.sorted(),id: \.self) { Text(labels[$0] ?? $0).tag($0) }
                }.disabled(!form.record.isEmpty)
                ForEach(schema[kind] ?? [],id: \.self) { key in
                    let binding = Binding(get:{ fields[key] ?? "" },set:{ fields[key] = $0 })
                    if key == "habit_id" {
                        Picker("습관",selection:binding) {
                            Text("선택").tag("")
                            ForEach(habits.indices,id: \.self) { i in Text(habits[i]["name"] as? String ?? "").tag(habits[i]["id"] as? String ?? "") }
                        }
                        if habits.isEmpty { Text("먼저 습관을 추가해 주세요.") }
                    } else if key == "cadence" {
                        Picker("결제 주기",selection:binding) {
                            Text("선택").tag(""); Text("매주").tag("weekly"); Text("매월").tag("monthly"); Text("매년").tag("yearly")
                        }
                    } else {
                        let optional = ["email","phone","birthday","target_date"].contains(key)
                        let hint = key.hasSuffix("date") || key == "birthday" ? "YYYY-MM-DD" : key == "zone" ? "Asia/Seoul" : key == "currency" ? "KRW" : ""
                        TextField((labels[key] ?? key) + (optional ? " (선택)" : ""),text:binding,prompt:Text(hint))
                    }
                }
            }.formStyle(.grouped).navigationTitle("개인 기록")
            .toolbar {
                ToolbarItem(placement:.cancellationAction) { Button("취소") { dismiss() } }
                ToolbarItem(placement:.confirmationAction) { Button("저장") { if let record { save(record) } }.disabled(record == nil) }
            }
        }
        #if os(macOS)
        .frame(minWidth:420,minHeight:440)
        #endif
        .onAppear {
            kind = form.record["kind"] as? String ?? "habit"
            fields = form.record.mapValues { String(describing:$0) }
        }
    }
}

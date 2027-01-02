import SwiftUI

struct PairView: View {
    let store: Store
    @State private var address = ""
    @State private var code = ""
    var body: some View {
        ScrollView {
            VStack(alignment:.leading, spacing:20) {
                Image(systemName:"circle.hexagongrid.circle.fill").font(.system(size:54)).foregroundStyle(.indigo)
                Text("Intelligence Orbit").font(.largeTitle.bold())
                Text("개인 일정과 팀 목표를 한곳에서 확인하세요.").foregroundStyle(.secondary)
                VStack(alignment:.leading) {
                    Text("서버 주소").font(.headline)
                    TextField("https://example.com",text:$address)
                        .autocorrectionDisabled()
                        #if os(iOS)
                        .textInputAutocapitalization(.never).keyboardType(.URL)
                        #endif
                }
                VStack(alignment:.leading) {
                    Text("일회용 연결 코드").font(.headline)
                    SecureField("서버에서 발급한 코드",text:$code)
                }
                Button {
                    let value = code
                    code = ""
                    Task { await store.pair(address,value) }
                } label: { Text("기기 연결").frame(maxWidth:.infinity) }
                .buttonStyle(.borderedProminent).disabled(code.isEmpty || address.isEmpty || store.busy)
                if store.busy { ProgressView() }
                if !store.message.isEmpty { Text(store.message) }
            }.textFieldStyle(.roundedBorder).controlSize(.large).padding(28).frame(maxWidth:480)
        }.frame(maxWidth:.infinity)
    }
}

enum Page: String, CaseIterable {
    case agenda = "일정", goals = "목표", pending = "승인 요청", draft = "공유 초안", search = "검색"
    case chat = "대화", graph = "관계 탐색", activity = "활동", admin = "조직 관리", capture = "자료 가져오기"
    case research = "지속 조사", personal = "개인 기록", teamReport = "팀 인사이트"
    var live: Bool { [.research,.personal,.teamReport,.chat,.graph,.activity,.admin,.capture].contains(self) }
    @MainActor func allowed(_ store: Store) -> Bool {
        if self == .personal { return store.team == nil }
        if self == .teamReport { return store.team != nil }
        if self == .admin { return store.team == nil && store.online && store.snapshot?["admin"] as? Bool == true }
        return store.team == nil || ![.agenda,.pending,.capture].contains(self)
    }
    var symbol: String {
        switch self {
        case .research: "text.magnifyingglass"
        case .personal: "book.closed"
        case .teamReport: "person.3.sequence"
        case .chat: "bubble.left.and.bubble.right"
        case .graph: "point.3.connected.trianglepath.dotted"
        case .activity: "waveform.path.ecg"
        case .admin: "person.badge.key"
        case .capture: "square.and.arrow.down"
        case .agenda: "calendar"
        case .goals: "scope"
        case .pending: "checkmark.seal"
        case .draft: "square.and.pencil"
        case .search: "magnifyingglass"
        }
    }
}

struct Workspace: View {
    let store: Store
    @State private var page: Page?
    init(store: Store) {
        self.store = store
        _page = State(initialValue: store.route ?? (store.team == nil ? .agenda : .goals))
    }
    @State private var disconnect = false
    @State private var query = ""
    var body: some View {
        NavigationSplitView {
            List(selection:$page) {
                Section {
                    Menu {
                        Button("개인") { Task { await store.select(nil) } }
                        ForEach(store.teams,id: \.self) { name in
                            Button(name) { Task { await store.select(name) } }
                        }
                    } label: { Label(store.team ?? "개인",systemImage:store.team == nil ? "person" : "person.2") }
                    .disabled(store.busy)
                } header: { Text(store.account?.person ?? "") }
                ForEach(Page.allCases.filter { $0.allowed(store) },id: \.self) { p in
                    NavigationLink(value:p) { Label(p.rawValue,systemImage:p.symbol) }
                }
                Section {
                    Button("연결 해제",role:.destructive) { disconnect = true }.disabled(store.busy)
                }
            }.navigationTitle("Orbit")
            .confirmationDialog("이 기기에서 연결을 해제할까요?",isPresented:$disconnect) {
                Button("연결 해제",role:.destructive) { store.disconnect() }
            } message: { Text("보내지 않은 목표와 초안, 저장된 자료와 이 기기의 연결 정보가 삭제됩니다.") }
        } detail: {
            NavigationStack {
                VStack(spacing:0) {
                    if store.busy { ProgressView().progressViewStyle(.linear) }
                    if !store.message.isEmpty { Text(store.message).font(.callout).padding() }
                    if !store.online && store.snapshot != nil && store.message.isEmpty {
                        Label("오프라인",systemImage:"wifi.slash").font(.callout).padding(6)
                    }
                    if store.queued > 0 { Text("전송 대기 중인 목표 \(store.queued)개").font(.callout) }
                    content
                }
                .navigationTitle((page ?? .goals).rawValue)
                .toolbar {
                    Button { Task { await store.refresh() } } label: { Label("새로고침",systemImage:"arrow.clockwise") }
                        .disabled(store.busy)
                }
            }
        }
        .userActivity("io.intelligence.orbit.route", isActive: store.online && page != nil) { activity in
            activity.isEligibleForHandoff = true
            activity.isEligibleForSearch = false
            activity.isEligibleForPublicIndexing = false
            activity.userInfo = ["page":page?.rawValue ?? ""]
        }
        .onChange(of:page) { _,_ in store.output = "" }
    }

    @ViewBuilder var content: some View {
        if let page, page.live {
            if !store.online {
                ContentUnavailableView("온라인에서 사용할 수 있습니다",systemImage:"wifi.slash")
            } else if !page.allowed(store) {
                ContentUnavailableView("접근 권한이 없습니다",systemImage:"lock")
            } else {
                LivePage(store:store,page:page).id(page)
            }
        } else if page == .draft && store.authorized && store.local != nil {
            DraftView(store:store)
        } else if let data = store.snapshot {
            Group {
                switch page ?? .goals {
                case .agenda where store.team == nil:
                    let rows = data["agenda"] as? [Object] ?? []
                    if rows.isEmpty { ContentUnavailableView("예정된 일정이 없습니다", systemImage:"calendar") }
                    else {
                        List(rows.indices,id: \.self) { i in
                            VStack(alignment:.leading,spacing:5) {
                                Text(rows[i]["title"] as? String ?? "").font(.headline)
                                if let status = rows[i]["status"] as? String {
                                    Text(["completed":"완료","overdue":"기한 지남","agenda":"예정"][status] ?? status).font(.caption).foregroundStyle(.secondary)
                                }
                                Text(Date(timeIntervalSince1970:rows[i]["start"] as? Double ?? 0),format:.dateTime.month().day().weekday().hour().minute()).foregroundStyle(.secondary)
                            }.padding(.vertical,5)
                        }
                    }
                case .search:
                    ScrollView { Text(store.output).textSelection(.enabled).frame(maxWidth:.infinity,alignment:.leading).padding() }
                        .searchable(text:$query,prompt:"현재 공간에서 검색")
                        .onSubmit(of:.search) { Task { await store.execute("search",["query":query]) } }
                case .pending where store.team == nil:
                    if store.online { Decisions(store:store, rows:data["pending"] as? [Object] ?? []) }
                    else { ContentUnavailableView("온라인에서 승인할 수 있습니다",systemImage:"wifi.slash") }
                case .draft where !(data["features"] as? [String] ?? []).contains("goals"), .goals where !(data["features"] as? [String] ?? []).contains("goals"):
                    ContentUnavailableView("목표와 초안을 사용할 권한이 없습니다",systemImage:"lock")
                default: Goals(store:store,rows:data["goals"] as? [Object] ?? [],targets:data["targets"] as? [String] ?? [])
                }
            }.disabled(store.busy)
        } else if store.busy { ProgressView("불러오는 중") }
        else { ContentUnavailableView("연결을 확인해 주세요",systemImage:"wifi.slash") }
    }
}

struct DraftView: View {
    let store: Store
    var body: some View {
        VStack(alignment:.leading,spacing:12) {
            if let draft = store.local, draft.tooLong {
                Text("초안이 전송 한도를 넘었습니다. 현재 \(draft.text.unicodeScalars.count)자입니다. \(Draft.limit)자 이내로 줄여 주세요.")
                    .foregroundStyle(.red)
            } else {
                Text(store.local?.request == nil ? "마지막 동기화 완료" : "전송 대기 중").foregroundStyle(.secondary)
            }
            TextEditor(text:Binding(get:{ store.local?.text ?? "" },set:store.edit)).font(.body)
                .frame(minHeight:90).disabled(store.busy)
            if let remote = store.conflict {
                Text("다른 기기에서 수정한 초안").font(.headline)
                ScrollView { Text(remote.text).textSelection(.enabled) }.frame(maxHeight:160)
                Text("위에서 내용을 합친 뒤 전송하거나 서버 초안을 선택하세요.")
                ViewThatFits {
                    HStack { choices }
                    VStack { choices }
                }.disabled(store.busy)
            } else {
                Button("지금 동기화") { Task { await store.refresh() } }.buttonStyle(.borderedProminent).disabled(store.busy)
            }
        }.padding()
    }
    @ViewBuilder var choices: some View {
        Button("내 초안 전송") { store.resolve(true); Task { await store.refresh() } }
            .disabled(store.local?.tooLong == true)
        Button("내 수정 취소 후 서버 초안 사용",role:.destructive) { store.resolve(false) }
    }
}

struct Decisions: View {
    let store: Store
    let rows: [Object]
    var body: some View {
        if rows.isEmpty { ContentUnavailableView("승인할 요청이 없습니다",systemImage:"checkmark.seal") }
        else {
            List(rows.indices,id: \.self) { i in
                let row = rows[i]
                if let id = row["id"] as? String, let kind = row["kind"] as? String, let expected = row["expected"] as? Object {
                    VStack(alignment:.leading,spacing:10) {
                        Text(row["title"] as? String ?? kind).font(.headline)
                        if let bytes = try? JSONSerialization.data(withJSONObject:expected,options:[.prettyPrinted,.sortedKeys]) {
                            Text(String(decoding:bytes,as:UTF8.self)).font(.callout.monospaced()).textSelection(.enabled)
                        }
                        HStack {
                            ForEach([true,false],id: \.self) { allow in
                                Button(allow ? "승인" : "거절") {
                                    Task { await store.execute("decide",["id":id,"kind":kind,"expected":expected,"approve":allow]) }
                                }.buttonStyle(.bordered).disabled(!store.online)
                            }
                        }
                    }.padding(.vertical,8)
                }
            }
        }
    }
}

struct Proposal: Identifiable {
    let id = UUID()
    var title = ""
    var target: String
    var start = Date()
    var end = Date().addingTimeInterval(3600)
    var json: Object {
        ["name":target,"action":["kind":"event","verb":"create","title":title,
          "start":Int(start.timeIntervalSince1970),"end":Int(end.timeIntervalSince1970)] as Object]
    }
}

struct Goals: View {
    let store: Store
    let rows: [Object]
    let targets: [String]
    @State private var title = ""
    @State private var query = ""
    @State private var events: [Proposal] = []
    var body: some View {
        Form {
            if !store.queue.isEmpty {
                Section("전송 대기 중") {
                    ForEach(store.queue.indices,id: \.self) { index in
                        QueuedGoal(store:store,item:store.queue[index],index:index)
                            .id(store.queue[index]["request_id"] as? String ?? String(index))
                    }
                }
            }
            Section("새 목표") {
                TextField("목표 이름",text:$title)
                TextField("무엇을 도와드릴까요?",text:$query,axis:.vertical).lineLimit(2...8)
            }
            if store.team == nil, let first = targets.first {
                ForEach($events) { $event in
                    Section("일정 제안") {
                        TextField("일정 이름",text:$event.title)
                        Picker("대상",selection:$event.target) {
                            ForEach(targets,id: \.self) { Text($0).tag($0) }
                        }
                        DatePicker("시작",selection:$event.start)
                        DatePicker("종료",selection:$event.end)
                        Button("제안 삭제",role:.destructive) {
                            let removed = event.id
                            events.removeAll { $0.id == removed }
                        }
                    }
                }
                if events.count >= store.eventLimit {
                    Text("현재 실행 한도에서 일정은 최대 \(store.eventLimit)개까지 추가할 수 있습니다.")
                }
                Button("일정 제안 추가") { events.append(Proposal(target:first)) }.disabled(events.count >= store.eventLimit)
            }
            Button(store.online ? "목표 등록" : "목표 전송 예약") {
                var body: Object = ["query":query,"title":title]
                if store.team == nil && !events.isEmpty { body["writes"] = events.map(\.json) }
                Task { await store.execute("submit",body) { title = ""; query = ""; events = [] } }
            }.buttonStyle(.borderedProminent)
                .disabled(events.count > store.eventLimit || title.isEmpty || query.isEmpty || events.contains { $0.title.isEmpty || $0.start >= $0.end || !targets.contains($0.target) })
            if !store.output.isEmpty { Section("실행 결과") { Text(store.output).textSelection(.enabled) } }
            Section("등록한 목표") {
                ForEach(rows.indices,id: \.self) { i in
                    let row = rows[i]
                    if let id = row["id"] as? String {
                        VStack(alignment:.leading,spacing:6) {
                            Text(row["title"] as? String ?? "").font(.headline)
                            let state = row["state"] as? String ?? ""
                            Text(["queued":"대기 중","running":"실행 중","completed":"완료","done":"완료","failed":"실패","pending":"승인 대기 중"][state] ?? state).foregroundStyle(.secondary)
                            HStack {
                                if state == "pending" {
                                    Button("실행") { Task { await store.execute("run",["id":id]) } }
                                }
                                if row["has_result"] as? Bool == true {
                                    Button("결과 보기") { Task { await store.execute("result",["id":id]) } }
                                }
                            }.buttonStyle(.bordered).disabled(!store.online)
                        }
                    }
                }
            }
        }.formStyle(.grouped)
    }
}

private struct QueuedGoal: View {
    let store: Store
    let item: Object
    let index: Int
    @State private var confirming = false

    var body: some View {
        VStack(alignment:.leading,spacing:6) {
            Text(item["title"] as? String ?? "제목 없는 목표").font(.headline)
            if let query = item["query"] as? String { Text(query).lineLimit(3) }
            if let writes = item["writes"] as? [Object] {
                Text("일정 제안 \(writes.count)개").foregroundStyle(.secondary)
            }
            Button("재전송 중단",role:.destructive) { confirming = true }
                .buttonStyle(.bordered)
                .confirmationDialog("이 목표의 재전송을 중단할까요?",isPresented:$confirming,titleVisibility:.visible) {
                    Button("재전송 중단",role:.destructive) { store.stopRetrying(item,at:index) }
                    Button("취소",role:.cancel) {}
                } message: {
                    Text("이 기기의 대기 목록에서 삭제합니다. 서버에 이미 등록된 목표와 일정 제안은 그대로 남습니다.")
                }
        }
    }
}

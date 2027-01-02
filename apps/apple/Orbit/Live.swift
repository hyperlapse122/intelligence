import SwiftUI
import PhotosUI
import UniformTypeIdentifiers

// Keep the unsent question within the current account and grant scope.
// A new evidence revision still discards results and graph filters.
struct LivePage: View {
    let store: Store
    let page: Page
    let evidence: String
    @State private var question = ""

    var body: some View {
        LiveResults(store:store,page:page,question:$question).id(evidence)
    }
}

private struct LiveResults: View {
    let store: Store
    let page: Page
    @Binding var question: String
    @State private var data: Object = [:]
    @State private var input = ""
    @State private var nodes: [String] = []
    @State private var offset = 0
    @State private var loaded = false
    @State private var change: Membership?
    @State private var messages: [Object] = []

    var body: some View {
        Group {
            switch page {
            case .research, .personal, .teamReport: InsightPanel(store:store,page:page)
            case .chat: chat
            case .graph: graph
            case .activity: activity
            case .admin: admin
            case .capture: ImportView(store:store)
            default: EmptyView()
            }
        }
        .disabled(store.busy)
        .task(id:store.busy) {
            guard !loaded, !store.busy else { return }
            loaded = true
            refresh()
        }
        .toolbar {
            if ![.capture,.research,.personal,.teamReport].contains(page) {
                Button { refresh() } label: { Label("내용 다시 불러오기",systemImage:"arrow.triangle.2.circlepath") }
                    .disabled(store.busy)
            }
        }
    }

    private func refresh() {
        switch page {
        case .chat: request("chat_history") { messages = $0["items"] as? [Object] ?? [] }
        case .graph: browse(nodes,offset)
        case .activity: request("activity") { data = $0 }
        case .admin: request("admin") { data = $0 }
        default: break
        }
    }

    private func request(_ action: String, _ args: Object = [:], apply: @escaping (Object) -> Void) {
        let scope = store.generation
        Task { @MainActor in
            guard store.generation == scope, store.online, page.allowed(store) else { return }
            await store.perform {
                do {
                    let response = try await store.call(action,args)
                    guard store.generation == scope, store.online, page.allowed(store) else { return }
                    apply(response)
                } catch {
                    if case Problem.restricted = error { data = [:]; messages = [] }
                    throw error
                }
            }
        }
    }

    private var chat: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment:.leading,spacing:22) {
                    if messages.isEmpty && !store.busy {
                        ContentUnavailableView("첫 질문을 남겨 보세요",systemImage:"bubble.left.and.bubble.right")
                    }
                    ForEach(messages.indices,id: \.self) { i in
                        let row = messages[i]
                        VStack(alignment:.leading,spacing:12) {
                            Text(row["query"] as? String ?? "").font(.headline)
                                .padding(12).background(.indigo.opacity(0.1),in:RoundedRectangle(cornerRadius:14))
                                .frame(maxWidth:.infinity,alignment:.trailing)
                            Text(row["text"] as? String ?? "").textSelection(.enabled)
                            if let sources = row["sources"] as? [Object], !sources.isEmpty {
                                DisclosureGroup("참고 자료 \(sources.count)개") {
                                    ForEach(sources.indices,id: \.self) { j in
                                        let source = sources[j]
                                        VStack(alignment:.leading,spacing:4) {
                                            Text(source["title"] as? String ?? "").bold()
                                            Text(source["source"] as? String ?? "").foregroundStyle(.secondary)
                                            Text(source["text"] as? String ?? "").textSelection(.enabled)
                                        }.font(.callout).frame(maxWidth:.infinity,alignment:.leading).padding(.vertical,6)
                                    }
                                }
                            }
                        }.id(i)
                    }
                    Color.clear.frame(height:1).id("end")
                }.padding().frame(maxWidth:760)
            }.onChange(of:messages.count) { _,_ in proxy.scrollTo("end",anchor:.bottom) }
        }
        .safeAreaInset(edge:.bottom) {
            HStack(alignment:.bottom) {
                TextField("현재 공간에 질문하기",text:$question,axis:.vertical).lineLimit(1...6).textFieldStyle(.roundedBorder)
                Button {
                    let query = question
                    request("chat",["query":query]) { response in
                        var item = response
                        item["query"] = query
                        messages.append(item)
                        if question == query { question = "" }
                    }
                } label: { Label("보내기",systemImage:"arrow.up.circle.fill").labelStyle(.iconOnly).font(.title2).frame(minWidth:40,minHeight:40) }
                .disabled(question.trimmingCharacters(in:.whitespacesAndNewlines).isEmpty)
            }.padding().background(.bar)
        }
    }

    private func browse(_ path: [String], _ start: Int) {
        var args: Object = ["offset":start]
        if start > 0, let generation = data["generation"] as? String { args["generation"] = generation }
        if let last = path.last { args["node"] = last }
        if !input.isEmpty { args["filter"] = input }
        request("neighborhood",args) { response in
            data = response
            nodes = path
            offset = start
        }
    }

    private var graph: some View {
        let names = data["names"] as? [String] ?? []
        let edges = data["edges"] as? [Object] ?? []
        let count = data["links"] as? Int ?? 0
        let current = data["node"] as? String ?? nodes.last
        return List {
            if !nodes.isEmpty {
                Button("이전 항목으로") { browse(Array(nodes.dropLast()),0) }
            }
            if !names.isEmpty {
                Section("항목") {
                    ForEach(names,id: \.self) { name in
                        Button(name) { browse(nodes + [name],0) }.disabled(current == name)
                    }
                }
            }
            Section("\(current ?? "전체") · 관계 \(count)개") {
                ForEach(edges.indices,id: \.self) { i in
                    let edge = edges[i]
                    let from = edge["subject"] as? String ?? ""
                    let to = edge["object"] as? String ?? ""
                    VStack(alignment:.leading,spacing:6) {
                        Button(from) { browse(nodes + [from],0) }.disabled(from == current)
                        Label(edge["predicate"] as? String ?? "",systemImage:"arrow.down").font(.callout).foregroundStyle(.secondary)
                        Button(to) { browse(nodes + [to],0) }.disabled(to == current)
                    }.buttonStyle(.borderless).padding(.vertical,5)
                }
            }
            HStack {
                Button("처음") { browse(nodes,0) }.disabled(offset == 0)
                Spacer()
                Button("다음 관계") { browse(nodes,offset + edges.count) }
                    .disabled(edges.isEmpty || offset + edges.count >= count)
            }.buttonStyle(.borderless)
        }.searchable(text:$input,prompt:"항목 찾기")
            .onSubmit(of:.search) { browse([],0) }
            .onChange(of:input) { _, value in if value.isEmpty { browse([],0) } }
    }

    private var activity: some View {
        let goals = data["goals"] as? [String:[Any]] ?? [:]
        return Form {
            Section("현재 공간") {
                LabeledContent("승인 대기",value:(data["approvals"] as? Int).map { "\($0)건" } ?? "해당 없음")
                if data["pending_incomplete"] as? Bool == true { Text("일부 출처를 확인할 수 없어 확인된 승인 요청만 표시합니다.") }
                LabeledContent("알림",value:data["notify"] as? Bool == true ? "켜짐" : "꺼짐")
            }
            Section("목표별 활동") {
                if goals.isEmpty { Text("아직 활동이 없습니다.").foregroundStyle(.secondary) }
                ForEach(goals.keys.sorted(),id: \.self) { id in
                    let row = goals[id] ?? []
                    let title = (store.snapshot?["goals"] as? [Object])?.first { $0["id"] as? String == id }?["title"] as? String
                    VStack(alignment:.leading,spacing:4) {
                        Text(title ?? id).font(.headline)
                        if row.count >= 2 {
                            let state = row[0] as? String ?? ""
                            let label = ["queued":"대기 중","running":"실행 중","completed":"완료","done":"완료","failed":"실패","pending":"실행 대기 중","expired":"기간 만료","cancelled":"취소됨","exhausted":"예산 소진"][state] ?? state
                            Text("\(label) · 사용량 \(String(describing:row[1]))").foregroundStyle(.secondary)
                        }
                    }
                }
            }
        }.formStyle(.grouped)
    }

    private var admin: some View {
        let users = data["users"] as? [String:Object] ?? [:]
        let teams = data["teams"] as? [String:Object] ?? [:]
        return Form {
            Section(data["organization"] as? String ?? "조직") {
                ForEach(users.keys.sorted(),id: \.self) { name in
                    LabeledContent(name,value:users[name]?["active"] as? Bool != true ? "비활성" : users[name]?["admin"] as? Bool == true ? "관리자" : "구성원")
                }
            }
            ForEach(teams.keys.sorted(),id: \.self) { group in
                let members = teams[group]?["members"] as? [String] ?? []
                Section(group) {
                    ForEach(users.keys.sorted(),id: \.self) { name in
                        let member = members.contains(name)
                        Button {
                            change = Membership(group:group,name:name,add:!member)
                        } label: {
                            Label(name,systemImage:member ? "checkmark.circle.fill" : "circle")
                        }.disabled(!member && users[name]?["active"] as? Bool != true)
                        .accessibilityValue(member ? "팀 구성원" : "팀에 속하지 않음")
                    }
                }
            }
        }.formStyle(.grouped)
        .confirmationDialog("팀 구성원을 변경할까요?",isPresented:Binding(get:{ change != nil },set:{ if !$0 { change = nil } }),titleVisibility:.visible,presenting:change) { item in
            Button(item.add ? "팀에 추가" : "팀에서 제외",role:item.add ? nil : .destructive) {
                guard let revision = data["revision"] else { return }
                request("admin",["operation":"member","group":item.group,"target":item.name,"value":item.add,"revision":revision]) { _ in
                    data = [:]
                    loaded = false
                }
            }
            Button("취소",role:.cancel) {}
        } message: { item in
            let warning = item.add ? "" : "\n연결된 기기가 변경을 확인하면 이 팀의 미전송 초안과 전송 대기 목록이 삭제됩니다. 다시 추가해도 복구할 수 없습니다."
            Text("팀 \(item.group) · 사용자 \(item.name)\(warning)")
        }
    }
}

private struct Membership {
    let group, name: String
    let add: Bool
}

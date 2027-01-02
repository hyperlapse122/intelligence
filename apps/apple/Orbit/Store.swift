import SwiftUI
import CryptoKit
import Network

@MainActor @Observable final class Store {
    static let shared = Store()
    var account: Session?
    var team: String?
    var teams: [String] = []
    var snapshot: Object?
    var local: Draft?
    var conflict: Draft?
    var busy = false
    var message = ""
    var searchValidation: Double?
    var manualAnswer = false
    var resultQuery: String?
    var output = "" { didSet { resultQuery = nil; searchValidation = nil; manualAnswer = false } }
    var pushToken = ""
    var registered = ""
    var queue: [Object] = []
    var queued: Int { queue.count }
    var route: Page?
    var requested: Page?
    var needsRefresh = false
    var generation = UUID()
    var evidenceRevision = UUID()
    var authorized = false
    var online = false
    var scope: Any { if let team { return team }; return NSNull() }

    private let connectivity = NWPathMonitor()
    init() {
        connectivity.pathUpdateHandler = { [weak self] path in
            guard path.status != .satisfied else { return }
            Task { @MainActor in
                self?.online = false
                self?.expire()
            }
        }
        connectivity.start(queue:DispatchQueue(label:"OrbitConnectivity"))
        do { account = try Session.load(); restore() }
        catch { message = "키체인을 열 수 없습니다. 기기 잠금을 해제한 뒤 앱을 다시 열어 주세요." }
    }

    func disconnect() {
        reset()
        account = nil
        online = false; queue = []; route = nil; requested = nil
        teams = []
        registered = ""
        team = nil
        do { try Session.erase(); message = "이 기기에서 연결을 해제했습니다." }
        catch { message = "키체인에서 연결 정보를 지우지 못했습니다. 다시 시도해 주세요." }
    }

    func reset() {
        if let account { try? FileManager.default.removeItem(at:account.folder) }
        snapshot = nil
        output = ""
        local = nil
        conflict = nil
        authorized = false
        generation = UUID()
    }

    func pair(_ address: String, _ code: String) async {
        await perform {
            let url = try Session.endpoint(address)
            let result = try await Transport.post(url, ["action":"pair","code":code,"name":"Intelligence Orbit"])
            guard let person = result["person"] as? String, let device = result["device"] as? String,
                  let token = result["token"] as? String, !token.isEmpty else { throw Problem.invalid }
            let s = Session(endpoint:url, person:person, device:device, token:token,
                            key:SymmetricKey(size:.bits256).withUnsafeBytes { Data($0) })
            try s.save()
            account = s
            generation = UUID()
            try await sync()
        }
    }

    func call(_ action: String, _ values: Object = [:]) async throws -> Object {
        guard let s = account else { throw Problem.denied }
        var body = values
        body["action"] = action
        if action != "push" { body["team"] = scope }
        let result = try await Transport.post(s.endpoint, body, token:s.token)
        guard account?.key == s.key else { throw CancellationError() }
        return result
    }

    func perform(_ work: () async throws -> Void) async {
        guard !busy else { return }
        busy = true
        message = ""
        defer {
            busy = false
            if needsRefresh {
                needsRefresh = false
                Task { await refresh() }
            }
        }
        do { try await work() }
        catch Problem.denied {
            if account != nil, team != nil {
                account?.purge(team)
                lockCache()
                teams = []
                team = nil
                local = nil
                conflict = nil
                snapshot = nil
                output = ""
                authorized = false
                generation = UUID()
                needsRefresh = true
                return
            }
            let paired = account != nil
            disconnect()
            message = paired ? "접근 권한이 없습니다. 다시 연결해 주세요." : "연결 코드를 확인해 주세요."
        } catch Problem.restricted {
            output = ""
            message = "이 기능을 사용할 권한이 없습니다. 새로고침해 주세요."
        } catch Problem.conflict {
            message = "서버에서 내용이 바뀌었습니다. 새로고침해 주세요."
        } catch is URLError {
            online = false
            expire()
            snapshot?["pending"] = nil
            message = "오프라인입니다. 초안과 목표는 다시 연결하면 전송됩니다."
        } catch Problem.storage { message = "키체인에 연결 정보를 저장하지 못했습니다." }
        catch { message = "요청을 완료하지 못했습니다. 서버 주소와 연결 상태를 확인해 주세요." }
    }

    func select(_ next: String?) async {
        guard !busy, next != team else { return }
        team = next
        online = false; queue = []; route = nil; requested = nil
        generation = UUID()
        local = nil
        snapshot = nil
        conflict = nil
        output = ""
        authorized = false
        restore()
        await refresh()
    }

    func refresh() async {
        guard account != nil else { return }
        if busy { needsRefresh = true; return }
        await perform { try await sync() }
    }

    func sync() async throws {
        guard let s = account else { return }
        let data = try await delta(s)
        guard data["person"] as? String == s.person, let membership = data["teams"] as? [String],
              team.map(membership.contains) ?? true else { throw Problem.denied }
        let revision = data["revision"] as? String ?? ""
        let text = data["draft"] as? String ?? ""
        for removed in Set(teams).subtracting(membership) { try? FileManager.default.removeItem(at:s.location(removed)) }
        teams = membership
        snapshot = data
        if let requested {
            route = requested
            self.requested = nil
            generation = UUID()
        }
        authorized = true
        let server = Draft(revision: revision, text:text)
        let saved = try s.read(team)
        let permissions = data["features"] as? [String] ?? []
        if !permissions.contains("goals") || !(data["revision"] is String && data["draft"] is String) {
            local = nil
            conflict = nil
            authorized = false
        } else if let item = local ?? saved, item.request != nil, item.text != text {
            local = item
            if item.conflicts(server) && (item.base == nil || conflict != nil) { conflict = server }
            else { conflict = nil; try await sendDraft(item) }
        } else {
            local = server
            conflict = nil
            try s.write(server, team)
        }
        if try await flush(s) {
            snapshot = try await delta(s)
            teams = snapshot?["teams"] as? [String] ?? []
        }
        do { try await corpus(s) }
        catch Problem.conflict { try await corpus(s) }
        if Offline.needsPushRegistration(snapshot,team:team,token:pushToken,registered:registered) {
            #if os(iOS)
            let platform = "ios"
            #else
            let platform = "macos"
            #endif
            let token = pushToken
            do {
                let response = try await call("push", ["platform":platform,"token":token])
                guard response["ok"] as? Bool == true else { throw Problem.invalid }
                registered = token
            } catch Problem.denied { throw Problem.denied }
              catch is CancellationError { throw CancellationError() }
              catch {
                // Registration is optional. A failed attempt must not erase
                // a completed sync or the answer to a manual run.
                try Task.checkCancellation()
                if message.isEmpty { message = "알림 등록은 다음 개인 동기화 때 다시 시도합니다." }
            }
        }
    }

    func edit(_ text: String) {
        expire()
        guard authorized, let s = account, var d = local else { return }
        d.edit(text)
        local = d
        do { try s.write(d,team) }
        catch { message = "초안을 저장하지 못했습니다. 앱을 닫기 전에 내용을 복사해 주세요." }
    }

    func resolve(_ mine: Bool) {
        guard let remote = conflict, let s = account, let current = local else { return }
        let chosen = mine ? Draft(revision:remote.revision,text:current.text,request:requestID(),base:remote.text) : remote
        do { try s.write(chosen,team); local = chosen; conflict = nil }
        catch { message = "초안을 저장하지 못했습니다." }
    }

    func sendDraft(_ d: Draft) async throws {
        guard !d.tooLong, let request = d.request else { return }
        do {
            let response = try await call("save_draft", d.payload)
            if local?.request == request { try local?.accept(response) }
            if let local { try account?.write(local,team) }
        } catch Problem.conflict {
            guard let s = account else { throw Problem.denied }
            let data = try await delta(s)
            snapshot = data
            guard (data["features"] as? [String] ?? []).contains("goals") else { return }
            guard data["person"] as? String == account?.person,
                  let memberships = data["teams"] as? [String], team.map(memberships.contains) ?? true,
                  let revision = data["revision"] as? String, let text = data["draft"] as? String else { throw Problem.denied }
            conflict = Draft(revision:revision,text:text)
        }
    }

    func execute(_ action: String, _ args: Object, replacing: String? = nil, done: (() -> Void)? = nil) async {
        expire()
        if action == "submit" {
            await perform {
                guard authorized, Offline.canEnqueue(args,eventLimit:eventLimit,groups:snapshot?["target_groups"] as? [String:String] ?? [:]),
                      args["writes"] == nil || team == nil else { throw Problem.invalid }
                if lifetime == 0 && !online { throw Problem.offline }
                try enqueue(args,replacing:replacing)
                done?()
                if online { try await sync() }
            }
            return
        }
        if action == "search", let data = snapshot, Offline.readable(data), let query = args["query"] as? String {
            let cache = (try? account?.loadJSON(team,"corpus")) ?? [:]
            let result = Offline.searchPreview(cache, query, lifetime: lifetime)
            output = result.text
            resultQuery = query
            // Setting output clears the previous lease.
            searchValidation = result.expires
        }
        guard online, action != "decide" || team == nil else { return }
        await perform {
            let result = try await call(action,args)
            switch action {
            case "search":
                output = result["text"] as? String ?? ""
                resultQuery = args["query"] as? String
            case "run", "result":
                let answer = goalAnswer(result)
                if let answer, authorized {
                    output = answer
                    manualAnswer = action == "run"
                } else if action == "result" {
                    output = "아직 결과가 없습니다."
                }
                if action == "run" {
                    var publication = snapshot
                    publication?["evidence_revision"] = result["evidence_revision"]
                    try await sync()
                    if let answer, authorized, let current = snapshot,
                       Offline.keepsLiveAnswer(publication, current) {
                        output = answer
                        manualAnswer = true
                    }
                }
            default:
                done?()
                try await sync()
            }
        }
    }
}

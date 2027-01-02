import Foundation

extension Store {
    func lockCache() {
        snapshot = nil
        output = ""
        local = nil
        conflict = nil
        authorized = false
        online = false
        queue = []
        generation = UUID()
    }

    var eventLimit: Int { Offline.events(snapshot ?? [:]) }
    var lifetime: Int { Offline.seconds(snapshot ?? [:]) }
    var deadline: Double? {
        guard let start = snapshot?["validated"] as? Double, lifetime > 0 else { return nil }
        return start + Double(lifetime)
    }
    func expire() {
        if let checked = searchValidation, checked <= Date().timeIntervalSince1970 { output = "" }
        if let snapshot, !(online && lifetime == 0), !Offline.valid(snapshot) {
            lockCache()
            teams = account?.cachedTeams() ?? []
            message = "오프라인 사용 시간이 지났습니다. 다시 연결해 주세요."
        }
    }

    func restore() {
        guard let s = account else { return }
        defer {
            if snapshot == nil && teams.isEmpty { teams = s.cachedTeams() }
        }
        do {
            let data = try s.loadJSON(team,"state")
            guard Offline.valid(data), data["person"] as? String == s.person,
                  let members = data["teams"] as? [String], team.map(members.contains) ?? true else { return }
            snapshot = Offline.display(data)
            if team == nil || teams.isEmpty { teams = members }
            authorized = (data["features"] as? [String] ?? []).contains("goals")
            if authorized {
                local = try s.read(team)
                queue = try s.queuedGoals(team)
            }
        } catch { lockCache() }
    }

    func delta(_ s: Session) async throws -> Object {
        let old = try s.loadJSON(team,"state")
        let payload = try await call("delta",["cursor":old["cursor"] as? String ?? ""])
        guard payload["person"] as? String == s.person, let members = payload["teams"] as? [String],
              team.map(members.contains) ?? true else { throw Problem.denied }
        try s.removeMissing(members)
        let permissions = payload["features"] as? [String] ?? []
        if !permissions.contains("goals") {
            local = nil
            conflict = nil
            queue = []
            authorized = false
            try? FileManager.default.removeItem(at:s.location(team))
            try? FileManager.default.removeItem(at:s.file(team,"queue"))
        }
        let keepAnswer = manualAnswer && Offline.keepsLiveAnswer(snapshot, payload)
        if manualAnswer && !keepAnswer { output = "" }
        let revision = payload["evidence_revision"] as? String ?? ""
        let stalePartial = payload["agenda_incomplete"] as? Bool == true &&
            (old["agenda_incomplete"] as? Bool != true || revision.isEmpty || revision != old["evidence_revision"] as? String)
        if stalePartial || !Offline.readable(payload) || !Set(old["features"] as? [String] ?? []).isSubset(of: Set(permissions)) {
            if !keepAnswer { output = "" }
            try? FileManager.default.removeItem(at:s.file(team,"corpus"))
        }
        if snapshot?["evidence_revision"] as? String != payload["evidence_revision"] as? String {
            output = ""
            evidenceRevision = UUID()
        }
        var state = try Offline.merge(old,payload)
        if !permissions.contains("goals"), let rows = state["rows"] as? [String:Object] {
            state["rows"] = rows.filter { $0.value["collection"] as? String != "goals" }
        }
        if Offline.seconds(state) == 0 {
            try s.clearCorpus(team)
            try? FileManager.default.removeItem(at:s.file(team,"state"))
            if !keepAnswer { output = "" }
        } else {
            try s.saveJSON(state,team,"state")
        }
        var view = Offline.display(state)
        view["draft"] = payload["draft"]
        view["pending"] = payload["pending"]
        view["pending_incomplete"] = payload["pending_incomplete"]
        online = true
        return view
    }

    func corpus(_ s: Session) async throws {
        guard let snapshot, lifetime > 0, let limits = snapshot["limits"] as? Object, Offline.readable(snapshot) else { return }
        do {
            try await s.refreshCorpus(team, limits:limits, invalidate: { output = ""; evidenceRevision = UUID() }) { cursor in
                try await call("corpus_delta",["cursor":cursor])
            }
        } catch Problem.restricted {
            // A corpus denial does not revoke the draft and submission queue.
            evidenceRevision = UUID()
            output = ""
        }
    }

    func enqueue(_ args: Object, replacing: String? = nil) throws {
        guard let s = account, let snapshot, authorized,
              lifetime == 0 ? online : Offline.valid(snapshot),
              args["writes"] == nil || team == nil else { throw Problem.invalid }
        var items = try s.loadJSON(team,"queue")["items"] as? [Object] ?? []
        var item = args
        item["request_id"] = requestID()
        item["team"] = scope
        try Offline.stageGoal(item,in:&items,replacing:replacing)
        try s.saveJSON(["items":items],team,"queue")
        queue = items
    }

    func stopRetrying(_ item: Object, at index: Int) {
        expire()
        guard !busy, authorized, let s = account else { return }
        do {
            queue = try s.removeGoal(team,at:index,matching:item)
            message = "이 기기에서 재전송을 중단했습니다."
        } catch { message = "대기 목록이 바뀌었습니다. 새로고침한 뒤 다시 시도해 주세요." }
    }

    func flush(_ s: Session) async throws -> Bool {
        guard authorized else { return false }
        queue = try s.queuedGoals(team)
        defer { if let current = try? s.queuedGoals(team) { queue = current } }
        let changed = try await s.deliverGoals(team) { item in
            try await call("submit",item)
        }
        if try !s.queuedGoals(team).isEmpty {
            // An unrelated queued submission cannot invalidate a manual answer.
            message = "전송을 확인하지 못한 목표가 있습니다. 목표에서 재전송을 중단할 수 있습니다."
        }
        return changed
    }
}

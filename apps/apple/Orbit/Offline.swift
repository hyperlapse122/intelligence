import Foundation
import CoreFoundation
import CryptoKit

extension Session {
    func file(_ team: String?, _ kind: String) -> URL {
        location(team).appendingPathExtension(kind)
    }
    func loadJSON(_ team: String?, _ kind: String) throws -> Object {
        try loadReplica(file(team,kind))
    }
    private func loadReplica(_ url: URL) throws -> Object {
        guard FileManager.default.fileExists(atPath:url.path) else { return [:] }
        let box = try AES.GCM.SealedBox(combined:Data(contentsOf:url))
        let data = try AES.GCM.open(box,using:SymmetricKey(data:key),authenticating:Data(url.lastPathComponent.utf8))
        guard let value = try JSONSerialization.jsonObject(with:data) as? Object else { throw Problem.invalid }
        return value
    }
    func saveJSON(_ value: Object, _ team: String?, _ kind: String) throws {
        let url = file(team,kind)
        try FileManager.default.createDirectory(at:folder,withIntermediateDirectories:true)
        let box = try AES.GCM.seal(JSONSerialization.data(withJSONObject:value),using:SymmetricKey(data:key),authenticating:Data(url.lastPathComponent.utf8))
        guard let bytes = box.combined else { throw Problem.storage }
        try bytes.write(to:url,options:.atomic)
    }
    func clearCorpus(_ team: String?) throws {
        let url = file(team,"corpus")
        if FileManager.default.fileExists(atPath:url.path) { try FileManager.default.removeItem(at:url) }
    }

    @MainActor
    func refreshCorpus(_ team: String?, limits: Object, invalidate: () -> Void,
                       fetch: (String) async throws -> Object) async throws {
        let old = try loadJSON(team,"corpus")
        let payload: Object
        do { payload = try await fetch(old["cursor"] as? String ?? "") }
        catch Problem.restricted {
            invalidate()
            try clearCorpus(team)
            throw Problem.restricted
        }
        guard let reset = payload["reset"] as? Bool, let cursor = payload["cursor"] as? String,
              let deleted = payload["deleted"] as? [String], let updates = payload["upserts"] as? [Object] else { throw Problem.invalid }
        var docs: [String:Object] = reset ? [:] : old["byID"] as? [String:Object] ?? [:]
        // A pure addition cannot revoke evidence for an existing answer.
        var invalidatesAnswer = reset || !deleted.isEmpty
        for id in deleted { docs[id] = nil }
        for doc in updates {
            guard let id = doc["id"] as? String, !id.isEmpty, doc["vector"] is [Double],
                  doc["source"] is String, doc["title"] is String, doc["text"] is String else { throw Problem.invalid }
            if docs[id] != nil { invalidatesAnswer = true }
            docs[id] = doc
        }
        if invalidatesAnswer { invalidate() }
        try saveJSON(["cursor":cursor,"byID":docs,"limits":limits,"partial":payload["partial"] as? Bool ?? false,
                      "validated":Date().timeIntervalSince1970],team,"corpus")
    }

    func purge(_ team: String?) {
        for url in [location(team),file(team,"state"),file(team,"corpus"),file(team,"queue")] {
            try? FileManager.default.removeItem(at:url)
        }
    }
    func cachedTeams(now: Double = Date().timeIntervalSince1970) -> [String] {
        // A team may have a longer offline lease than the personal scope.
        // Recover only names authenticated by their own unexpired replica.
        let files = (try? FileManager.default.contentsOfDirectory(at:folder,includingPropertiesForKeys:nil)) ?? []
        let personal = file(nil,"state").lastPathComponent
        var names: [String] = []
        for url in files where url.pathExtension == "state" && url.lastPathComponent != personal {
            guard let data = try? loadReplica(url), Offline.valid(data,now:now),
                  data["person"] as? String == person,
                  let members = data["teams"] as? [String],
                  let name = members.first(where: { file($0,"state").lastPathComponent == url.lastPathComponent })
            else { continue }
            names.append(name)
        }
        return names.sorted()
    }

    func removeMissing(_ teams: [String]) throws {
        let allowed = Set(([nil] + teams.map(Optional.some)).map { location($0).lastPathComponent })
        guard FileManager.default.fileExists(atPath:folder.path) else { return }
        for url in try FileManager.default.contentsOfDirectory(at:folder,includingPropertiesForKeys:nil)
            where !allowed.contains(url.deletingPathExtension().lastPathComponent) {
            try FileManager.default.removeItem(at:url)
        }
    }
}

enum Offline {
    static func needsPushRegistration(_ data: Object?, team: String?, token: String, registered: String) -> Bool {
        team == nil && !token.isEmpty && registered != token &&
            (data?["features"] as? [String] ?? []).contains("notify")
    }

    static func seconds(_ data: Object) -> Int {
        max(0,min(86400,(data["limits"] as? Object)?["offline_seconds"] as? Int ?? 0))
    }
    static func validGoalText(_ value: String, limit: Int, multiline: Bool = false) -> Bool {
        !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty &&
        value.unicodeScalars.count <= limit && value.unicodeScalars.allSatisfy {
            ($0.value >= 32 && !(127...159).contains($0.value)) ||
            (multiline && ($0.value == 9 || $0.value == 10))
        }
    }

    static func validGoalQuery(_ query: String) -> Bool {
        guard validGoalText(query,limit:4096,multiline:true) else { return false }
        guard let colon = query.firstIndex(of:":") else { return true }
        let prefix = query[..<colon].trimmingCharacters(in:.whitespacesAndNewlines).lowercased()
        let commands = ["조사","연구","검토","계획","research","review","plan"]
        return !commands.contains(prefix) || !query[query.index(after:colon)...].trimmingCharacters(in:.whitespacesAndNewlines).isEmpty
    }

    static func canEnqueue(_ item: Object, eventLimit: Int, groups: [String:String] = [:]) -> Bool {
        guard let title = item["title"] as? String, validGoalText(title,limit:120),
              let query = item["query"] as? String, validGoalQuery(query)
        else { return false }
        guard let writes = item["writes"] else { return true }
        guard let events = writes as? [Object] else { return false }
        return !events.isEmpty && events.count <= eventLimit && validEvents(events,groups:groups)
    }

    static func validEvents(_ events: [Object], groups: [String:String] = [:]) -> Bool {
        // goals._encoded uses ASCII JSON. The fixed create envelope is 92
        // bytes before adding both strings and decimal epoch values.
        func cost(_ text: String) -> Int {
            text.utf16.reduce(0) { sum, unit in
                if unit < 32 || unit > 126 { return sum + 6 }
                return sum + ((unit == 34 || unit == 92) ? 2 : 1)
            }
        }
        var seen = Set<Data>()
        for event in events {
            guard let target = event["name"] as? String, !target.isEmpty,
                  let action = event["action"] as? Object,
                  let title = action["title"] as? String, validGoalText(title,limit:4096),
                  let start = action["start"] as? Int, let end = action["end"] as? Int,
                  start >= -62135596800, start < end, end <= 253402300799,
                  92 + cost(target) + cost(title) + String(start).count + String(end).count <= 16384,
                  let key = try? JSONSerialization.data(withJSONObject:[groups[target] ?? target,title,start,end]),
                  seen.insert(key).inserted else { return false }
        }
        return true
    }

    static func stageGoal(_ item: Object, in items: inout [Object], replacing: String?) throws {
        var body = item
        body["action"] = "submit"
        guard try JSONSerialization.data(withJSONObject:body).count <= 1024 * 1024 else {
            throw Problem.invalid
        }
        if let replacing {
            guard let index = items.firstIndex(where: { $0["request_id"] as? String == replacing })
            else { throw Problem.conflict }
            items[index] = item
        } else {
            items.append(item)
        }
    }

    static func events(_ data: Object) -> Int {
        guard let limits = data["limits"] as? Object else { return 0 }
        let available = max(1, limits["budget"] as? Int ?? 24) - 1
        return min(available, max(0, limits["events"] as? Int ?? 0))
    }
    static func valid(_ data: Object, now: Double = Date().timeIntervalSince1970) -> Bool {
        guard let checked = data["validated"] as? Double else { return false }
        return (0..<Double(seconds(data))).contains(now - checked)
    }
    static func keepsLiveAnswer(_ old: Object?, _ next: Object) -> Bool {
        guard let old, let stamp = old["evidence_revision"] as? String,
              !stamp.isEmpty, stamp == next["evidence_revision"] as? String,
              let grants = old["features"] as? [String],
              let current = next["features"] as? [String],
              current.contains("goals"), current.contains("read") else { return false }
        return Set(grants).isSubset(of: Set(current))
    }

    static func readable(_ data: Object) -> Bool {
        let grants = Set(data["features"] as? [String] ?? [])
        return grants.isSuperset(of:["read","ask","graph","index","resolve"])
    }
    static func merge(_ old: Object, _ delta: Object) throws -> Object {
        guard let reset = delta["reset"] as? Bool, delta["cursor"] is String,
              let deleted = delta["deleted"] as? [String], let updates = delta["upserts"] as? [Object] else { throw Problem.invalid }
        var rows: [String:Object] = reset ? [:] : old["rows"] as? [String:Object] ?? [:]
        for key in deleted { rows[key] = nil }
        for update in updates {
            guard let key = update["key"] as? String, let group = update["collection"] as? String,
                  ["agenda","goals"].contains(group), update["value"] is Object else { throw Problem.invalid }
            rows[key] = update
        }
        var state = delta
        for name in ["upserts","deleted","draft","pending"] { state[name] = nil }
        state["rows"] = rows
        state["validated"] = Date().timeIntervalSince1970
        return state
    }
    static func display(_ state: Object) -> Object {
        var result = state
        let rows = state["rows"] as? [String:Object] ?? [:]
        for group in ["agenda","goals"] {
            var values = rows.keys.sorted().compactMap { key -> Object? in
                guard rows[key]?["collection"] as? String == group else { return nil }
                return rows[key]?["value"] as? Object
            }
            if group == "agenda" { values.sort { ($0["start"] as? Double ?? 0) < ($1["start"] as? Double ?? 0) } }
            result[group] = values
        }
        return result
    }
    static func search(_ documents: [Object], _ query: String) -> String {
        let terms = query.split(whereSeparator: { $0.isWhitespace }).map(String.init)
        guard !terms.isEmpty else { return "" }
        var exact = [String]()
        var sum = [Double]()
        var candidates = [(String,[Double])]()
        for doc in documents {
            let body = ["title","source","text"].compactMap { doc[$0] as? String }.joined(separator:"\n")
            let vector = doc["vector"] as? [Double] ?? []
            let matches = terms.filter { body.localizedCaseInsensitiveContains($0) }.count
            if matches == terms.count { exact.append(body) }
            else { candidates.append((body,vector)) }
            if matches > 0 && !vector.isEmpty {
                if sum.isEmpty { sum = vector }
                else if vector.count == sum.count {
                    for i in sum.indices { sum[i] += vector[i] }
                }
            }
        }
        let norm = sqrt(sum.reduce(0) { $0 + $1 * $1 })
        let ranked = candidates.compactMap { body, vector -> (String,Double)? in
            guard norm > 0, vector.count == sum.count else { return nil }
            let length = sqrt(vector.reduce(0) { $0 + $1 * $1 })
            guard length > 0 else { return nil }
            let score = zip(sum,vector).reduce(0.0) { $0 + $1.0 * $1.1 } / (norm * length)
            return score > 0 ? (body,score) : nil
        }.sorted { $0.1 == $1.1 ? $0.0 < $1.0 : $0.1 > $1.1 }
        return (exact.sorted() + ranked.map { $0.0 }).joined(separator:"\n\n")
    }
    static func searchPreview(_ cache: Object, _ query: String, lifetime: Int,
                              now: Double = Date().timeIntervalSince1970) -> (text: String, expires: Double?) {
        let empty = "이 기기에 저장된 검색 결과가 없습니다."
        let until = (cache["validated"] as? Double ?? 0) + Double(min(lifetime,seconds(cache)))
        guard valid(cache, now: now), now < until else { return (empty,nil) }
        let docs = Array((cache["byID"] as? [String:Object] ?? [:]).values)
        let result = search(docs,query)
        let notice = cache["partial"] as? Bool == true
            ? "일부 자료를 동기화하지 못해 기기 검색 결과에서 빠질 수 있습니다.\n" : ""
        return (notice + (result.isEmpty ? empty : result),until)
    }
}

extension Session {
    func queuedGoals(_ team: String?) throws -> [Object] {
        try loadJSON(team,"queue")["items"] as? [Object] ?? []
    }

    func removeGoal(_ team: String?, at index: Int, matching item: Object) throws -> [Object] {
        var items = try queuedGoals(team)
        guard items.indices.contains(index),
              try JSONSerialization.data(withJSONObject:items[index],options:.sortedKeys) ==
                  JSONSerialization.data(withJSONObject:item,options:.sortedKeys) else { throw Problem.conflict }
        items.remove(at:index)
        try saveJSON(["items":items],team,"queue")
        return items
    }

    @MainActor
    func deliverGoals(_ team: String?, submit: (Object) async throws -> Object) async throws -> Bool {
        let original = try queuedGoals(team)
        var delivered = 0
        for (index,item) in original.enumerated() {
            try Task.checkCancellation()
            // An earlier attempt may have committed before a limit change.
            // The server distinguishes its receipt from a new submission.
            guard (team == nil ? item["team"] is NSNull : item["team"] as? String == team),
                  team == nil || item["writes"] == nil,
                  let id = item["request_id"] as? String, id.utf8.count == 32,
                  id.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else { continue }
            do {
                let receipt = try await submit(item)
                guard receipt["id"] as? String == id else { continue }
            } catch Problem.restricted { continue }
              catch Problem.conflict { continue }
              catch Problem.invalid { continue }
              catch is DecodingError { continue }
              catch let error as NSError where error.domain == NSCocoaErrorDomain && error.code == 3840 { continue }
            _ = try removeGoal(team,at:index - delivered,matching:item)
            delivered += 1
        }
        return delivered > 0
    }
}

func calendarDetails(_ expected: Object, defaultZone: TimeZone = .current) -> [String] {
    let change = expected["change"] as? Object ?? expected
    let action = expected["action"] as? Object
    guard let event = (change["Create"] as? Object) ?? ((action?["kind"] as? String == "event" && ["create","update"].contains(action?["verb"] as? String ?? "")) ? action : nil) else { return [] }
    let zone: TimeZone
    if let identifier = event["zone"] as? String {
        guard let specified = TimeZone(identifier: identifier) else { return [] }
        zone = specified
    } else { zone = defaultZone }
    let formatter = DateFormatter()
    formatter.dateStyle = .medium
    formatter.timeStyle = .medium
    formatter.timeZone = zone
    let offset = DateFormatter()
    offset.locale = Locale(identifier: "en_US_POSIX")
    offset.timeZone = zone
    offset.dateFormat = "xxx"
    return [("start", "시작"), ("end", "종료")].compactMap { key, label in
        guard let value = event[key] as? NSNumber, CFGetTypeID(value) != CFBooleanGetTypeID() else { return nil }
        let date = Date(timeIntervalSince1970: value.doubleValue)
        return "\(label): \(formatter.string(from: date)) (\(zone.identifier), \(offset.string(from: date)))"
    }
}

import Foundation
import CryptoKit

extension Session {
    func file(_ team: String?, _ kind: String) -> URL {
        location(team).appendingPathExtension(kind)
    }
    func loadJSON(_ team: String?, _ kind: String) throws -> Object {
        let url = file(team,kind)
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
        try saveJSON(["cursor":cursor,"byID":docs,"limits":limits,
                      "validated":Date().timeIntervalSince1970],team,"corpus")
    }

    func purge(_ team: String?) {
        for url in [location(team),file(team,"state"),file(team,"corpus"),file(team,"queue")] {
            try? FileManager.default.removeItem(at:url)
        }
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
    static func seconds(_ data: Object) -> Int {
        max(0,min(86400,(data["limits"] as? Object)?["offline_seconds"] as? Int ?? 0))
    }
    static func canEnqueue(_ item: Object, eventLimit: Int) -> Bool {
        guard let writes = item["writes"] else { return true }
        guard let events = writes as? [Object] else { return false }
        return events.count <= eventLimit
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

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
    func refreshCorpus(_ team: String?, invalidate: () -> Void,
                       fetch: (String, Int) async throws -> Object) async throws {
        var old = try loadJSON(team,"corpus")
        var pages = Pages(stamp:old["stamp"] as? String ?? "")
        while true {
            try Task.checkCancellation()
            let page: Object
            do { page = try await fetch(pages.stamp,pages.offset) }
            catch Problem.restricted {
                invalidate()
                try clearCorpus(team)
                throw Problem.restricted
            }
            if pages.offset == 0 {
                if page["unchanged"] as? Bool == true, !pages.stamp.isEmpty,
                   page["stamp"] as? String == pages.stamp, old["documents"] is [Object] {
                    old["validated"] = Date().timeIntervalSince1970
                    try saveJSON(old,team,"corpus")
                    return
                }
                invalidate()
                try clearCorpus(team)
                guard page["unchanged"] as? Bool != true else { throw Problem.conflict }
            }
            if try pages.accept(page) {
                try saveJSON(["stamp":pages.stamp,"documents":pages.docs,
                              "validated":Date().timeIntervalSince1970],team,"corpus")
                return
            }
        }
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
    static func valid(_ data: Object, now: Double = Date().timeIntervalSince1970) -> Bool {
        guard let checked = data["validated"] as? Double else { return false }
        return (0..<86400).contains(now - checked)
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
        return documents.compactMap { doc -> String? in
            let body = ["title","source","text"].compactMap { doc[$0] as? String }.joined(separator:"\n")
            return terms.allSatisfy { body.localizedCaseInsensitiveContains($0) } ? body : nil
        }.joined(separator:"\n\n")
    }
}

struct Pages {
    var stamp: String
    var offset = 0
    var docs = [Object]()
    mutating func accept(_ page: Object) throws -> Bool {
        guard let version = page["stamp"] as? String, !version.isEmpty,
              offset == 0 || stamp == version, let batch = page["documents"] as? [Object] else { throw Problem.conflict }
        stamp = version
        docs += batch
        if page["next"] is NSNull { return true }
        guard let next = page["next"] as? Int, next > offset else { throw Problem.invalid }
        offset = next
        return false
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

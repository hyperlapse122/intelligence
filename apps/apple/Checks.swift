import Foundation
import CryptoKit

@main struct Checks {
    @MainActor static func main() async throws {
        for value in ["http://example.org","https://u:p@example.org","https://example.org/?q","https://example.org/#x","https://example.org/other"] {
            precondition((try? Session.endpoint(value)) == nil)
        }
        let url = try Session.endpoint("https://example.org/")
        precondition(url.absoluteString == "https://example.org/native")
        let s = Session(endpoint:url,person:"fixture",device:"test",token:"test",key:SymmetricKey(size:.bits256).withUnsafeBytes { Data($0) })
        defer { try? FileManager.default.removeItem(at:s.folder) }
        let draft = Draft(revision:"one",text:"local private fixture",request:requestID())
        precondition(draft.request?.count == 32)
        precondition(draft.conflicts(Draft(revision:"two",text:"remote")))
        precondition(!draft.conflicts(Draft(revision:"two",text:draft.text)))
        try s.write(draft,nil)
        let copy = try s.read(nil)
        precondition(copy?.request == draft.request && copy?.text == draft.text)
        let encrypted = try Data(contentsOf:s.location(nil))
        precondition(encrypted.range(of:Data(draft.text.utf8)) == nil)
        try encrypted.write(to:s.location("team"))
        do { _ = try s.read("team"); fatalError("Accepted wrong scope") } catch CryptoKitError.authenticationFailure {}
        var corrupt = encrypted
        corrupt[corrupt.count - 1] ^= 1
        try corrupt.write(to:s.location(nil))
        do { _ = try s.read(nil); fatalError("Accepted changed ciphertext") } catch CryptoKitError.authenticationFailure {}
        let fixture: Object = ["validated":100.0]
        precondition(Offline.valid(fixture,now:86499.99))
        precondition(!Offline.valid(fixture,now:86500) && !Offline.valid(fixture,now:99))
        precondition(!Offline.readable(["features":["goals"]]))
        let all = ["read","ask","graph","index","resolve"]
        precondition(!Offline.readable(["features":["read"]]))
        precondition(Offline.readable(["features":all]))
        for missing in all { precondition(!Offline.readable(["features":all.filter { $0 != missing }])) }
        do { _ = try Transport.decode(403,Data(),["action":"delta"],"token"); fatalError("delta denial") }
        catch Problem.denied {}
        let row: Object = ["key":"a","collection":"agenda","value":["title":"fixture","start":12]]
        let goal: Object = ["key":"g","collection":"goals","value":["id":"1"]]
        let initial = try Offline.merge([:],["cursor":"c1","reset":true,"upserts":[row,goal],"deleted":[]])
        try s.saveJSON(initial,"a","state")
        let loaded = try s.loadJSON("a","state")
        precondition(loaded["cursor"] as? String == "c1")
        let next = try Offline.merge(loaded,["cursor":"c2","reset":false,"upserts":[],"deleted":["a"]])
        precondition((Offline.display(next)["agenda"] as? [Object])?.isEmpty == true)
        precondition((Offline.display(next)["goals"] as? [Object])?.count == 1)
        let reset = try Offline.merge(next,["cursor":"c3","reset":true,"upserts":[row],"deleted":[]])
        precondition((Offline.display(reset)["goals"] as? [Object])?.isEmpty == true)
        let doc: Object = ["id":"1","title":"서울","text":"Synthetic private document","source":"fixture"]
        var pages = Pages(stamp:"old")
        let first = try pages.accept(["stamp":"s","documents":[doc],"next":1])
        precondition(!first)
        do { _ = try pages.accept(["stamp":"changed","documents":[],"next":NSNull()]); fatalError("mixed stamps") }
        catch Problem.conflict {}
        let last = try pages.accept(["stamp":"s","documents":[],"next":NSNull()])
        precondition(last && Offline.search(pages.docs,"서울 SYNTHETIC").contains("private"))
        try s.saveJSON(["stamp":"s","documents":pages.docs],"a","corpus")
        let bytes = try Data(contentsOf:s.file("a","corpus"))
        precondition(bytes.range(of:Data("Synthetic private document".utf8)) == nil)
        let stale = try s.loadJSON("a","corpus")
        precondition(!Offline.valid(stale))
        try await s.refreshCorpus("a",invalidate:{ fatalError("unchanged") }) { stamp,offset in
            precondition(stamp == "s" && offset == 0)
            return ["stamp":"s","unchanged":true]
        }
        let renewed = try s.loadJSON("a","corpus")
        precondition(Offline.valid(renewed) && (renewed["documents"] as? [Object])?.count == 1)
        do {
            try await s.refreshCorpus("a",invalidate:{}) { stamp,offset in
                if offset == 0 { return ["stamp":"new","documents":[doc],"next":1] }
                precondition(stamp == "new" && !FileManager.default.fileExists(atPath:s.file("a","corpus").path))
                throw URLError(.notConnectedToInternet)
            }
            fatalError("expected interruption")
        } catch is URLError {}
        precondition(!FileManager.default.fileExists(atPath:s.file("a","corpus").path))
        try await s.refreshCorpus("a",invalidate:{}) { _,_ in ["stamp":"new","documents":[doc],"next":NSNull()] }
        let rebuilt = try s.loadJSON("a","corpus")
        precondition(Offline.valid(rebuilt))
        do {
            try await s.refreshCorpus("a",invalidate:{}) { _,_ in
                try Transport.decode(403,Data(),["action":"corpus"],"token")
            }
            fatalError("expected corpus denial")
        } catch Problem.restricted {}
        precondition(!FileManager.default.fileExists(atPath:s.file("a","corpus").path))
        precondition(FileManager.default.fileExists(atPath:s.file("a","state").path))
        let id = requestID()
        let proposal: Object = ["team":NSNull(),"request_id":id,"writes":[["name":"fixture","action":["kind":"event"] as Object] as Object]]
        try s.saveJSON(["items":[proposal]],nil,"queue")
        let items = try s.loadJSON(nil,"queue")["items"] as? [Object]
        precondition(items?.first?["request_id"] as? String == id && (items?.first?["writes"] as? [Object])?.count == 1)
        let second = requestID()
        let third = requestID()
        let pending: [Object] = [proposal,["team":NSNull(),"request_id":second],
                                 ["team":NSNull(),"request_id":third],["team":NSNull()]]
        try s.saveJSON(["items":pending],nil,"queue")
        let delivered = try await s.deliverGoals(nil) { item in
            if item["request_id"] as? String == id { throw Problem.restricted }
            if item["request_id"] as? String == second { return ["id":"unrelated"] }
            return ["id":third]
        }
        let remaining = try s.queuedGoals(nil)
        precondition(delivered && remaining.count == 3)
        precondition(remaining.compactMap { $0["request_id"] as? String } == [id,second])
        _ = try s.removeGoal(nil,at:2,matching:remaining[2])
        _ = try s.removeGoal(nil,at:1,matching:remaining[1])
        let retried = try await s.deliverGoals(nil) { item in
            precondition(item["request_id"] as? String == id)
            return ["id":id]
        }
        let empty = try s.queuedGoals(nil)
        precondition(retried && empty.isEmpty)
        try s.removeMissing([])
        precondition(!FileManager.default.fileExists(atPath:s.file("a","state").path))
        precondition(!FileManager.default.fileExists(atPath:s.file("a","corpus").path))
        precondition(FileManager.default.fileExists(atPath:s.file(nil,"queue").path))
        print("PASS queue isolation, receipt matching, stop retrying, stable replay, all-five permissions, delta and corpus denial, independent expiry, interrupted replacement, endpoint, conflicts, authenticated storage, expiry, delta, pagination, search, outbox, revocation")
    }
}

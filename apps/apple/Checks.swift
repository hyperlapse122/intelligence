import Foundation
import CryptoKit

@main struct Checks {
    @MainActor static func main() async throws {
        precondition(!canReviseResearch(["status":"completed","spent":1,"budget":2,"can_revise":false]))
        precondition(!canReviseResearch(["status":"completed","spent":1,"budget":2,"deadline":1.0]))
        for status in ["expired", "cancelled", "exhausted"] {
            precondition(!canReviseResearch(["status":status,"spent":1,"budget":2]))
        }
        precondition(!canReviseResearch(["status":"completed","spent":1,"budget":1]))
        precondition(canReviseResearch(["status":"paused","spent":1,"budget":2]))
        let manual: Object = ["has_result":false,"results":["reason":["answer":"Atlas [0]"]]]
        precondition(goalAnswer(manual) == "Atlas [0]")
        precondition(goalAnswer(["state":"pending"]) == nil)
        let uuid = UUID(uuidString:"12345678-1234-4321-ABCD-1234567890AB")!
        let day = "2027-01-02"
        let weight = HealthRecords.weight(uuid,day:day,kilograms:65.5)!
        precondition(weight["id"] as? String == "hk_12345678-1234-4321-abcd-1234567890ab")
        precondition(weight["kind"] as? String == "health" && weight["unit"] as? String == "kg")
        precondition(HealthRecords.weight(uuid,day:day,kilograms:66)?["id"] as? String == weight["id"] as? String)
        precondition(HealthRecords.weight(uuid,day:day,kilograms:.nan) == nil)
        let exercise = HealthRecords.workout(UUID(),day:day,duration:1800)!
        precondition(exercise["minutes"] as? Int == 30 && exercise["kind"] as? String == "exercise")
        precondition(HealthRecords.workout(uuid,day:day,duration:0) == nil)
        precondition(HealthRecords.workout(uuid,day:day,duration:86460) == nil)
        precondition(JSONSerialization.isValidJSONObject(["op":"import_health","records":[weight,exercise]] as Object))
        print("PASS synthetic HealthKit record IDs, units, workout limits and JSON")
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
        let limits: Object = ["offline_seconds":86400,"events":2]
        let fixture: Object = ["validated":100.0,"limits":limits]
        precondition(!Offline.valid(["validated":100.0,"limits":["offline_seconds":0]],now:100))
        precondition(!Offline.valid(["validated":100.0,"limits":["offline_seconds":60]],now:160))
        precondition(Offline.events(fixture) == 2)
        precondition(Offline.events(["limits":["events":3,"budget":2]]) == 1)
        precondition(Offline.events(["limits":["events":3,"budget":1]]) == 0)
        var longDraft = Draft(revision:"v1",text:"")
        longDraft.edit(String(repeating:"😀",count:Draft.limit - 1) + "e\u{301}")
        precondition(longDraft.tooLong && longDraft.request != nil)
        longDraft.edit(String(repeating:"😀",count:Draft.limit))
        precondition(!longDraft.tooLong && longDraft.base == "")
        var editing = Draft(revision:"r",text:"base")
        editing.edit("first")
        editing.edit("second")
        precondition(editing.payload["base_draft"] as? String == "base")
        try editing.accept(["revision":"merged","draft":"both"])
        precondition(editing.text == "both" && editing.request == nil)
        editing.edit("third")
        precondition(editing.base == "both")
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
        let doc: Object = ["id":"1","title":"서울","text":"Synthetic private document","source":"fixture","vector":[1.0,0.0]]
        let other: Object = ["id":"2","title":"related","text":"near","source":"fixture","vector":[0.9,0.1]]
        let far: Object = ["id":"3","title":"irrelevant","text":"opposite","source":"fixture","vector":[-1.0,0.0]]
        let result = Offline.search([far,other,doc],"서울 SYNTHETIC")
        precondition(result.hasPrefix("서울") && result.contains("related") && !result.contains("irrelevant"))
        try await s.refreshCorpus("a",limits:limits,invalidate:{}) { cursor in
            precondition(cursor.isEmpty)
            return ["reset":true,"cursor":"one","upserts":[doc,other],"deleted":[]]
        }
        let bytes = try Data(contentsOf:s.file("a","corpus"))
        precondition(bytes.range(of:Data("Synthetic private document".utf8)) == nil)
        var invalidations = 0
        try await s.refreshCorpus("a",limits:limits,invalidate:{ invalidations += 1 }) { cursor in
            precondition(cursor == "one")
            return ["reset":false,"cursor":"added","upserts":[far],"deleted":[]]
        }
        precondition(invalidations == 0)
        var replacement = other
        replacement["title"] = "Updated"
        try await s.refreshCorpus("a",limits:limits,invalidate:{ invalidations += 1 }) { cursor in
            precondition(cursor == "added")
            return ["reset":false,"cursor":"updated","upserts":[replacement],"deleted":[]]
        }
        precondition(invalidations == 1)
        try await s.refreshCorpus("a",limits:limits,invalidate:{ invalidations += 1 }) { cursor in
            precondition(cursor == "updated")
            return ["reset":false,"cursor":"two","upserts":[],"deleted":["2"]]
        }
        precondition(invalidations == 2)
        let cached = try s.loadJSON("a","corpus")
        let docs = cached["byID"] as? [String:Object] ?? [:]
        precondition(Offline.valid(cached) && Set(docs.keys) == ["1","3"] && cached["cursor"] as? String == "two")
        do {
            try await s.refreshCorpus("a",limits:limits,invalidate:{}) { _ in
                ["reset":true,"cursor":"broken","upserts":[["id":"missing-vector"]],"deleted":[]]
            }
            fatalError("invalid delta")
        } catch Problem.invalid {}
        let retained = try s.loadJSON("a","corpus")
        precondition(retained["cursor"] as? String == "two")
        do {
            try await s.refreshCorpus("a",limits:limits,invalidate:{}) { _ in
                try Transport.decode(403,Data(),["action":"corpus_delta"],"token")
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
        precondition(!Offline.canEnqueue(proposal,eventLimit:0))
        precondition(Offline.canEnqueue(proposal,eventLimit:2))
        let blocked = try await s.deliverGoals(nil) { _ in throw Problem.invalid }
        precondition(!blocked)
        do {
            _ = try await s.deliverGoals(nil) { item in
                precondition(item["request_id"] as? String == id)
                throw URLError(.networkConnectionLost)
            }
            fatalError("Missing delivery error")
        } catch let error as URLError where error.code == .networkConnectionLost {}
        let retryQueue = try s.queuedGoals(nil)
        precondition(retryQueue.count == 1 && retryQueue.first?["request_id"] as? String == id)
        precondition(!Offline.canEnqueue(proposal,eventLimit:0))
        let recovered = try await s.deliverGoals(nil) { item in
            precondition(item["request_id"] as? String == id)
            return ["id":id]
        }
        let afterRecovery = try s.queuedGoals(nil)
        precondition(recovered && afterRecovery.isEmpty)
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
        print("PASS corpus delta, rollback, purge, lexical and cosine search, draft merge, dynamic limits, offline expiry, encrypted queue and receipts")
    }
}

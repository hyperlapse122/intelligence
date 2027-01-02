import Foundation
import CryptoKit

@main struct Checks {
    @MainActor static func main() async throws {
        precondition(captureDescriptionError(" ", required: true) != nil)
        precondition(captureDescriptionError("", required: false) == nil)
        precondition(captureDescriptionError(String(repeating: "🌏", count: 2048), required: true) == nil)
        precondition(captureDescriptionError(String(repeating: "🌏", count: 2049), required: false) != nil)
        precondition(!canReviseResearch(["status":"completed","spent":1,"budget":2,"can_revise":false]))
        precondition(!canReviseResearch(["status":"completed","spent":1,"budget":2,"deadline":1.0]))
        for status in ["expired", "cancelled", "exhausted"] {
            precondition(!canReviseResearch(["status":status,"spent":1,"budget":2]))
        }
        precondition(!canReviseResearch(["status":"completed","spent":1,"budget":1]))
        precondition(canReviseResearch(["status":"paused","spent":1,"budget":2]))
        let manual: Object = ["has_result":false,"results":["reason":["answer":"Atlas [0]"]]]
        let multi: Object = ["results":["reason":["answer":"Atlas [0]", "evidence":[["quote":"Ada"]]], "consolidate":["memories":["Bob"]]]]
        let answerDetails = goalAnswer(multi) ?? ""
        precondition(answerDetails.contains("Atlas [0]") && answerDetails.contains("Ada") && answerDetails.contains("Bob"))
        precondition(goalAnswer(manual) == "Atlas [0]")
        precondition(goalAnswer(["state":"pending"]) == nil)
        let repeatedTimes = calendarDetails(["Create":["start":1825565400,"end":1825569000,"zone":"America/New_York"]])
        precondition(repeatedTimes.count == 2 && repeatedTimes[0].contains("-04:00") && repeatedTimes[1].contains("-05:00"))
        let details = calendarDetails(["change":["Create":["start":0,"end":3600,"zone":"Asia/Seoul"]]], defaultZone: TimeZone(secondsFromGMT:0)!)
        precondition(details.count == 2 && details.allSatisfy { $0.contains("Asia/Seoul") })
        precondition(calendarDetails(["action":["kind":"event","verb":"create","start":0]]).count == 1)
        precondition(calendarDetails(["action":["kind":"event","verb":"update","start":0,"end":3600]]).count == 2)
        precondition(calendarDetails(["Cancel":["start":0]]).isEmpty)
        precondition(calendarDetails(["Create":["start":0,"zone":"bad"]]).isEmpty)
        let uuid = UUID(uuidString:"12345678-1234-4321-ABCD-1234567890AB")!
        let day = "2027-01-02"
        let sampleClock = ISO8601DateFormatter()
        sampleClock.timeZone = TimeZone(identifier:"Asia/Seoul")!
        let sampleDate = Date(timeIntervalSince1970:1_798_000_000)
        precondition(HealthRecords.timestamp(sampleDate.addingTimeInterval(0.125), formatter:sampleClock).hasSuffix(".125000000+09:00"))
        precondition(HealthRecords.timestamp(sampleDate.addingTimeInterval(0.875), formatter:sampleClock).hasSuffix(".875000000+09:00"))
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
        let teamState: Object = ["validated":100.0,"person":s.person,"teams":["lab","other"],"limits":limits]
        try s.saveJSON(teamState,"lab","state")
        try s.saveJSON(teamState,"removed","state")
        precondition(s.cachedTeams(now:101) == ["lab"])
        precondition(s.cachedTeams(now:86500).isEmpty)
        try s.removeMissing([])
        precondition(s.cachedTeams(now:101).isEmpty)
        let fixture: Object = ["validated":100.0,"limits":limits]
        let liveAnswer: Object = ["evidence_revision":"v1","features":["read","goals","ask"]]
        precondition(Offline.keepsLiveAnswer(liveAnswer, liveAnswer))
        precondition(!Offline.keepsLiveAnswer(liveAnswer, ["evidence_revision":"v2","features":["read","goals","ask"]]))
        precondition(!Offline.keepsLiveAnswer(liveAnswer, ["evidence_revision":"v1","features":["read","goals"]]))
        precondition(!Offline.keepsLiveAnswer(nil, liveAnswer))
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
        for partial in [false,true] {
            let cache: Object = ["byID":["one":doc], "validated":100.0, "limits":["offline_seconds":60], "partial":partial]
            let preview = Offline.searchPreview(cache,"서울",lifetime:120,now:159)
            precondition(preview.text.contains("서울") && preview.expires == 160)
            precondition(preview.text.contains("일부 자료") == partial)
            let expired = Offline.searchPreview(cache,"서울",lifetime:120,now:160)
            precondition(!expired.text.contains("서울") && expired.expires == nil)
        }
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
        precondition(!Offline.validGoalQuery("계획:  "))
        precondition(!Offline.validGoalQuery("Review:"))
        precondition(Offline.validGoalQuery("계획: 회의"))
        let personalPush: Object = ["features":["notify"]]
        precondition(!Offline.needsPushRegistration(personalPush,team:"lab",token:"new",registered:""))
        precondition(!Offline.needsPushRegistration([:],team:nil,token:"new",registered:""))
        precondition(Offline.needsPushRegistration(personalPush,team:nil,token:"new",registered:""))
        precondition(!Offline.needsPushRegistration(personalPush,team:nil,token:"new",registered:"new"))
        let validGoal: Object = ["title":String(repeating:"🌍",count:120),"query":String(repeating:"가",count:4096)]
        precondition(Offline.canEnqueue(validGoal,eventLimit:0))
        for invalid in [["title":String(repeating:"가",count:121)],["query":String(repeating:"x",count:4097)],["query":"  "],["title":" "],["query":"x\r"]] {
            precondition(!Offline.canEnqueue(validGoal.merging(invalid) { _, new in new },eventLimit:1))
        }
        let proposal: Object = ["title":"test","query":"request","team":NSNull(),"request_id":id,"writes":[["name":"fixture","action":["kind":"event","title":"fixture","start":1,"end":2,"verb":"create"] as Object] as Object]]
        var staged = [proposal]
        let corrected: Object = ["request_id":requestID(),"query":"corrected"]
        try Offline.stageGoal(corrected,in:&staged,replacing:id)
        precondition(staged.count == 1 && staged[0]["query"] as? String == "corrected")
        do {
            try Offline.stageGoal(corrected,in:&staged,replacing:id)
            fatalError("stale queue edit")
        } catch Problem.conflict {}
        do {
            try Offline.stageGoal(["query":String(repeating:"a",count:1048576)],in:&staged,replacing:nil)
            fatalError("oversized goal")
        } catch Problem.invalid {}
        precondition(staged.count == 1)
        let batch = proposal["writes"] as! [Object]
        precondition(!Offline.validEvents(batch + batch))
        var alias = batch[0]
        alias["name"] = "other"
        precondition(!Offline.validEvents(batch + [alias],groups:["other":"fixture"]))
        let large: Object = ["name":"home","action":["title":String(repeating:"🌍",count:1400),"start":1,"end":2] as Object]
        precondition(!Offline.validEvents([large]))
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

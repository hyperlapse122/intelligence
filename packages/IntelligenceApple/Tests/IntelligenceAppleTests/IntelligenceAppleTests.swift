import EventKit
import Testing
@testable import IntelligenceApple

@MainActor
struct IntelligenceAppleTests {
    let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)

    func read() throws -> Snapshot {
        try JSONDecoder().decode(Snapshot.self, from: Data(contentsOf: file))
    }

    @Test func share() async throws {
        defer { try? FileManager.default.removeItem(at: file) }
        let notes = SharedNotes(file: file)
        let id = UUID()
        let item = NSExtensionItem()
        let provider = NSItemProvider(object: "Title\nBody" as NSString)
        item.attachments = [provider]
        try await notes.receive(item, id: id)
        #expect(try read().items.first?.title == "Title")
        try await notes.save(id: id, text: "Replacement")
        #expect(try read().items.map(\.text) == ["Replacement"])
        item.attachments = [provider, provider]
        do {
            try await notes.receive(item, id: id)
            Issue.record("Accepted multiple attachments")
        } catch CocoaError.fileReadUnsupportedScheme {}
        try await notes.save(id: id, text: nil)
        let result = try read()
        #expect(result.complete && result.items.isEmpty)
    }

    @Test func upload() async throws {
        defer { try? FileManager.default.removeItem(at: file) }
        try Snapshot(kind: "calendar", calendars: ["b", "a"], items: []).write(to: file)
        let upload = try SnapshotUpload(.success(file), kind: "calendar", calendars: ["a", "b"])
        #expect(throws: SnapshotUpload.Failure.invalidSnapshot) {
            try SnapshotUpload(.success(file), kind: "calendar", calendars: ["a"])
        }
        #expect(throws: SnapshotUpload.Failure.invalidSnapshot) {
            try SnapshotUpload(.success(file), kind: "notes", calendars: ["a", "b"])
        }
        for (url, key) in [("http://example.invalid/snapshot", String(repeating: "x", count: 32)),
                           ("https://example.invalid/snapshot", "short")] {
            do {
                try await upload.send(to: URL(string: url)!, secret: key)
                Issue.record("Accepted invalid destination or secret")
            } catch SnapshotUpload.Failure.invalidDestination {}
        }
    }

    @Test func snapshotRevision() throws {
        let json = """
        {"revision":"empty","snapshot":null}
        """
        let empty = try JSONDecoder().decode(SnapshotUpload.Current.self, from: Data(json.utf8))
        #expect(empty.snapshot == nil)
        let withdrawal = """
        {"revision":"abc","snapshot":{"kind":"notes","calendars":[],"complete":false,"created":12}}
        """
        let current = try JSONDecoder().decode(SnapshotUpload.Current.self, from: Data(withdrawal.utf8))
        #expect(current.revision == "abc")
        #expect(current.snapshot?.complete == false)
        #expect(current.snapshot?.items == nil)
    }

    @Test(.timeLimit(.minutes(1))) func withdrawal() async throws {
        defer { try? FileManager.default.removeItem(at: file) }
        for kind in [EventKitSource.Kind.calendar, .reminders] {
            let entity: EKEntityType = kind == .calendar ? .event : .reminder
            try #require(EKEventStore.authorizationStatus(for: entity) != .fullAccess)
            try Snapshot(kind: kind.rawValue, items: []).write(to: file)
            let source = EventKitSource(kind: kind, calendarIDs: ["fixture"], file: file)
            let (stream, signal) = AsyncStream<Result<URL, Error>>.makeStream()
            let task = Task { await source.observe { signal.yield($0) } }
            defer { task.cancel() }
            var iterator = stream.makeAsyncIterator()
            let result = try #require(await iterator.next())
            guard case .failure(EventKitSource.Failure.denied) = result else {
                Issue.record("Expected permission denial")
                return
            }
            let data = try Data(contentsOf: file)
            #expect(try JSONDecoder().decode([String: Bool].self, from: data) == ["complete": false])
            #expect(throws: DecodingError.self) {
                try SnapshotUpload(.success(file), kind: kind.rawValue)
            }
            _ = try SnapshotUpload(result, kind: kind.rawValue)
            task.cancel()
            await task.value
        }
    }
}

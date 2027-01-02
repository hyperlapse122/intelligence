#if targetEnvironment(simulator)
import SwiftUI
import EventKit

@main
struct Host: App {
    @State private var started = false

    var body: some Scene {
        WindowGroup {
            Color.clear.task {
                guard !started else { return }
                started = true
                do {
                    try await check(.calendar)
                    try await check(.reminders)
                    log("PASS")
                } catch { log("FAIL \(error)") }
            }
        }
    }

    func log(_ line: String) {
        let file = URL.documentsDirectory.appendingPathComponent("result.log")
        let prior = (try? String(contentsOf: file, encoding: .utf8)) ?? ""
        try? (prior + line + "\n").write(to: file, atomically: true, encoding: .utf8)
    }

    func check(_ kind: EventKitSource.Kind) async throws {
        let entity: EKEntityType = kind == .calendar ? .event : .reminder
        let file = URL.documentsDirectory.appendingPathComponent(kind.rawValue + ".json")
        try await EventKitSource(kind: kind, calendarIDs: [], file: file).authorize()
        guard EKEventStore.authorizationStatus(for: entity) == .fullAccess else { throw EventKitSource.Failure.denied }
        log("\(kind) full access")
        let store = EKEventStore()
        guard let local = store.sources.first(where: { $0.sourceType == .local }) else { throw EventKitSource.Failure.unavailable }
        let calendar = EKCalendar(for: entity, eventStore: store)
        calendar.source = local
        calendar.title = "Fixture " + UUID().uuidString
        try store.saveCalendar(calendar, commit: true)
        defer { try? store.removeCalendar(calendar, commit: true) }
        let title = "Synthetic " + kind.rawValue
        let notes = UUID().uuidString
        if kind == .calendar {
            let item = EKEvent(eventStore: store)
            item.calendar = calendar
            item.title = title
            item.notes = notes
            item.startDate = Date()
            item.endDate = Date().addingTimeInterval(3600)
            try store.save(item, span: .thisEvent, commit: true)
        } else {
            let item = EKReminder(eventStore: store)
            item.calendar = calendar
            item.title = title
            item.notes = notes
            try store.save(item, commit: true)
        }
        let id = calendar.calendarIdentifier
        let source = EventKitSource(kind: kind, calendarIDs: [id], file: file)
        let (stream, signal) = AsyncStream<Result<URL, Error>>.makeStream()
        let task = Task { await source.observe { signal.yield($0) } }
        defer { task.cancel() }
        var iterator = stream.makeAsyncIterator()
        guard let result = await iterator.next() else { throw EventKitSource.Failure.incomplete }
        let snapshot = try JSONDecoder().decode(Snapshot.self, from: Data(contentsOf: result.get()))
        guard snapshot.complete, snapshot.kind == kind.rawValue, snapshot.calendars == [id],
              snapshot.items.count == 1, snapshot.items.first?.title == title,
              snapshot.items.first?.text.contains(notes) == true else { throw EventKitSource.Failure.incomplete }
        log("\(kind) verified 1 record")
    }
}
#endif

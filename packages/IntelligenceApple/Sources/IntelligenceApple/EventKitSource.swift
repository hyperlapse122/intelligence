import EventKit
import Foundation

@available(iOS 17.0, *)
@MainActor
public final class EventKitSource {
    public enum Kind: String { case calendar, reminders }
    public enum Failure: Error { case denied, unavailable, incomplete }
    private let store = EKEventStore()
    private let kind: Kind
    private let ids: Set<String>
    private let file: URL

    public init(kind: Kind, calendarIDs: Set<String>, file: URL) {
        self.kind = kind
        self.ids = calendarIDs
        self.file = file
    }

    /// Call from an explicit user action. A host can also obtain permission itself.
    public func authorize() async throws {
        let granted: Bool
        switch kind {
        case .calendar: granted = try await store.requestFullAccessToEvents()
        case .reminders: granted = try await store.requestFullAccessToReminders()
        }
        guard granted else { throw Failure.denied }
    }

    /// Run one task per source for the lifetime of the active scene.
    public func observe(onChange: @escaping (Result<URL, Error>) -> Void) async {
        let (stream, signal) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        let center = NotificationCenter.default
        let token = center.addObserver(forName: .EKEventStoreChanged, object: store, queue: nil) { _ in
            signal.yield(())
        }
        let heartbeat = Task {
            while !Task.isCancelled {
                signal.yield(())
                try await Task.sleep(for: .seconds(300))
            }
        }
        defer {
            center.removeObserver(token)
            heartbeat.cancel()
            signal.finish()
        }
        for await _ in stream {
            do {
                try await refresh()
                onChange(.success(file))
            } catch is CancellationError {
                return
            } catch {
                // Withdraw the last successful export even if the host stays active.
                try? Data(#"{"complete":false}"#.utf8).write(to: file, options: [.atomic, .completeFileProtection])
                onChange(.failure(error))
            }
        }
    }

    private func selected() throws -> [EKCalendar] {
        let entity: EKEntityType = kind == .calendar ? .event : .reminder
        guard EKEventStore.authorizationStatus(for: entity) == .fullAccess else { throw Failure.denied }
        let calendars = store.calendars(for: entity).filter { ids.contains($0.calendarIdentifier) }
        guard !ids.isEmpty, calendars.count == ids.count else { throw Failure.unavailable }
        return calendars
    }

    private func refresh() async throws {
        let calendars = try selected()
        let items: [Record]
        switch kind {
        case .calendar:
            let now = Date()
            let predicate = store.predicateForEvents(
                withStart: now.addingTimeInterval(-30 * 86400),
                end: now.addingTimeInterval(365 * 86400), calendars: calendars)
            items = try store.events(matching: predicate).map { event in
                guard let start = event.startDate, let end = event.endDate else { throw Failure.incomplete }
                var id = event.calendarItemIdentifier
                if event.hasRecurrenceRules || event.isDetached {
                    id += "/" + (event.occurrenceDate ?? start).ISO8601Format()
                }
                let time = start.ISO8601Format() + " - " + end.ISO8601Format()
                return Record(id: id, title: Self.title(event),
                              text: [time, event.location, event.notes].compactMap { $0 }.joined(separator: "\n"))
            }
        case .reminders:
            let predicate = store.predicateForReminders(in: calendars)
            items = try await withCheckedThrowingContinuation { continuation in
                store.fetchReminders(matching: predicate) { @Sendable reminders in
                    guard let reminders else {
                        continuation.resume(throwing: Failure.incomplete)
                        return
                    }
                    continuation.resume(returning: reminders.map { item in
                        let due = item.dueDateComponents?.date?.ISO8601Format()
                        let status = item.isCompleted ? "Completed" : "Open"
                        return Record(id: item.calendarItemIdentifier, title: Self.title(item),
                                      text: [status, due, item.notes].compactMap { $0 }.joined(separator: "\n"))
                    })
                }
            }
        }
        try Task.checkCancellation()
        _ = try selected()
        try Snapshot(kind: kind.rawValue, calendars: Array(ids), items: items).write(to: file)
    }

    nonisolated private static func title(_ item: EKCalendarItem) -> String {
        let value = item.title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return value.isEmpty ? "Untitled" : value
    }
}

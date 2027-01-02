import Foundation

struct Record: Codable, Sendable {
    let id: String
    let title: String
    let text: String
}

struct Snapshot: Codable {
    let kind: String
    let calendars: [String]
    let complete: Bool
    let created: TimeInterval
    var items: [Record]

    init(kind: String, calendars: [String] = [], items: [Record]) {
        self.kind = kind
        self.calendars = calendars.sorted()
        self.complete = true
        self.created = Date().timeIntervalSince1970
        self.items = items
    }

    func write(to file: URL) throws {
        guard items.count <= 1024, Set(items.map(\.id)).count == items.count,
              items.allSatisfy({ !$0.id.isEmpty && $0.id.utf8.count <= 4096 &&
                  $0.title.utf8.count <= 65536 && $0.text.utf8.count <= 65536 })
        else { throw CocoaError(.fileWriteInvalidFileName) }
        let data = try JSONEncoder().encode(self)
        guard data.count <= 8 * 1024 * 1024 else { throw CocoaError(.fileWriteOutOfSpace) }
        try data.write(to: file, options: [.atomic, .completeFileProtection])
    }
}

/// Use one writer in the share extension. Reuse an ID to replace a prior share.
/// Passing nil removes that share from the next complete snapshot.
public actor SharedNotes {
    private let file: URL

    public init(file: URL) { self.file = file }

    public func save(id: UUID, text: String?) throws {
        var rows = [Record]()
        if FileManager.default.fileExists(atPath: file.path) {
            let previous = try JSONDecoder().decode(Snapshot.self, from: Data(contentsOf: file))
            guard previous.kind == "notes", previous.complete else {
                throw CocoaError(.fileReadCorruptFile)
            }
            rows = previous.items.filter { $0.id != id.uuidString }
        }
        if let text {
            let title = text.split(whereSeparator: \.isNewline).first.map(String.init) ?? "Shared note"
            rows.append(Record(id: id.uuidString, title: title, text: text))
        }
        try Snapshot(kind: "notes", items: rows).write(to: file)
    }
}

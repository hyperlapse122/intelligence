import Foundation
import ProbeNotes
import Testing

private struct Case: Decodable {
    struct Sent: Decodable {
        let request: String
        let text: String
        let version: UInt32
    }
    let save: Sent
    let body: String
    let answer: String
    let summary: String
    let blank: String
}

@Test func aNoteSurvivesTheRoundTrip() throws {
    let file = URL(fileURLWithPath: #filePath).appendingPathComponent("../../../tests/round-trip.json").standardized
    let shared = try JSONDecoder().decode(Case.self, from: Data(contentsOf: file))
    var save = Save(request: shared.save.request, text: shared.save.text, version: shared.save.version)
    let body = try writeSave(save: save)
    #expect(body == shared.body)
    #expect(try readSave(body: body) == save)
    #expect(try readNote(body: shared.answer) == Note(text: save.text, version: 3, summary: shared.summary))
    save.text = shared.blank
    #expect(throws: NoteError.Empty) { try writeSave(save: save) }
}

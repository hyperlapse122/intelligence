import Foundation

extension SharedNotes {
    /// Accept one user-selected text attachment from an NSExtensionItem.
    @MainActor
    public func receive(_ item: NSExtensionItem, id: UUID) async throws {
        guard let providers = item.attachments, providers.count == 1,
              let provider = providers.first, provider.canLoadObject(ofClass: NSString.self)
        else { throw CocoaError(.fileReadUnsupportedScheme) }
        let text: String = try await withCheckedThrowingContinuation { continuation in
            provider.loadObject(ofClass: NSString.self) { object, error in
                if let text = object as? String {
                    continuation.resume(returning: text)
                } else {
                    continuation.resume(throwing: error ?? CocoaError(.fileReadCorruptFile))
                }
            }
        }
        try await save(id: id, text: text)
    }
}

import Foundation
#if canImport(FoundationNetworking)
import FoundationNetworking
#endif

private final class NoRedirect: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest,
                    completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

@available(iOS 17.0, *)
public struct SnapshotUpload: Sendable {
    public enum Failure: Error { case invalidDestination, invalidSnapshot, rejected, conflict }
    public struct Current: Decodable, Sendable {
        public struct Contents: Decodable, Sendable {
            public struct Item: Decodable, Sendable {
                public let id, title, text: String
            }
            public let kind: String
            public let calendars: [String]
            public let complete: Bool
            public let created: TimeInterval
            public let items: [Item]?
        }
        public let revision: String
        public let snapshot: Contents?
    }

    private let body: Data

    /// Capture the file or date the withdrawal before scheduling network work.
    public init(_ result: Result<URL, Error>, kind: String, calendars: Set<String> = []) throws {
        switch result {
        case .success(let file):
            guard file.isFileURL else { throw Failure.invalidSnapshot }
            let data = try Data(contentsOf: file)
            guard data.count <= 8 * 1024 * 1024 else { throw Failure.invalidSnapshot }
            let snapshot = try JSONDecoder().decode(Snapshot.self, from: data)
            guard snapshot.complete, snapshot.kind == kind, snapshot.calendars == calendars.sorted()
            else { throw Failure.invalidSnapshot }
            body = data
        case .failure:
            body = try JSONSerialization.data(withJSONObject: [
                "kind": kind, "calendars": calendars.sorted(), "complete": false,
                "created": Date().timeIntervalSince1970
            ])
        }
    }

    public func send(to endpoint: URL, secret: String) async throws {
        let (status, _) = try await Self.post(body, to: endpoint, secret: secret)
        guard status == 202 else { throw Failure.rejected }
    }

    public static func current(at endpoint: URL, secret: String) async throws -> Current {
        let (status, data) = try await post(Data(), to: endpoint, secret: secret)
        guard status == 200 else { throw Failure.rejected }
        return try JSONDecoder().decode(Current.self, from: data)
    }

    /// Use the revision your edits were based on. Resolve conflicts before retrying.
    public func send(to endpoint: URL, secret: String, base: String) async throws -> String {
        guard base == "empty" || Self.validRevision(base) else { throw Failure.invalidSnapshot }
        let (status, data) = try await Self.post(body, to: endpoint, secret: secret, base: base)
        if status == 409 { throw Failure.conflict }
        guard status == 202, let revision = String(data: data, encoding: .ascii),
              Self.validRevision(revision) else { throw Failure.rejected }
        return revision
    }

    private static func validRevision(_ value: String) -> Bool {
        value.utf8.count == 64 && value.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }

    private static func post(_ body: Data, to endpoint: URL, secret: String,
                             base: String? = nil) async throws -> (Int, Data) {
        guard endpoint.scheme?.lowercased() == "https", endpoint.host?.isEmpty == false,
              endpoint.user == nil, endpoint.password == nil,
              endpoint.query == nil, endpoint.fragment == nil, endpoint.path == "/snapshot",
              secret.utf8.count >= 32, secret.utf8.allSatisfy({ (33...126).contains($0) })
        else { throw Failure.invalidDestination }
        var request = URLRequest(url: endpoint, timeoutInterval: 30)
        request.httpMethod = "POST"
        request.setValue("Bearer " + secret, forHTTPHeaderField: "Authorization")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue(base, forHTTPHeaderField: "X-Snapshot-Revision")
        let session = URLSession(configuration: .ephemeral, delegate: NoRedirect(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }
        let (data, response) = try await session.upload(for: request, from: body)
        guard let http = response as? HTTPURLResponse else { throw Failure.rejected }
        return (http.statusCode, data)
    }
}

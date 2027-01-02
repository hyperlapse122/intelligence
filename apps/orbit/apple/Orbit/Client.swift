import Foundation
import CryptoKit
import Security

typealias Object = [String: Any]
enum Problem: Error { case denied, restricted, conflict, invalid, storage, offline }

func captureDescriptionError(_ note: String, required: Bool) -> String? {
    let trimmed = note.trimmingCharacters(in: .whitespacesAndNewlines)
    if trimmed.unicodeScalars.count > 2048 { return "설명을 2,048자 이내로 줄여 주세요." }
    if required && trimmed.isEmpty { return "검색에 사용할 설명을 입력하세요." }
    return nil
}

struct Session: Codable {
    let endpoint: URL
    let person, device, token: String
    let key: Data
    static func endpoint(_ address: String) throws -> URL {
        guard var c = URLComponents(string: address), c.scheme?.lowercased() == "https",
              c.host?.isEmpty == false, c.user == nil, c.password == nil,
              c.query == nil, c.fragment == nil, ["", "/"].contains(c.path)
        else { throw Problem.invalid }
        c.path = "/native"
        guard let url = c.url else { throw Problem.invalid }
        return url
    }
    static var query: Object {
        [kSecClass as String: kSecClassGenericPassword,
         kSecAttrService as String: "io.intelligence.orbit",
         kSecAttrAccount as String: "session",
         kSecUseDataProtectionKeychain as String: true]
    }
    static func load() throws -> Session? {
        var q = query
        q[kSecReturnData as String] = true
        var value: CFTypeRef?
        let status = SecItemCopyMatching(q as CFDictionary, &value)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let bytes = value as? Data else { throw Problem.storage }
        return try JSONDecoder().decode(Self.self, from: bytes)
    }
    func save() throws {
        var q = Self.query
        q[kSecValueData as String] = try JSONEncoder().encode(self)
        q[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        guard SecItemAdd(q as CFDictionary, nil) == errSecSuccess else { throw Problem.storage }
    }
    static func erase() throws {
        let status = SecItemDelete(query as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw Problem.storage }
    }
    var folder: URL {
        URL.applicationSupportDirectory.appendingPathComponent(key.prefix(16).map { String(format:"%02x",$0) }.joined().utf8.sha)
    }
    func location(_ team: String?) -> URL {
        folder.appendingPathComponent((team.map { "team:" + $0 } ?? "personal").utf8.sha)
    }
    func read(_ team: String?) throws -> Draft? {
        let path = location(team)
        guard FileManager.default.fileExists(atPath: path.path) else { return nil }
        let box = try AES.GCM.SealedBox(combined: Data(contentsOf: path))
        let bytes = try AES.GCM.open(box, using: SymmetricKey(data:key), authenticating: Data(path.lastPathComponent.utf8))
        return try JSONDecoder().decode(Draft.self, from: bytes)
    }
    func write(_ draft: Draft, _ team: String?) throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let path = location(team)
        let box = try AES.GCM.seal(JSONEncoder().encode(draft), using: SymmetricKey(data:key), authenticating: Data(path.lastPathComponent.utf8))
        guard let bytes = box.combined else { throw Problem.storage }
        try bytes.write(to: path, options: .atomic)
    }
}

extension String.UTF8View {
    var sha: String { SHA256.hash(data: Data(self)).map { String(format:"%02x",$0) }.joined() }
}
func requestID() -> String { UUID().uuidString.lowercased().replacingOccurrences(of: "-", with: "") }
struct Draft: Codable {
    var revision, text: String
    var request: String?
    var base: String?

    mutating func edit(_ value: String) {
        if request == nil { base = text }
        request = requestID()
        text = value
    }
    static let limit = 4096
    var tooLong: Bool { text.unicodeScalars.count > Self.limit }

    var payload: Object {
        var result: Object = ["revision":revision,"draft":text,"request_id":request ?? ""]
        if let base { result["base_draft"] = base }
        return result
    }
    mutating func accept(_ response: Object) throws {
        guard let next = response["revision"] as? String else { throw Problem.invalid }
        revision = next
        text = response["draft"] as? String ?? text
        request = nil
        base = nil
    }
    func conflicts(_ remote: Draft) -> Bool {
        request != nil && revision != remote.revision && text != remote.text
    }
}
final class Transport: NSObject, URLSessionTaskDelegate {
    func urlSession(_ session: URLSession, task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
        completionHandler: @escaping @Sendable (URLRequest?) -> Void) { completionHandler(nil) }

    static func post(_ url: URL, _ body: Object, token: String? = nil) async throws -> Object {
        var r = URLRequest(url:url, timeoutInterval:18)
        r.httpMethod = "POST"
        r.setValue("application/json", forHTTPHeaderField:"Content-Type")
        if let token { r.setValue("Bearer " + token, forHTTPHeaderField:"Authorization") }
        r.httpBody = try JSONSerialization.data(withJSONObject: body)
        let config = URLSessionConfiguration.ephemeral
        config.httpShouldSetCookies = false
        config.urlCache = nil
        config.urlCredentialStorage = nil
        let session = URLSession(configuration:config, delegate:Transport(), delegateQueue:nil)
        defer { session.invalidateAndCancel() }
        let (data, response) = try await session.data(for:r)
        return try decode((response as? HTTPURLResponse)?.statusCode ?? 0, data, body, token)
    }

    static func decode(_ status: Int, _ data: Data, _ body: Object, _ token: String?) throws -> Object {
        switch status {
        case 403 where !["sync","delta"].contains(body["action"] as? String ?? "") && token != nil: throw Problem.restricted
        case 401,403: throw Problem.denied
        case 409: throw Problem.conflict
        case 200...299:
            guard let value = try JSONSerialization.jsonObject(with:data) as? Object else { throw Problem.invalid }
            return value
        default: throw Problem.invalid
        }
    }
}

func canReviseResearch(_ plan: Object) -> Bool {
    if let allowed = plan["can_revise"] as? Bool { return allowed }
    if let deadline = plan["deadline"] as? Double, deadline <= Date().timeIntervalSince1970 { return false }
    guard let status = plan["status"] as? String,
          let spent = plan["spent"] as? Int, let budget = plan["budget"] as? Int else { return false }
    return !["expired", "cancelled", "exhausted"].contains(status) && spent < budget
}

func goalAnswer(_ response: Object) -> String? {
    guard var results = response["results"] as? Object, !results.isEmpty else { return nil }
    var lines = [String]()
    if var reason = results["reason"] as? Object, let answer = reason["answer"] as? String {
        if !answer.isEmpty { lines.append(answer) }
        reason.removeValue(forKey:"answer")
        results["reason"] = reason.isEmpty ? nil : reason
    }
    if !results.isEmpty,
       let data = try? JSONSerialization.data(withJSONObject:results,options:[.prettyPrinted,.sortedKeys,.withoutEscapingSlashes]) {
        lines.append("근거 및 단계별 결과\n" + String(decoding:data,as:UTF8.self))
    }
    return lines.isEmpty ? nil : lines.joined(separator:"\n\n")
}

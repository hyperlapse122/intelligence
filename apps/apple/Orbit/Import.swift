import SwiftUI
import PhotosUI
import UniformTypeIdentifiers

struct Attachment {
    static let limit = 640 * 1024
    let name, mime: String
    let bytes: Data
    let requiresDescription: Bool

    init(_ data: Data, name: String, type: UTType) throws {
        guard !data.isEmpty, data.count <= Self.limit else { throw Problem.invalid }
        self.name = name
        mime = type.preferredMIMEType ?? "application/octet-stream"
        bytes = data
        let prefix = String(decoding: data.prefix(8192), as: UTF8.self).unicodeScalars.prefix(2048)
        requiresDescription = !mime.hasPrefix("text/") || prefix.allSatisfy {
            CharacterSet.whitespacesAndNewlines.contains($0)
        }
    }

    static func read(_ url: URL) throws -> Attachment {
        let granted = url.startAccessingSecurityScopedResource()
        defer { if granted { url.stopAccessingSecurityScopedResource() } }
        let handle = try FileHandle(forReadingFrom:url)
        defer { try? handle.close() }
        let data = try handle.read(upToCount:limit + 1) ?? Data()
        return try Attachment(data,name:url.lastPathComponent,type:UTType(filenameExtension:url.pathExtension) ?? .data)
    }
}

struct ImportView: View {
    let store: Store
    @State private var photo: PhotosPickerItem?
    @State private var file: Attachment?
    @State private var types: [UTType] = [.data]
    @State private var choosing = false
    @State private var note = ""
    @State private var id = requestID()
    @State private var feedback = ""
    @State private var reading = false

    var body: some View {
        Form {
            Section {
                Button { types = [.data]; choosing = true } label: { Label("파일 선택",systemImage:"doc") }
                PhotosPicker(selection:$photo,matching:.images,preferredItemEncoding:.current) {
                    Label("사진 선택",systemImage:"photo")
                }
                Button { types = [.audio]; choosing = true } label: { Label("오디오 선택",systemImage:"waveform") }
            } footer: { Text("파일 한 개를 선택하세요. 최대 크기는 640 KiB입니다.") }
            if reading { ProgressView("자료를 읽는 중") }
            if let file {
                Section("선택한 자료") {
                    Text(file.name).font(.headline)
                    Text(file.bytes.count.formatted(.byteCount(style:.file))).foregroundStyle(.secondary)
                    TextField("자료 설명",text:$note,axis:.vertical).lineLimit(2...6)
                        .onChange(of:note) { _,_ in id = requestID() }
                    let error = captureDescriptionError(note, required: file.requiresDescription)
                    if let error { Text(error).font(.footnote) }
                    Button("개인 공간으로 보내기") { send(file) }
                        .buttonStyle(.borderedProminent)
                        .disabled(error != nil)
                    Button("선택 취소",role:.cancel) { self.file = nil; feedback = ""; note = "" }
                }
            }
            if !feedback.isEmpty { Text(feedback) }
        }.formStyle(.grouped).disabled(reading)
        .fileImporter(isPresented:$choosing,allowedContentTypes:types) { result in
            switch result {
            case .success(let url):
                load { try await Task.detached { try Attachment.read(url) }.value }
            case .failure: feedback = "파일을 열 수 없습니다. 다른 파일을 선택해 주세요."
            }
        }
        .onChange(of:photo) { _, item in
            guard let item else { return }
            load {
                guard let bytes = try await item.loadTransferable(type:Data.self) else { throw Problem.invalid }
                let type = item.supportedContentTypes.first { $0.conforms(to:.image) } ?? .image
                return try Attachment(bytes,name:"photo." + (type.preferredFilenameExtension ?? "img"),type:type)
            }
        }
    }

    private func load(_ operation: @escaping () async throws -> Attachment) {
        file = nil
        feedback = ""
        reading = true
        id = requestID()
        Task { @MainActor in
            defer { reading = false; photo = nil }
            do { file = try await operation() }
            catch { feedback = "자료를 읽지 못했습니다. 비어 있지 않은 640 KiB 이하의 파일을 선택해 주세요." }
        }
    }

    private func send(_ attachment: Attachment) {
        let scope = store.generation
        let payload: Object = ["request_id":id,"description":note.trimmingCharacters(in:.whitespacesAndNewlines),"name":attachment.name,
                               "mime":attachment.mime,"data":attachment.bytes.base64EncodedString()]
        Task { @MainActor in
            guard store.online, store.generation == scope, store.team == nil else { return }
            await store.perform {
                let response = try await store.call("capture",payload)
                guard response["id"] is String else { throw Problem.invalid }
                file = nil
                note = ""
                feedback = "개인 공간에 자료를 보냈습니다."
            }
        }
    }
}

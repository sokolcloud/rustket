import RustketCore

@testable import RustketKit

extension AccountCalls {
    // For a fake that knows no files.
    func takeCutUploads() async throws -> [CutUpload] { [] }
    func uploadsSummary() -> UploadsSummary {
        UploadsSummary(active: 0, sent: 0, total: 0, failures: 0, lastFailure: nil)
    }

    /// By the thread itself.
    func openRoom(_ chat: Chat, observer: any RoomObserver) async throws -> any RoomCalls {
        try await openRoom(chat, by: nil, observer: observer)
    }
}

extension RoomCalls {
    func sendFile(_ file: FileToSend, _ options: FileOptions) async throws -> String { throw FfiError.UnknownRoom }
    func uploads() -> [UploadRow] { [] }
    func cancelUpload(_ id: String) async throws {}
    func retryUpload(_ id: String) async throws {}
    func discardUpload(_ id: String) {}

    /// Into the room or the thread alone.
    func send(_ text: String, quoting: [String], id: String?) async throws -> String {
        try await send(text, quoting: quoting, alsoToRoom: false, onlyEncrypted: false, id: id)
    }
}

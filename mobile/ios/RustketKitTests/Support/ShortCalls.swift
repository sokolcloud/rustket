import RustketCore

@testable import RustketKit

extension AccountCalls {
    /// By the thread itself.
    func openRoom(_ chat: Chat, observer: any RoomObserver) async throws -> any RoomCalls {
        try await openRoom(chat, by: nil, observer: observer)
    }
}

extension RoomCalls {
    /// Into the room or the thread alone.
    func send(_ text: String, quoting: [String], id: String?) async throws -> String {
        try await send(text, quoting: quoting, alsoToRoom: false, id: id)
    }
}

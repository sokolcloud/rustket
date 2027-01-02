import RustketCore

@testable import RustketKit

/// Taps of tests that are not about the lock: none stood there.
extension ComposerModel {
    func send(_ text: String, base: UInt64, seen: [String]?) {
        send(text, base: base, seen: seen, onlyEncrypted: false)
    }
}

extension MessageEdit {
    func send(_ text: String, base: UInt64, seen: [String]?) {
        send(text, base: base, seen: seen, onlyEncrypted: false)
    }
}

extension FieldLink {
    func sent(_ text: String, base: UInt64, seen: [String]?) {
        sent(text, base: base, seen: seen, onlyEncrypted: false)
    }
}

extension SendCall {
    static func retry(
        _ id: String, on room: any RoomCalls
    ) async throws -> (before: TimelineSnapshot, after: TimelineSnapshot)? {
        try await retry(id, onlyEncrypted: false, on: room)
    }
}

extension RoomExit {
    func retry(_ id: String) { retry(id, onlyEncrypted: false) }
}

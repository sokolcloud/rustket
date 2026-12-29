import Foundation
import RustketCore

/// What `FakeRoom` answers to an edit.
final class FakeEdits: @unchecked Sendable {
    struct Save: Equatable, Sendable {
        let message: String
        let text: String
        let base: String?
    }

    private let lock = NSLock()
    private var sourceAnswer: (@Sendable (_ message: String) async throws -> String)?
    private var saveAnswer: (@Sendable (_ save: Save) async throws -> Void)?
    private var made: [Save] = []

    /// Also those that were refused.
    var saves: [Save] { lock.withLock { made } }

    /// Without an answer a message has the text "old".
    func onSource(_ answer: @escaping @Sendable (_ message: String) async throws -> String) {
        lock.withLock { sourceAnswer = answer }
    }

    /// Without an answer each is done.
    func onSave(_ answer: @escaping @Sendable (_ save: Save) async throws -> Void) {
        lock.withLock { saveAnswer = answer }
    }

    /// Each save waits at the gate, and then ends so.
    func hold(_ error: (any Error)? = nil) -> Gate {
        let gate = Gate()
        onSave { _ in
            await gate.pass()
            if let error { throw error }
        }
        return gate
    }

    func fail(_ error: any Error) { onSave { _ in throw error } }

    func source(of message: String) async throws -> String {
        try await lock.withLock { sourceAnswer }?(message) ?? "old"
    }

    func save(_ message: String, _ text: String, base: String?) async throws {
        let save = Save(message: message, text: text, base: base)
        let answer = lock.withLock {
            made.append(save)
            return saveAnswer
        }
        try await answer?(save)
    }
}

extension FakeEdits: CustomReflectable {
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

extension FakeEdits.Save: CustomStringConvertible {
    var description: String { "a save" }
}

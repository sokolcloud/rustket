import Foundation

/// A file that has its name only when it is finished.
enum NewFile {
    typealias Facts = (type: String, width: Int, height: Int)

    /// `make` fills the file, which is there and empty, and says what it is. Nil or an error: it is deleted.
    static func put(
        into folder: URL, _ ending: String, name: String = UUID().uuidString, _ make: (URL) async throws -> Facts?
    ) async throws -> CleanFile? {
        let (new, done) = try begin(folder, ending, name)
        // After the move there is none.
        defer { try? FileManager.default.removeItem(at: new) }
        guard let facts = try await make(new) else { return nil }
        try Task.checkCancellation()
        return try finish(new, done, ending, facts)
    }

    static func put(
        into folder: URL, _ ending: String, name: String = UUID().uuidString, _ make: (URL) throws -> Facts?
    ) throws -> CleanFile? {
        let (new, done) = try begin(folder, ending, name)
        defer { try? FileManager.default.removeItem(at: new) }
        guard let facts = try make(new) else { return nil }
        return try finish(new, done, ending, facts)
    }

    /// Fills a file with work that does not end at once when it is told to: who is cancelled does not wait for it, and
    /// what it has written by then is deleted at its end.
    static func fill(
        _ file: URL, _ work: @escaping @Sendable (_ isStopped: @escaping @Sendable () -> Bool) async throws -> Void
    ) async throws {
        let answer = Answer<Void>()
        Task.detached(priority: Task.currentPriority) {
            let result: Result<Void, any Error>
            do {
                result = .success(try await work { answer.isGiven })
            } catch {
                result = .failure(error)
            }
            if !answer.give(result) { try? FileManager.default.removeItem(at: file) }
        }
        try await answer.value()
    }

    /// The first says that it is not finished, for whoever sweeps the folder after a process that ended.
    private static func begin(_ folder: URL, _ ending: String, _ name: String) throws -> (new: URL, done: URL) {
        let new = folder.appendingPathComponent("\(name).new.\(ending)")
        do {
            // Whose file ever stands there already, it is not written over.
            try Data().write(to: new, options: .withoutOverwriting)
        } catch {
            throw PlaceError(error) == .noRoom ? PlaceError.noRoom : .noFolder
        }
        return (new, folder.appendingPathComponent("\(name).\(ending)"))
    }

    private static func finish(_ new: URL, _ done: URL, _ ending: String, _ facts: Facts) throws -> CleanFile {
        try FileManager.default.moveItem(at: new, to: done)
        return CleanFile(
            url: done, type: facts.type, fileExtension: ending, width: facts.width, height: facts.height)
    }
}

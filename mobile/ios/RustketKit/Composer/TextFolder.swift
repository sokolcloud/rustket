import Foundation

/// The files with what was typed, one for each workspace. `TextStore` asks for one thing after the other.
protocol TextFiles: Sendable {
    /// Nil: there is no file. `BrokenTexts`: what it held cannot be understood, and it is out of the way.
    func read(_ server: String) async throws -> KeptTexts?
    /// Writes what is the newest when the bytes go to the disk, and gives it back. Nil: nothing may be written.
    func write(_ server: String, _ latest: LatestTexts) async throws -> LatestTexts.Value?
    /// With what is left of a broken one.
    func delete(_ server: String) async throws
    /// Of workspaces that are not `known` any more, and what is too old.
    func sweep(known: Set<String>, now: Date) async throws
}

struct BrokenTexts: Error {
    /// `ErrorName` of the reason.
    let why: String
}

/// What a write takes at the last moment, from any thread: a text that may not be written any more is not in it.
final class LatestTexts: @unchecked Sendable {
    struct Value: Sendable, Unprinted {
        let texts: KeptTexts
        let revision: Int
        fileprivate let bans: Int
    }

    private let lock = NSLock()
    private var texts: KeptTexts?
    private var revision = 0
    private var bans = 0

    var value: Value? { lock.withLock { texts.map { Value(texts: $0, revision: revision, bans: bans) } } }

    /// `isBan`: something of what was here before must not be written.
    func set(_ texts: KeptTexts?, revision: Int, isBan: Bool) {
        lock.withLock {
            (self.texts, self.revision) = (texts, revision)
            if isBan || texts == nil { bans += 1 }
        }
    }

    func allows(_ value: Value) -> Bool { lock.withLock { bans == value.bans } }
}

extension LatestTexts: CustomReflectable {
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// A folder of the app that only this process writes to.
actor TextFolder: TextFiles {
    /// How long a broken file is kept, for whoever may be able to read it.
    private static let keepsBroken: TimeInterval = 30 * 24 * 3600

    private let folder: URL

    init(_ folder: URL) { self.folder = folder }

    private enum Kind: String, CaseIterable {
        case texts = "json"
        /// One that is being written.
        case new
        case broken
    }

    /// The id is the core's own, but it stands in a file that a person can edit.
    private static func name(_ server: String) -> String {
        server.addingPercentEncoding(withAllowedCharacters: .alphanumerics.union(CharacterSet(charactersIn: "-_")))
            ?? "_"
    }

    private func file(_ server: String, _ kind: Kind) -> URL {
        folder.appendingPathComponent("\(Self.name(server)).\(kind.rawValue)")
    }

    func read(_ server: String) throws -> KeptTexts? {
        let data: Data
        do {
            data = try Data(contentsOf: file(server, .texts))
        } catch let error as CocoaError where error.code == .fileReadNoSuchFile || error.code == .fileNoSuchFile {
            return nil
        }
        do {
            return try KeptTexts(decoding: data)
        } catch {
            let broken = file(server, .broken)
            try move(file(server, .texts), to: broken)
            // Its days count from now.
            try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: broken.path)
            throw BrokenTexts(why: ErrorName.of(error))
        }
    }

    func write(_ server: String, _ latest: LatestTexts) throws -> LatestTexts.Value? {
        let new = file(server, .new)
        // After the move there is none.
        defer { try? FileManager.default.removeItem(at: new) }
        while let value = latest.value {
            guard let data = try value.texts.encoded() else {
                try remove(file(server, .texts))
                return value
            }
            try put(data, new)
            guard latest.allows(value) else { continue }
            try move(new, to: file(server, .texts))
            return value
        }
        return nil
    }

    func delete(_ server: String) throws {
        for kind in Kind.allCases { try remove(file(server, kind)) }
    }

    func sweep(known: Set<String>, now: Date) throws {
        let names = Set(known.map(Self.name))
        let files = try FileManager.default.contentsOfDirectory(
            at: folder, includingPropertiesForKeys: [.contentModificationDateKey])
        for file in files {
            guard let kind = Kind(rawValue: file.pathExtension) else { continue }
            // A core that knows no workspace may have lost its configuration.
            let isUnknown = !known.isEmpty && !names.contains(file.deletingPathExtension().lastPathComponent)
            let changed = try? file.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate
            let isOld = kind == .broken && changed.map { now.timeIntervalSince($0) > Self.keepsBroken } ?? false
            // Of a process that ended while it wrote.
            if isUnknown || isOld || kind == .new { try remove(file) }
        }
    }

    /// Readable once the phone was unlocked after its start: a write can come when it is just locked.
    private func put(_ data: Data, _ file: URL) throws {
        #if os(iOS)
            try data.write(to: file, options: .completeFileProtectionUntilFirstUserAuthentication)
        #else
            try data.write(to: file)
        #endif
        // Before the move, or a phone that goes out may find an empty file under the old name.
        let handle = try FileHandle(forWritingTo: file)
        defer { try? handle.close() }
        try handle.synchronize()
    }

    /// In one step, over a file that is there.
    private func move(_ from: URL, to: URL) throws {
        guard rename(from.path, to.path) == 0 else { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
    }

    private func remove(_ file: URL) throws {
        guard unlink(file.path) != 0, errno != ENOENT else { return }
        throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
    }
}

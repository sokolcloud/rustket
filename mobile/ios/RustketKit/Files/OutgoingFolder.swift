import Foundation
import RustketCore

/// Makes a copy of a picture or a film without the place where it was made. `file` stays as it is; the copy goes into
/// `folder`, which is there. `progress`, 0 to 1, may be called on any thread and begin again. It throws `FilePlaceError`,
/// or `CancellationError` once its task is cancelled.
public typealias FileCleaner =
    @Sendable (_ file: URL, _ folder: URL, _ progress: @escaping @Sendable (Double) -> Void) async throws -> CleanedFile

public struct CleanedFile: Sendable, Unprinted {
    let url: URL
    let type: String
    let ending: String
    let width: Int
    let height: Int

    /// `ending`: without the dot. The sides are as the picture is shown.
    public init(url: URL, type: String, ending: String, width: Int, height: Int) {
        (self.url, self.type, self.ending, self.width, self.height) = (url, type, ending, width, height)
    }
}

public enum FilePlaceError: Error, Sendable {
    /// It is no picture and no film that the system can read.
    case unreadable
    /// The place could not be taken out.
    case unclean
    /// The disk is full.
    case noRoom
}

/// Why a file cannot be sent.
enum FileProblem: Error, Equatable, Sendable {
    case unreadable, unclean, noRoom, empty
    case tooLarge(max: UInt64)

    init(_ error: FilePlaceError) {
        self =
            switch error {
            case .unreadable: .unreadable
            case .unclean: .unclean
            case .noRoom: .noRoom
            }
    }

    /// `size`: how one is written.
    func text(size: (UInt64) -> String?) -> LocalizedText {
        switch self {
        case .unreadable: L10n.mobile_send_files_read_failed
        case .unclean: L10n.mobile_send_files_unclean
        case .noRoom: L10n.mobile_send_files_no_room
        case .empty: L10n.room_composer_upload_empty
        case .tooLarge(let max):
            size(max).map { L10n.room_composer_upload_too_large(max: $0) } ?? L10n.mobile_refusal_file_too_large
        }
    }
}

/// A file of ours that is ready to be sent, or to be cleaned, in a folder of its own.
struct StagedFile: Equatable, Sendable, Unprinted {
    let folder: URL
    let url: URL
    let name: String
    /// `FileTypes.clean`.
    let type: String?
    let size: UInt64
    var sides: Sides?

    struct Sides: Equatable, Sendable {
        let width: UInt32
        let height: UInt32

        private static let most = 10_000

        /// Nil: the facade would refuse them.
        init?(_ width: Int, _ height: Int) {
            guard (1...Self.most).contains(width), (1...Self.most).contains(height) else { return nil }
            (self.width, self.height) = (UInt32(width), UInt32(height))
        }
    }
}

/// What is taken over from the system.
enum FileOrigin: Sendable, Unprinted {
    case file(URL)
    case data(Data)

    /// A file's own.
    var name: String? { if case .file(let url) = self { url.lastPathComponent } else { nil } }
}

/// The folder of the files that are to be sent.
protocol OutgoingDisk: Sendable {
    /// A copy in a folder of its own, whole or not at all. It blocks; for any thread. It throws `FileProblem`.
    func take(_ origin: FileOrigin, name: String?, type: String?, limit: UInt64) throws -> StagedFile
    /// The same file without its place, in the same folder. It throws `FileProblem` or `CancellationError`, and leaves
    /// the folder to its caller.
    func clean(
        _ file: StagedFile, by cleaner: FileCleaner?, limit: UInt64, progress: @escaping @Sendable (Double) -> Void
    ) async throws -> StagedFile
    func remove(_ folder: URL) async
    /// Those of earlier processes: the core goes on with none of their files.
    func sweep() async throws
}

/// Of a model without a disk.
struct NoOutgoing: OutgoingDisk {
    func take(_ origin: FileOrigin, name: String?, type: String?, limit: UInt64) throws -> StagedFile {
        throw FileProblem.unreadable
    }
    func clean(
        _ file: StagedFile, by cleaner: FileCleaner?, limit: UInt64, progress: @escaping @Sendable (Double) -> Void
    ) async throws -> StagedFile { throw FileProblem.unreadable }
    func remove(_ folder: URL) async {}
    func sweep() async throws {}
}

/// `<folder>/<random>/<name>`, and `<random>.new` until it is whole. The core reads a file by its path while it sends
/// it, and again for a retry.
final class OutgoingFolder: OutgoingDisk, @unchecked Sendable {
    /// So much stays free on the disk.
    static let reserve: UInt64 = 256 << 20
    private static let new = "new"

    private let folder: URL
    private let free: @Sendable (URL) -> UInt64?
    private let lock = NSLock()
    /// The folders of this process.
    private var own: Set<String> = []

    /// `free`: the bytes that are left on the disk of this folder; nil: not known.
    init(_ folder: URL, free: @escaping @Sendable (URL) -> UInt64? = OutgoingFolder.free) {
        (self.folder, self.free) = (folder, free)
    }

    static func free(at folder: URL) -> UInt64? {
        let values = try? FileManager.default.attributesOfFileSystem(forPath: folder.path)
        return (values?[.systemFreeSize] as? NSNumber)?.uint64Value
    }

    func take(_ origin: FileOrigin, name: String?, type: String?, limit: UInt64) throws -> StagedFile {
        #if canImport(Darwin)
            if case .file(let url) = origin, url.startAccessingSecurityScopedResource() {
                defer { url.stopAccessingSecurityScopedResource() }
                return try taken(origin, name, type, limit)
            }
        #endif
        return try taken(origin, name, type, limit)
    }

    private func taken(_ origin: FileOrigin, _ given: String?, _ type: String?, _ limit: UInt64) throws -> StagedFile {
        let type = FileTypes.clean(type)
        var name = CopyName.of(given ?? origin.name, type: type)
        var size =
            switch origin {
            case .file(let url): try Self.size(of: url)
            case .data(let data): UInt64(data.count)
            }
        try Self.check(size, limit)
        try makeRoot()
        guard hasRoom(for: size) else { throw FileProblem.noRoom }
        let id = UUID().uuidString
        lock.withLock { _ = own.insert(id) }
        let new = folder.appendingPathComponent("\(id).\(Self.new)", isDirectory: true)
        let whole = folder.appendingPathComponent(id, isDirectory: true)
        do {
            try FileManager.default.createDirectory(at: new, withIntermediateDirectories: false)
            do {
                try Self.put(origin, new.appendingPathComponent(name))
            } catch let error as CocoaError where Self.isNameRefused(error) {
                name = CopyName.plain(name, type: type)
                try Self.put(origin, new.appendingPathComponent(name))
            }
            try Self.unlock(new.appendingPathComponent(name))
            // What was copied may be another file than the one that was looked at.
            size = try Self.size(of: new.appendingPathComponent(name))
            try Self.check(size, limit)
            try Self.protect(new.appendingPathComponent(name))
            try FileManager.default.moveItem(at: new, to: whole)
        } catch {
            for left in [new, whole] { try? FileManager.default.removeItem(at: left) }
            throw Self.problem(error)
        }
        return StagedFile(
            folder: whole, url: whole.appendingPathComponent(name), name: name, type: type, size: size)
    }

    func clean(
        _ file: StagedFile, by cleaner: FileCleaner?, limit: UInt64, progress: @escaping @Sendable (Double) -> Void
    ) async throws -> StagedFile {
        // One whose place would be sent along does not go.
        guard let cleaner else { throw FileProblem.unclean }
        // The copy was a clone, the clean one is not.
        guard hasRoom(for: file.size) else { throw FileProblem.noRoom }
        let made: CleanedFile
        do {
            made = try await cleaner(file.url, file.folder, progress)
        } catch let error as FilePlaceError {
            throw FileProblem(error)
        } catch {
            throw error is CancellationError ? error : FileProblem.unreadable
        }
        try Task.checkCancellation()
        do {
            guard made.url.deletingLastPathComponent().standardizedFileURL.path == file.folder.standardizedFileURL.path,
                made.url.lastPathComponent != file.name
            else { throw FileProblem.unclean }
            let size = try Self.size(of: made.url)
            try Self.check(size, limit)
            let type = FileTypes.clean(made.type)
            // It may have the name of the one that it was made of.
            try FileManager.default.removeItem(at: file.url)
            let name = CopyName.with(ending: made.ending, file.name)
            let url = file.folder.appendingPathComponent(name)
            try FileManager.default.moveItem(at: made.url, to: url)
            try Self.protect(url)
            return StagedFile(
                folder: file.folder, url: url, name: name, type: type, size: size,
                sides: StagedFile.Sides(made.width, made.height))
        } catch {
            throw Self.problem(error)
        }
    }

    func remove(_ folder: URL) async {
        guard folder.deletingLastPathComponent().standardizedFileURL.path == self.folder.standardizedFileURL.path
        else { return }
        try? FileManager.default.removeItem(at: folder)
        lock.withLock { _ = own.remove(folder.lastPathComponent) }
    }

    func sweep() async throws {
        guard FileManager.default.fileExists(atPath: folder.path) else { return }
        var failure: (any Error)?
        do {
            for one in try FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil) {
                let isOwn = lock.withLock { own.contains(one.deletingPathExtension().lastPathComponent) }
                // One that does not go keeps no other one here.
                do { if !isOwn { try FileManager.default.removeItem(at: one) } } catch { failure = error }
            }
        } catch {
            failure = error
        }
        if let failure { throw SharedFolder.failure(failure) }
    }

    // On the disk

    private func makeRoot() throws {
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            #if canImport(Darwin)
                var values = URLResourceValues()
                values.isExcludedFromBackup = true
                var root = folder
                try root.setResourceValues(values)
            #endif
        } catch {
            throw Self.problem(error)
        }
    }

    private func hasRoom(for size: UInt64) -> Bool {
        guard let left = free(folder) else { return true }
        return left >= Self.reserve && left - Self.reserve >= size
    }

    /// Of a regular file; a link is none.
    private static func size(of url: URL) throws -> UInt64 {
        var info = stat()
        guard url.isFileURL, lstat(url.path, &info) == 0, info.st_mode & S_IFMT == S_IFREG else {
            throw FileProblem.unreadable
        }
        return UInt64(max(0, info.st_size))
    }

    private static func check(_ size: UInt64, _ limit: UInt64) throws {
        guard size > 0 else { throw FileProblem.empty }
        guard size <= limit else { throw FileProblem.tooLarge(max: limit) }
    }

    /// On one disk a copy takes no room and no time.
    private static func put(_ origin: FileOrigin, _ copy: URL) throws {
        switch origin {
        case .file(let url): try FileManager.default.copyItem(at: url, to: copy)
        case .data(let data): try data.write(to: copy, options: .withoutOverwriting)
        }
    }

    private static func isNameRefused(_ error: CocoaError) -> Bool {
        if error.code == .fileWriteInvalidFileName { return true }
        guard let cause = error.userInfo[NSUnderlyingErrorKey] as? NSError, cause.domain == NSPOSIXErrorDomain else {
            return false
        }
        return [ENAMETOOLONG, EILSEQ, EINVAL].contains(Int32(cause.code))
    }

    /// A file that is locked for changes gives its copy the same lock, and that could not be deleted.
    private static func unlock(_ file: URL) throws {
        #if canImport(Darwin)
            guard lchflags(file.path, 0) == 0 else { throw FileProblem.unreadable }
        #endif
    }

    /// Readable once the phone was unlocked after its start: an upload goes on when it is locked.
    private static func protect(_ file: URL) throws {
        #if os(iOS)
            try FileManager.default.setAttributes(
                [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication], ofItemAtPath: file.path)
        #endif
    }

    /// The system's error has the path in it.
    private static func problem(_ error: any Error) -> any Error {
        if error is FileProblem || error is CancellationError { return error }
        return SharedFolder.failure(error) == .Storage(failure: .full) ? FileProblem.noRoom : FileProblem.unreadable
    }
}

extension OutgoingFolder: CustomReflectable {
    var customMirror: Mirror { Mirror(self, children: [:]) }
}

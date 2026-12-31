import Foundation

#if canImport(ImageIO) && canImport(AVFoundation)
    /// Takes the place where a photo or a film was taken out of a copy, before it is sent. For what a person chooses
    /// from the photos, takes or pastes; a file from "Files" goes out as it is, and does not come here.
    /// What it gives has gone through our own reading of its bytes and through the system's.
    public enum PhotoPlace {
        /// A new file in `folder`, whole or not at all; `file` is never changed. What it is is told by its bytes.
        /// Throws `PlaceError`, or `CancellationError` when its task is cancelled. `progress`, from 0 to 1 and on any
        /// thread, is told of films alone, and begins again for one that has to be written a second time.
        public static func clean(
            _ file: URL, into folder: URL, progress: @escaping @Sendable (Double) -> Void = { _ in }
        ) async throws -> CleanFile {
            try Task.checkCancellation()
            let head: Data
            do {
                let handle = try FileHandle(forReadingFrom: file)
                defer { try? handle.close() }
                head = try handle.read(upToCount: MediaKind.headLength) ?? Data()
            } catch {
                throw PlaceError.unreadable
            }
            do {
                switch MediaKind(head: head) {
                case .picture: return try await inLine { try picture(file, into: folder, $0) }
                case .film(let isQuickTime):
                    return try await film(file, into: folder, isQuickTime: isQuickTime, progress)
                }
            } catch {
                // An export that is stopped ends with an error of its own.
                throw Task.isCancelled ? CancellationError() : PlaceError(error)
            }
        }

        // Pictures

        /// One after the other: the largest that is made anew takes 500 MB for half a second.
        private static let line = DispatchQueue(label: "rustket.photo-place", qos: .userInitiated)

        private static func inLine<Value: Sendable>(
            _ work: @escaping @Sendable (StopSign) throws -> Value
        ) async throws -> Value {
            let stop = StopSign()
            return try await withTaskCancellationHandler {
                try await withCheckedThrowingContinuation { done in
                    line.async { done.resume(with: Result { try autoreleasepool { try work(stop) } }) }
                }
            } onCancel: {
                stop.raise()
            }
        }

        private static func picture(_ file: URL, into folder: URL, _ stop: StopSign) throws -> CleanFile {
            try stop.check()
            guard let data = try? Data(contentsOf: file, options: .mappedIfSafe), let old = SystemPicture(data) else {
                throw PlaceError.unreadable
            }
            if let walk = PlaceWalk(data, notes: old.notes) {
                if let made = try put(walk, of: old, notes: old.notes, into: folder, stop) { return made }
            } else if old.isHEIF, let copy = old.copied() {
                let made = try put(nil, of: old, notes: old.notes, into: folder, stop) {
                    try $0.write(contentsOf: copy)
                }
                if let made { return made }
            }
            try stop.check()
            // Upright now, and without what the system writes beside the pixels.
            let notes = PictureNotes(date: old.notes.date)
            guard let new = old.compressed(), let walk = PlaceWalk(new, notes: notes),
                let made = try put(walk, of: old, notes: notes, into: folder, stop)
            else { throw PlaceError.unclean }
            return made
        }

        private static func put(
            _ walk: PlaceWalk, of old: SystemPicture, notes: PictureNotes, into folder: URL, _ stop: StopSign
        ) throws -> CleanFile? {
            try put(walk.kind, of: old, notes: notes, into: folder, stop) { try walk.write(to: $0) }
        }

        /// `kind` is nil for a HEIC. Nil: the file has not passed.
        private static func put(
            _ kind: PlaceWalk.Kind?, of old: SystemPicture, notes: PictureNotes, into folder: URL, _ stop: StopSign,
            _ write: (FileHandle) throws -> Void
        ) throws -> CleanFile? {
            try NewFile.put(into: folder, kind?.fileExtension ?? "heic") { url in
                try Data().write(to: url, options: .withoutOverwriting)
                let handle = try FileHandle(forWritingTo: url)
                defer { try? handle.close() }
                try write(handle)
                try stop.check()
                let data = try Data(contentsOf: url, options: .mappedIfSafe)
                guard passes(data, as: kind, like: old, notes: notes) else { return nil }
                return (kind?.type ?? "image/heic", old.shown.width, old.shown.height)
            }
        }

        /// Whether a finished file, read again, holds the picture that it should and names no place: by our own
        /// reading and by the system's.
        static func passes(
            _ data: Data, as kind: PlaceWalk.Kind?, like old: SystemPicture, notes: PictureNotes
        ) -> Bool {
            if let kind {
                guard let again = PlaceWalk(data), again.kind == kind, !again.isChanged else { return false }
            } else {
                guard !PlaceWords.stand(in: data) else { return false }
            }
            guard let new = SystemPicture(data), new.isHEIF == (kind == nil) else { return false }
            return new.shown == old.shown && new.notes == notes
                && !new.namesPlace(isMoving: kind != nil && kind != .jpeg)
        }

        // Films

        private static func film(
            _ file: URL, into folder: URL, isQuickTime: Bool, _ progress: @escaping @Sendable (Double) -> Void
        ) async throws -> CleanFile {
            let (whole, sides) = try await FilmExport.open(file, isQuickTime: isQuickTime)
            let ending = isQuickTime ? "mov" : "mp4"
            for isBare in [false, true] {
                let made = try await NewFile.put(into: folder, ending) { url in
                    let film = isBare ? try await FilmExport.bare(whole) : whole
                    try await FilmExport.write(film, to: url, isQuickTime: isQuickTime, progress: progress)
                    guard try FilmWalk.hasNoPlace(url) else { return nil }
                    return (isQuickTime ? "video/quicktime" : "video/mp4", sides.width, sides.height)
                }
                if let made { return made }
            }
            throw PlaceError.unclean
        }
    }

    extension PlaceWalk.Kind {
        fileprivate var type: String {
            switch self {
            case .jpeg: return "image/jpeg"
            case .png: return "image/png"
            case .gif: return "image/gif"
            case .webP: return "image/webp"
            }
        }

        fileprivate var fileExtension: String {
            switch self {
            case .jpeg: return "jpg"
            case .png: return "png"
            case .gif: return "gif"
            case .webP: return "webp"
            }
        }
    }
#endif

/// A file that has its name only when it is finished.
enum NewFile {
    typealias Facts = (type: String, width: Int, height: Int)

    /// `make` writes the file and says what it is. Nil or an error: it is deleted.
    static func put(
        into folder: URL, _ ending: String, _ make: (URL) async throws -> Facts?
    ) async throws -> CleanFile? {
        let (new, done) = names(folder, ending)
        // After the move there is none.
        defer { try? FileManager.default.removeItem(at: new) }
        guard let facts = try await make(new) else { return nil }
        try Task.checkCancellation()
        return try finish(new, done, ending, facts)
    }

    static func put(into folder: URL, _ ending: String, _ make: (URL) throws -> Facts?) throws -> CleanFile? {
        let (new, done) = names(folder, ending)
        defer { try? FileManager.default.removeItem(at: new) }
        guard let facts = try make(new) else { return nil }
        return try finish(new, done, ending, facts)
    }

    /// The first says that it is not finished, for whoever sweeps the folder after a process that ended.
    private static func names(_ folder: URL, _ ending: String) -> (new: URL, done: URL) {
        let name = UUID().uuidString
        return (
            folder.appendingPathComponent("\(name).new.\(ending)"), folder.appendingPathComponent("\(name).\(ending)")
        )
    }

    private static func finish(_ new: URL, _ done: URL, _ ending: String, _ facts: Facts) throws -> CleanFile {
        try FileManager.default.moveItem(at: new, to: done)
        return CleanFile(
            url: done, type: facts.type, fileExtension: ending, width: facts.width, height: facts.height)
    }
}

/// Tells work on another thread that nobody waits for it any more.
final class StopSign: @unchecked Sendable {
    private let lock = NSLock()
    private var isRaised = false

    var isUp: Bool { lock.withLock { isRaised } }

    func raise() { lock.withLock { isRaised = true } }

    func check() throws {
        if isUp { throw CancellationError() }
    }
}

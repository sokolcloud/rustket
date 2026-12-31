import Foundation

#if canImport(ImageIO) && canImport(AVFoundation)
    /// Takes the place where a photo or a film was taken out of a copy, before it is sent. For what a person chooses
    /// from the photos, takes or pastes; a file from "Files" goes out as it is, and does not come here.
    /// What it gives has gone through our own reading of its bytes and through the system's.
    public enum PhotoPlace {
        /// The memory that a picture may take that has to be made anew.
        public static let mostMemory = 500_000_000

        /// A new file in `folder`, whole or not at all; `file` is never changed. What it is is told by its bytes.
        /// Throws `PlaceError`, or `CancellationError` as soon as its task is cancelled: what is still written then is
        /// deleted a moment later. `mostMemory`, in bytes, makes a picture smaller that would take more; an extension
        /// has less than an app. `progress`, from 0 to 1 and on any thread, is told of films alone, and begins again
        /// for one that has to be written a second time.
        public static func clean(
            _ file: URL, into folder: URL, mostMemory: Int = mostMemory,
            progress: @escaping @Sendable (Double) -> Void = { _ in }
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
                case .picture:
                    let work = { @Sendable check in try picture(file, into: folder, within: mostMemory, check) }
                    return try await inLine(work) { try? FileManager.default.removeItem(at: $0.url) }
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

        /// Who is cancelled waits neither for its turn nor for the work. The work asks `check` from time to time;
        /// `late` gets what it has made all the same.
        static func inLine<Value: Sendable>(
            _ work: @escaping @Sendable (_ check: () throws -> Void) throws -> Value,
            late: @escaping @Sendable (Value) -> Void = { _ in }
        ) async throws -> Value {
            let answer = Answer<Value>()
            line.async {
                guard !answer.isGiven else { return }
                let result = Result { try autoreleasepool { try work(answer.check) } }
                if !answer.give(result), case .success(let made) = result { late(made) }
            }
            return try await answer.value()
        }

        static func picture(
            _ file: URL, into folder: URL, within most: Int = mostMemory, _ check: () throws -> Void
        ) throws -> CleanFile {
            try check()
            guard let data = try? Data(contentsOf: file, options: .mappedIfSafe) else { throw PlaceError.unreadable }
            // Before the system looks at it, which can cost it seconds and hundreds of megabytes.
            var hasTooManyFrames = false
            let isWalked = PlaceWalk(data, &hasTooManyFrames) != nil
            guard !hasTooManyFrames else { throw PlaceError.unclean }
            guard let old = SystemPicture(data) else { throw PlaceError.unreadable }
            if isWalked, let walk = PlaceWalk(data, notes: old.notes) {
                if let made = try put(walk, old.shown, notes: old.notes, into: folder, check) { return made }
            } else if old.isHEIF, old.isAlone, let copy = old.copied() {
                let made = try put(nil, old.shown, notes: old.notes, into: folder, check) {
                    try $0.write(contentsOf: copy)
                }
                if let made { return made }
            }
            try check()
            // Without what the system writes beside the pixels.
            guard let new = old.compressed(within: most), let walk = PlaceWalk(new.file, notes: new.notes),
                let made = try put(walk, new.shown, notes: new.notes, into: folder, check)
            else { throw PlaceError.unclean }
            return made
        }

        private static func put(
            _ walk: PlaceWalk, _ shown: (width: Int, height: Int), notes: PictureNotes, into folder: URL,
            _ check: () throws -> Void
        ) throws -> CleanFile? {
            try put(walk.kind, shown, notes: notes, into: folder, check) { try walk.write(to: $0) }
        }

        /// `kind` is nil for a HEIC. Nil: the file has not passed.
        private static func put(
            _ kind: PlaceWalk.Kind?, _ shown: (width: Int, height: Int), notes: PictureNotes, into folder: URL,
            _ check: () throws -> Void, _ write: (FileHandle) throws -> Void
        ) throws -> CleanFile? {
            try NewFile.put(into: folder, kind?.fileExtension ?? "heic") { url in
                let handle = try FileHandle(forWritingTo: url)
                defer { try? handle.close() }
                try write(handle)
                try check()
                let data = try Data(contentsOf: url, options: .mappedIfSafe)
                guard passes(data, as: kind, shown, notes: notes) else { return nil }
                return (kind?.type ?? "image/heic", shown.width, shown.height)
            }
        }

        /// Whether a finished file, read again, holds the picture that it should, with these sides as it is shown, and
        /// names no place: by our own reading and by the system's.
        static func passes(
            _ data: Data, as kind: PlaceWalk.Kind?, _ shown: (width: Int, height: Int), notes: PictureNotes
        ) -> Bool {
            if let kind {
                guard let again = PlaceWalk(data), again.kind == kind, !again.isChanged else { return false }
            } else {
                guard !PlaceWords.stand(in: data) else { return false }
            }
            guard let new = SystemPicture(data), new.isHEIF == (kind == nil), new.isAlone else { return false }
            return new.shown == shown && new.notes == notes
                && !new.namesPlace(isMoving: kind != nil && kind != .jpeg)
        }

        // Films

        private static func film(
            _ file: URL, into folder: URL, isQuickTime: Bool, _ progress: @escaping @Sendable (Double) -> Void
        ) async throws -> CleanFile {
            let (whole, sides) = try await FilmExport.open(file, isQuickTime: isQuickTime)
            let words = try await FilmExport.words(of: whole)
            let ending = isQuickTime ? "mov" : "mp4"
            for isBare in [false, true] {
                let made = try await NewFile.put(into: folder, ending) { url in
                    let film = isBare ? try await FilmExport.bare(whole) : whole
                    try await FilmExport.write(film, words, to: url, isQuickTime: isQuickTime, progress: progress)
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

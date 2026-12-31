import RustketKit
import UIKit

/// Gives the app's model what takes the place out of a photo or a film: `PhotoPlace`.
enum PlaceCleaner {
    typealias Clean =
        @Sendable (_ file: URL, _ folder: URL, _ moved: @escaping @Sendable (Double) -> Void) async throws -> CleanFile

    static let cleaner = made {
        try await PhotoPlace.clean($0, into: $1, progress: $2)
    } untilActive: {
        try await untilActive()
    }

    static func made(
        _ clean: @escaping Clean, untilActive: @escaping @Sendable () async throws -> Void
    ) -> FileCleaner {
        { file, folder, moved in
            do {
                do {
                    return CleanedFile(try await clean(file, folder, moved))
                } catch PlaceError.interrupted {
                    // The system has stopped it behind another app. Once more, when it lets it work.
                    try await untilActive()
                    return CleanedFile(try await clean(file, folder, moved))
                }
            } catch let error as PlaceError {
                throw FilePlaceError(error)
            }
        }
    }

    @MainActor
    private static func untilActive() async throws {
        while UIApplication.shared.applicationState != .active { try await Task.sleep(for: .milliseconds(200)) }
    }
}

extension CleanedFile {
    fileprivate init(_ file: CleanFile) {
        self.init(
            url: file.url, type: file.type, ending: file.fileExtension, width: file.width, height: file.height)
    }
}

extension FilePlaceError {
    init(_ error: PlaceError) {
        switch error {
        case .unreadable, .interrupted: self = .unreadable
        case .unclean: self = .unclean
        // The system empties the caches when the disk is full, and nothing is wrong with the file itself.
        case .noRoom, .noFolder: self = .noRoom
        }
    }
}

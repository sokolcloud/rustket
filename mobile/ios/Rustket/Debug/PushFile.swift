#if DEBUG
    import Foundation

    /// What became of the notifications, in a file for the walks: a line for each, once it has happened. No content and
    /// no identifier.
    @MainActor
    final class PushFile {
        static let current = LaunchOptions.current.pushLog.flatMap { PushFile($0) }

        private let file: FileHandle

        /// A second start of the app goes on in the same file.
        init?(_ url: URL) {
            if !FileManager.default.fileExists(atPath: url.path) {
                FileManager.default.createFile(atPath: url.path, contents: nil)
            }
            guard let file = try? FileHandle(forWritingTo: url), (try? file.seekToEnd()) != nil else { return nil }
            self.file = file
        }

        func write(_ line: String) { try? file.write(contentsOf: Data("\(line)\n".utf8)) }
    }
#endif

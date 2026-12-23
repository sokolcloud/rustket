import Foundation
import RustketCore

/// Directories of one test's core under the temporary directory.
struct TempDirs {
    let root: URL

    init() throws {
        root = FileManager.default.temporaryDirectory
            .appendingPathComponent("rustket-kit-\(UUID().uuidString)", isDirectory: true)
        for name in ["config", "data", "cache"] {
            try FileManager.default.createDirectory(at: directory(name), withIntermediateDirectories: true)
        }
    }

    var host: HostDirs {
        HostDirs(
            configDir: directory("config").path, dataDir: directory("data").path, cacheDir: directory("cache").path)
    }

    var configFile: URL { directory("config").appendingPathComponent("config.toml") }

    /// The core's config file, empty while there is none.
    func configText() -> String {
        (try? String(contentsOf: configFile, encoding: .utf8)) ?? ""
    }

    func remove() {
        try? FileManager.default.removeItem(at: root)
    }

    private func directory(_ name: String) -> URL {
        root.appendingPathComponent(name, isDirectory: true)
    }
}

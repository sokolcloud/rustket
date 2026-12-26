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
        try FileManager.default.createDirectory(at: texts, withIntermediateDirectories: true)
    }

    var host: HostDirs {
        HostDirs(
            configDir: directory("config").path, dataDir: directory("data").path, cacheDir: directory("cache").path)
    }

    /// Where the app keeps what was typed and not sent.
    var texts: URL { directory("data").appendingPathComponent("composer", isDirectory: true) }

    var configFile: URL { directory("config").appendingPathComponent("config.toml") }

    /// The core's config file, empty while there is none.
    func configText() -> String {
        (try? String(contentsOf: configFile, encoding: .utf8)) ?? ""
    }

    /// What the core has saved of the workspaces: its database with the journal, as bytes. Texts and ids stand in it
    /// as they are.
    func savedBytes() -> [Data] {
        savedFiles().filter { !$0.lastPathComponent.hasSuffix("-shm") }.compactMap { try? Data(contentsOf: $0) }
    }

    /// The journal goes when the core's own thread has written everything and closed the database.
    var isSaving: Bool { savedFiles().contains { $0.lastPathComponent.hasSuffix("-wal") } }

    private func savedFiles() -> [URL] {
        let files = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil)?.compactMap { $0 as? URL }
        return (files ?? []).filter { $0.lastPathComponent.hasPrefix("cache.sqlite") }
    }

    func remove() {
        try? FileManager.default.removeItem(at: root)
    }

    private func directory(_ name: String) -> URL {
        root.appendingPathComponent(name, isDirectory: true)
    }
}

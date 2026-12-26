import Foundation
import RustketCore

/// The directories the core gets.
enum HostFolders {
    /// Application Support for the configuration and the data, Caches for the cache.
    static func make() throws -> HostDirs {
        #if DEBUG
            if let root = LaunchOptions.current.root {
                return try make(
                    support: root.appendingPathComponent("support", isDirectory: true),
                    caches: root.appendingPathComponent("caches", isDirectory: true))
            }
        #endif
        let files = FileManager.default
        return try make(
            support: files.url(
                for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true),
            caches: files.url(for: .cachesDirectory, in: .userDomainMask, appropriateFor: nil, create: true))
    }

    /// Before every start of the core: it deletes the servers' directories below `offline`, never
    /// `offline` itself, so what is written there later stays out of the backup too.
    static func make(support: URL, caches: URL) throws -> HostDirs {
        let data = support.appendingPathComponent("rustket", isDirectory: true)
        let cache = caches.appendingPathComponent("rustket", isDirectory: true)
        let offline = data.appendingPathComponent("offline", isDirectory: true)
        let dirs = HostDirs(configDir: data.path, dataDir: data.path, cacheDir: cache.path)
        for folder in [offline, texts(dirs), cache] {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        }
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        for var folder in [offline, texts(dirs)] { try folder.setResourceValues(values) }
        return dirs
    }

    /// What was typed and not sent, for the app model. Not below `offline`, where the core deletes.
    static func texts(_ dirs: HostDirs) -> URL {
        URL(fileURLWithPath: dirs.dataDir, isDirectory: true).appendingPathComponent("composer", isDirectory: true)
    }
}

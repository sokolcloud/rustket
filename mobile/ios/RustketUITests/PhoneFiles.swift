import XCTest

/// "On My iPhone" of the simulator, into which a walk puts files of its own for the page "Files", and the app's folder for
/// passing files. A simulator's test reaches both through the Mac's folders.
enum PhoneFiles {
    private static let groups = "Containers/Shared/AppGroup"
    private static let apps = "Containers/Data/Application"
    private static let storage = "group.com.apple.FileProvider.LocalStorage"
    static let app = "io.github.sokolcloud.rustket"

    /// `data` of the simulator, above the folder of this test.
    private static var data: URL {
        get throws {
            let parts = URL(fileURLWithPath: NSHomeDirectory()).resolvingSymlinksInPath().pathComponents
            guard let end = parts.lastIndex(of: "Containers") else { throw Walk.Stuck(what: "no simulator's folder") }
            return URL(fileURLWithPath: NSString.path(withComponents: Array(parts[..<end])), isDirectory: true)
        }
    }

    /// The folder in `place` that belongs to `owner`.
    private static func container(_ place: String, of owner: String) throws -> URL {
        let all = try FileManager.default.contentsOfDirectory(
            at: data.appendingPathComponent(place, isDirectory: true), includingPropertiesForKeys: nil)
        for folder in all {
            let about = folder.appendingPathComponent(".com.apple.mobile_container_manager.metadata.plist")
            if NSDictionary(contentsOf: about)?["MCMMetadataIdentifier"] as? String == owner { return folder }
        }
        throw Walk.Stuck(what: "the simulator has no folder of \(owner)")
    }

    private static var folder: URL {
        get throws {
            try container(groups, of: storage).appendingPathComponent("File Provider Storage", isDirectory: true)
        }
    }

    /// Files with these contents, which go with the test.
    static func put(_ files: [String: Data], for test: XCTestCase) throws {
        let folder = try folder
        for (name, bytes) in files {
            let file = folder.appendingPathComponent(name)
            test.addTeardownBlock { try? FileManager.default.removeItem(at: file) }
            try bytes.write(to: file)
        }
    }

    /// The newest photos of the phone, the newest first: only those that every simulator comes with.
    static func photos(_ count: Int) throws -> [Data] {
        let folder = try data.appendingPathComponent("Media/DCIM/100APPLE", isDirectory: true)
        let all = try FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)
            .filter { $0.lastPathComponent.hasPrefix("IMG_") && $0.pathExtension != "AAE" }
            .sorted { $0.lastPathComponent > $1.lastPathComponent }
        return try all.prefix(count).map { try Data(contentsOf: $0) }
    }

    /// The system's folder in `tmp` for the copies that the page "Files" hands over.
    static let inbox = "\(app)-Inbox"

    /// The pictures that iOS keeps of the app for its switcher, but for these; old ones stay.
    static func kept(but before: Set<URL>) throws -> [Data] {
        try kept().subtracting(before).sorted { $0.path < $1.path }.map { try Data(contentsOf: $0) }
    }

    static func kept() throws -> Set<URL> {
        let folder = try container(apps, of: app).appendingPathComponent("Library/SplashBoard/Snapshots")
        let all = FileManager.default.enumerator(at: folder, includingPropertiesForKeys: nil)?.allObjects as? [URL]
        return Set((all ?? []).filter { $0.pathExtension == "ktx" }.map(\.standardizedFileURL))
    }

    /// What lies in the app's `tmp`, by the paths in it.
    static func passing() throws -> Set<String> {
        let folder = try container(apps, of: app).appendingPathComponent("tmp", isDirectory: true)
        return Set((FileManager.default.enumerator(atPath: folder.path)?.allObjects as? [String]) ?? [])
    }
}

/// Looks into the app's `tmp` again and again, for what is there only for a moment.
final class PassingWatch: @unchecked Sendable {
    private let lock = NSLock()
    private var all: Set<String> = []
    private var isOver = false

    init() throws {
        _ = try PhoneFiles.passing()
        Thread.detachNewThread { [self] in
            while !lock.withLock({ isOver }) {
                let now = (try? PhoneFiles.passing()) ?? []
                lock.withLock { all.formUnion(now) }
                usleep(1000)
            }
        }
    }

    var seen: Set<String> { lock.withLock { all } }

    func end() { lock.withLock { isOver = true } }
}

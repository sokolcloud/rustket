import XCTest

/// What the list of a room showed in every frame. The app writes it into a file beside the pictures, which it
/// can in a simulator: its paths are the Mac's.
@MainActor
final class FrameLog {
    struct Frame: Decodable {
        struct Line: Decodable, Equatable {
            /// "m:" and the message's id, "d:" and the day, "unread:" and an id, "top", "end" or "end.note".
            let id: String
            let top: CGFloat
            let bottom: CGFloat
        }

        /// The field under the list and the keyboard, as `FrameFile` writes them.
        struct Writing: Decodable {
            let composer: [CGFloat]
            let hole: CGFloat
            let isUnderWay: Bool
            let keyboard: CGFloat
            let isFirstResponder: Bool
            let length: Int
            let selected: [Int]
            let marked: [Int]?
            /// The last steps to and from the pasteboard.
            let pastes: [String]
            let isActive: Bool
            let isInKeyWindow: Bool
            let hasAppeared: Bool
            let isInTransition: Bool
            let isPresentedOver: Bool
        }

        /// The place among all frames; those that look like the one before are left out.
        let number: Int
        let time: Double
        let movement: String
        let finger: CGFloat?
        /// Nothing of the system lies over the app and holds it.
        let isActive: Bool
        private let bounds: [CGFloat]
        /// Nil: no list was on screen.
        let lines: [Line]?
        /// Nil: the page has no field.
        let writing: Writing?

        private enum CodingKeys: String, CodingKey {
            case number, time, movement, finger, isActive, lines, writing
            case bounds = "free"
        }

        /// What nothing lies over.
        var free: ClosedRange<CGFloat>? {
            guard lines != nil, bounds.count == 2, bounds[0] <= bounds[1] else { return nil }
            return bounds[0]...bounds[1]
        }

        func line(_ id: String) -> Line? { lines?.first { $0.id == id } }

        /// At least half of the message lies where nothing covers it, or as much as half of that place: what the
        /// app takes for seen when the list is at rest or goes slowly with the finger.
        func shows(_ id: String) -> Bool {
            guard let line = line(id), let free else { return false }
            let (height, area) = (line.bottom - line.top, free.upperBound - free.lowerBound)
            let inside = min(free.upperBound, line.bottom) - max(free.lowerBound, line.top)
            return inside > 0 && (inside * 2 >= height || inside * 2 >= area)
        }

        /// Wholly where nothing covers it.
        func showsWhole(_ id: String) -> Bool {
            guard let line = line(id), let free else { return false }
            return line.top >= free.lowerBound - 1 && line.bottom <= free.upperBound + 1
        }

        var messages: [Line] { (lines ?? []).filter { $0.id.hasPrefix("m:") } }

        /// The first message that begins where nothing lies over the list.
        var uppermost: Line? { free.flatMap { free in messages.first { $0.top >= free.lowerBound - 1 } } }

        /// The message that alone fills what is seen of the list.
        var filling: Line? {
            free.flatMap { free in
                messages.first { $0.top <= free.lowerBound + 1 && $0.bottom >= free.upperBound - 1 }
            }
        }

        /// Beyond its upper or its lower end by a finger, or on the way back from there.
        var isPulled: Bool {
            guard let free, let first = lines?.first, let last = lines?.last else { return false }
            return first.id == "top" && first.top > free.lowerBound + 0.5 || last.bottom < free.upperBound - 0.5
        }
    }

    private let folder: URL
    private let name: String
    private var number = 0
    private var file: FileHandle?
    private var rest = Data()
    private var all: [Frame] = []

    init(folder: URL, name: String) {
        self.folder = folder
        self.name = name
    }

    /// The path of a new file, for the next start of the app.
    func next() -> String {
        number += 1
        try? file?.close()
        (file, rest, all) = (nil, Data(), [])
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let path = url.path
        try? FileManager.default.removeItem(atPath: path)
        return path
    }

    /// For another thread: a finger that is held keeps the walk's own.
    struct Watch: Sendable {
        let url: URL

        /// Returns once the last frame says that something of the system holds the app.
        func needInactive(timeout: TimeInterval) async throws {
            try await need("the app stays active", timeout) { $0?.isActive == false }
        }

        /// Returns once the last frame says that a finger is on the list.
        func needFinger(timeout: TimeInterval) async throws {
            try await need("no finger comes on the list", timeout) { $0?.finger != nil }
        }

        private func need(_ what: String, _ timeout: TimeInterval, _ isSo: (Frame?) -> Bool) async throws {
            let end = Date().addingTimeInterval(timeout)
            while try !isSo(last()) {
                guard Date() < end else { throw Walk.Stuck(what: what) }
                try await Task.sleep(nanoseconds: 20_000_000)
            }
        }

        /// The last line may be half written.
        private func last() throws -> Frame? {
            let lines = try Data(contentsOf: url).split(separator: UInt8(ascii: "\n"), omittingEmptySubsequences: false)
            guard let line = lines.dropLast().last else { return nil }
            return try JSONDecoder().decode(Frame.self, from: Data(line))
        }
    }

    /// Of this start's file.
    var watch: Watch { Watch(url: url) }

    private var url: URL { folder.appendingPathComponent("\(name)-\(number).jsonl") }

    private func read() {
        if file == nil { file = try? FileHandle(forReadingFrom: url) }
        guard let new = try? file?.readToEnd() else { return }
        rest.append(new)
        // The last line may be half written.
        guard let end = rest.lastIndex(of: UInt8(ascii: "\n")) else { return }
        let decoder = JSONDecoder()
        for line in rest[..<end].split(separator: UInt8(ascii: "\n")) {
            if let frame = try? decoder.decode(Frame.self, from: Data(line)) { all.append(frame) }
        }
        rest = Data(rest[rest.index(after: end)...])
    }

    /// Of now, while a list is on screen.
    var last: Frame? {
        read()
        return all.last { _ in true }.flatMap { $0.lines == nil ? nil : $0 }
    }

    /// The place of the newest frame, for `since`.
    var mark: Int {
        read()
        return max(0, all.count - 1)
    }

    /// The frames from the marked one on.
    func since(_ mark: Int) -> [Frame] {
        read()
        return Array(all[min(mark, all.count)...])
    }
}

/// What a walk says of every frame. A failure names the mock's invented messages by their ids.
extension Walk {
    /// Records every room from the next start on.
    func recordFrames() {
        frames = FrameLog(folder: folder.appendingPathComponent("frames", isDirectory: true), name: method)
    }

    var frame: FrameLog.Frame {
        get throws {
            guard let frame = frames?.last else { throw Stuck(what: "no list in the last frame") }
            return frame
        }
    }

    func seen(since mark: Int) throws -> [FrameLog.Frame] {
        let seen = frames?.since(mark) ?? []
        guard seen.count > 1 else { throw Stuck(what: "the app told no frames") }
        return seen
    }

    /// Until nothing moves and nobody moves the list; gives the mark of the last frame.
    @discardableResult
    func needRest() async throws -> Int {
        var (last, since) = (try? frame.lines, Date())
        try await need("the list does not come to rest") {
            let now = try? frame
            if now == nil || now?.lines != last || now?.movement != "none" { (last, since) = (now?.lines, Date()) }
            return Date().timeIntervalSince(since) > 0.4
        }
        return frames?.mark ?? 0
    }

    /// In every frame each line of the first one is there and has both its edges where they were, by 1 point.
    /// `tops` and `bottoms`: of these only that edge; `changed`: of these neither, nor that they are there.
    func expectStill(
        _ seen: [FrameLog.Frame], after what: String, tops: Set<String> = [], bottoms: Set<String> = [],
        changed: Set<String> = [], file: StaticString = #filePath, line: UInt = #line
    ) {
        guard let first = seen.first, let lines = first.lines, !lines.isEmpty else {
            return XCTFail("no list before \(what)", file: file, line: line)
        }
        var worst: (off: CGFloat, id: String, frame: Int) = (0, "", 0)
        for frame in seen {
            for old in lines where !changed.contains(old.id) {
                guard let new = frame.line(old.id) else {
                    // What has another edge may have moved off the screen with its free one.
                    return XCTFail(
                        "\(old.id) is not in frame \(frame.number), after \(what)", file: file, line: line)
                }
                let offs = [
                    bottoms.contains(old.id) ? 0 : abs(new.top - old.top),
                    tops.contains(old.id) ? 0 : abs(new.bottom - old.bottom),
                ]
                if let off = offs.max(), off > worst.off { worst = (off, old.id, frame.number) }
            }
        }
        XCTAssertLessThanOrEqual(
            worst.off, 1, "\(worst.id) moves in frame \(worst.frame), after \(what)", file: file, line: line)
        try? note("frames", what, "\(seen[seen.count - 1].number - first.number + 1) frames, the worst \(worst.off) pt")
    }
}

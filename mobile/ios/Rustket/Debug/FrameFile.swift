#if DEBUG
    import UIKit

    /// What the list of an open room shows, frame by frame, in a file for the walks: a line of JSON for each frame
    /// that differs from the one before it. Ids and numbers only.
    @MainActor
    final class FrameFile {
        static let current = LaunchOptions.current.frames.flatMap { FrameFile($0) }

        private struct Entry: Encodable {
            struct Line: Encodable, Equatable {
                let id: String
                let top: Double
                let bottom: Double
            }

            /// The place of the frame among all, those left out too.
            var number: Int
            var time: Double
            var offset = 0.0
            var movement = ""
            /// Nothing of the system lies over the app and holds it.
            var isActive = true
            var finger: Double?
            var free = [0.0, 0.0]
            /// From top to bottom; nil while no list is on screen.
            var lines: [Line]?

            func looks(like other: Entry) -> Bool {
                lines == other.lines && free == other.free && offset == other.offset && movement == other.movement
                    && finger == other.finger && isActive == other.isActive
            }
        }

        /// So often a frame is written that is like the one before it: the file shows that somebody still looks.
        private static let pause = 30

        private let file: FileHandle
        private var recorder: TimelineRecorder?
        private var number = 0
        private var last: Entry?

        private init?(_ url: URL) {
            guard FileManager.default.createFile(atPath: url.path, contents: nil),
                let file = try? FileHandle(forWritingTo: url)
            else { return nil }
            self.file = file
        }

        /// From now on the frames are those of this list, also while it is off the screen.
        func follow(_ controller: TimelineController) {
            recorder?.stop()
            let recorder = TimelineRecorder(controller)
            recorder.tells = { [weak self] in self?.write($0, at: $1) }
            recorder.start()
            self.recorder = recorder
        }

        private func write(_ frame: TimelineRecorder.Frame?, at time: CFTimeInterval) {
            number += 1
            var entry = Entry(number: number, time: time)
            entry.isActive = UIApplication.shared.applicationState == .active
            if let frame {
                entry.offset = Self.short(frame.offset)
                entry.movement = String(describing: frame.movement)
                entry.finger = frame.finger.map(Self.short)
                entry.free = [Self.short(frame.free.lowerBound), Self.short(frame.free.upperBound)]
                entry.lines = frame.lines.sorted { $0.value.lowerBound < $1.value.lowerBound }.map {
                    let (top, bottom) = ($0.value.lowerBound, $0.value.upperBound)
                    return Entry.Line(id: $0.key, top: Self.short(top), bottom: Self.short(bottom))
                }
            }
            if let last, entry.looks(like: last), number - last.number < Self.pause { return }
            last = entry
            guard let line = try? JSONEncoder().encode(entry) else { return }
            try? file.write(contentsOf: line + Data("\n".utf8))
        }

        private static func short(_ length: CGFloat) -> Double { (length * 1000).rounded() / 1000 }
    }
#endif

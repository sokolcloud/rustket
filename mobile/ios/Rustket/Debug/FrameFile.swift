#if DEBUG
    @testable import RustketKit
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

            struct Writing: Encodable, Equatable {
                /// From top to bottom.
                let composer: [Double]
                let hole: Double
                let isUnderWay: Bool
                /// Where the page has the keyboard's upper edge.
                let keyboard: Double
                let isFirstResponder: Bool
                /// Of the field, in UTF-16 units: how long its text is, what is selected, the word being composed.
                let length: Int
                let selected: [Int]
                let marked: [Int]?
                /// `PasteNotes`.
                let pastes: [String]
                /// The parts of `RoomOnScreen`.
                let isActive: Bool
                let isInKeyWindow: Bool
                let hasAppeared: Bool
                let isInTransition: Bool
                let isPresentedOver: Bool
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
            /// Nil: there is no field under the list.
            var writing: Writing?

            func looks(like other: Entry) -> Bool {
                lines == other.lines && free == other.free && offset == other.offset && movement == other.movement
                    && finger == other.finger && isActive == other.isActive && writing == other.writing
            }
        }

        /// So often a frame is written that is like the one before it: the file shows that somebody still looks.
        private static let pause = 30

        private let file: FileHandle
        private var recorder: TimelineRecorder?
        private var pageRecorder: WritingRecorder?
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
            pageRecorder?.stop()
            if let page = controller.parent as? WritingController {
                let recorder = WritingRecorder(page)
                recorder.tells = { [weak self, weak page] frame, time in
                    self?.write(
                        frame.flatMap { $0.hasList ? $0.list : nil },
                        frame.flatMap { frame in page.map { Self.writing($0, frame) } }, at: time)
                }
                recorder.start()
                pageRecorder = recorder
                return
            }
            let recorder = TimelineRecorder(controller)
            recorder.tells = { [weak self] in self?.write($0, at: $1) }
            recorder.start()
            self.recorder = recorder
        }

        private func write(_ frame: TimelineRecorder.Frame?, _ writing: Entry.Writing? = nil, at time: CFTimeInterval) {
            number += 1
            var entry = Entry(number: number, time: time)
            entry.isActive = UIApplication.shared.applicationState == .active
            entry.writing = writing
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

        private static func writing(_ page: WritingController, _ frame: WritingRecorder.Frame) -> Entry.Writing {
            let field = page.field
            let place = page.timeline?.witness.told
            return Entry.Writing(
                composer: [short(frame.composer.lowerBound), short(frame.composer.upperBound)], hole: short(frame.hole),
                isUnderWay: frame.isUnderWay,
                keyboard: short(page.view.convert(CGPoint(x: 0, y: page.keyboardTop), to: nil).y),
                isFirstResponder: field.isFirstResponder, length: field.textStorage.length,
                selected: [field.selectedRange.location, field.selectedRange.length],
                marked: field.markedTextRange.map {
                    [
                        field.offset(from: field.beginningOfDocument, to: $0.start),
                        field.offset(from: $0.start, to: $0.end),
                    ]
                },
                pastes: PasteNotes.steps, isActive: page.view.window?.windowScene?.activationState == .foregroundActive,
                isInKeyWindow: place?.isInKeyWindow ?? false, hasAppeared: place?.hasAppeared ?? false,
                isInTransition: place?.isInTransition ?? false, isPresentedOver: place?.isPresentedOver ?? false)
        }

        private static func short(_ length: CGFloat) -> Double { (length * 1000).rounded() / 1000 }
    }
#endif

import AVFoundation
import AVKit
import QuickLook
import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Files of messages in the app's room, with the phone's own sound.
@MainActor
class FileTestCase: ViewerTestCase {
    private let phone = PhoneSound()
    override var sound: (any SoundDriver)? { phone }

    override func tearDown() async throws {
        (RowView.heard, FileLine.heard, FileDetails.heard) = (nil, nil, nil)
        try await super.tearDown()
        XCTAssertFalse(PhoneAudio.isTaken, "the phone's sound is given back")
    }

    func open(_ rows: [MessageRow], _ language: TextLanguage = .en, size: UIContentSizeCategory = .large) async throws {
        try await open(rows, language, size: size, more: false)
        acts = try XCTUnwrap(stage.controller).drawing.acts
    }

    /// The address of a file is "/" and its name.
    func file(
        _ id: String, _ name: String, _ media: FileMedia = .other, at ms: Int64 = 2_000_000, size: UInt64? = 1000
    ) -> MessageRow {
        Records.message(
            id, at: ms, attachments: [RowRecords.file(name: name, media: media, size: size, url: "/\(name)")])
    }

    func words(_ numbers: Range<Int>, at ms: Int64 = 1_000_000) -> [MessageRow] {
        numbers.map { Records.message("w\($0)", at: ms + Int64($0) * 1000, body: RowRecords.plain("words \($0)")) }
    }

    func give(_ name: String, _ bytes: Data, _ type: String) { files.set("/\(name)", .bytes(bytes, type)) }

    func give(mock name: String, _ type: String) throws {
        give(name, try PictureStage.file(name).bytes, type)
    }

    /// One page with a word.
    static func pdf(_ words: String = "plan") -> Data {
        UIGraphicsPDFRenderer(bounds: CGRect(x: 0, y: 0, width: 300, height: 400)).pdfData {
            $0.beginPage()
            (words as NSString).draw(at: CGPoint(x: 40, y: 40), withAttributes: nil)
        }
    }

    /// Silence of so many seconds.
    static func wav(_ seconds: Int) -> Data {
        var data = Data()
        func put(_ text: String) { data.append(contentsOf: text.utf8) }
        func put(_ number: Int, _ bytes: Int) { for i in 0..<bytes { data.append(UInt8(number >> (8 * i) & 0xFF)) } }
        let size = seconds * 8000
        put("RIFF")
        put(36 + size, 4)
        put("WAVEfmt ")
        for (number, bytes) in [(16, 4), (1, 2), (1, 2), (8000, 4), (8000, 4), (1, 2), (8, 2)] { put(number, bytes) }
        put("data")
        put(size, 4)
        data.append(Data(repeating: 128, count: size))
        return data
    }

    var copies: Int {
        let folder = files.folder.appendingPathComponent("shared")
        return (try? FileManager.default.contentsOfDirectory(atPath: folder.path).count) ?? 0
    }

    var handed: HandedFile? { model.files.handed }
    /// Taken once: a full page over the room takes the list off the window.
    private(set) var acts: TimelineActs!
    func at(_ id: String, _ number: Int = 0) -> FilePlace { FilePlace(message: id, number: number) }

    /// The one page over the room, once it stands.
    @discardableResult
    func page<Page: UIViewController>(_ type: Page.Type) async throws -> Page {
        func found() -> Page? { presented.lazy.compactMap { $0 as? Page }.first }
        try await waitUntil("the page") {
            found().map { !$0.isBeingPresented && $0.viewIfLoaded?.window != nil } ?? false
        }
        XCTAssertEqual(presented.count, 1, "one page")
        return try XCTUnwrap(found())
    }

    func waitNothing(_ what: String = "nothing is over the room") async throws {
        try await waitUntil("\(what): \(presented.count) pages") { self.handed == nil && self.presented.isEmpty }
        try await waitUntil("\(what): no copy is left") { self.copies == 0 }
        try await waitUntil("\(what): the list knows") { !self.model.reading.isUnderSomething }
    }

    /// The line of a file, seen by a finger: from the left end of its card to the right one.
    func line(_ id: String) throws -> CGRect {
        let cell = try XCTUnwrap(stage.controller?.cell("m:\(id)"), "it is not on screen")
        let frame = cell.convert(cell.bounds, to: nil)
        // Beside the avatar, within the row's margins.
        return CGRect(x: 60, y: frame.minY, width: frame.width - 72, height: frame.height)
    }

    func tap(_ id: String, at part: CGFloat = 0.5) async throws {
        let line = try line(id)
        try await TestFinger.tap(
            CGPoint(x: line.minX + line.width * part, y: line.maxY - 28), in: stage.window)
    }

    func row(_ id: String) throws -> Ear.Element {
        let list = try XCTUnwrap(stage.controller?.view)
        return try XCTUnwrap(Ear.elements(list).first { $0.id == "row.\(id)" })
    }

    func value(_ id: String) throws -> String { try row(id).object.accessibilityValue ?? "" }

    /// Every line of the list stands where it did, in each frame until now.
    func stands(_ recorder: TimelineRecorder, _ before: TimelineRecorder.Frame, _ what: String = "") {
        recorder.stop()
        XCTAssertGreaterThan(recorder.frames.count, 3, what)
        for frame in recorder.frames {
            XCTAssertEqual(frame.lines, before.lines, what)
            XCTAssertEqual(frame.offset, before.offset, what)
        }
    }
}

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
        (RowView.heard, FileLine.heard, FileDetails.heard, SoundBar.heard) = (nil, nil, nil, nil)
        try await super.tearDown()
        XCTAssertFalse(PhoneAudio.isTaken, "the phone's sound is given back")
    }

    func open(
        _ rows: [MessageRow], _ language: TextLanguage = .en, size: UIContentSizeCategory = .large,
        clock: ModelClock = .system
    ) async throws {
        try await open(rows, language, size: size, more: false, clock: clock)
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

    /// So long the finger was down.
    @discardableResult
    func tap(_ id: String, at part: CGFloat = 0.5) async throws -> Duration {
        let line = try line(id)
        return try await TestFinger.tap(
            CGPoint(x: line.minX + line.width * part, y: line.maxY - 28), in: stage.window)
    }

    func row(_ id: String) throws -> Ear.Element {
        let list = try XCTUnwrap(stage.controller?.view)
        return try XCTUnwrap(Ear.elements(list).first { $0.id == "row.\(id)" })
    }

    func value(_ id: String) throws -> String { try row(id).object.accessibilityValue ?? "" }

    /// A finger that rests on the row of a message, long enough for its menu.
    func rest(at place: CGPoint) async throws {
        try await TestFinger.tap(place, in: stage.window) { try await Task.sleep(for: .milliseconds(1200)) }
    }

    /// Words on screen in any window, as those of the system's menu.
    func labels(_ words: String) -> [UILabel] {
        func all(_ view: UIView) -> [UILabel] { (view as? UILabel).map { [$0] } ?? view.subviews.flatMap(all) }
        return UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
            .flatMap(all).filter { $0.text == words && $0.window != nil }
    }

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

/// The system takes its time before it shows a page of this kind, as it does with a document that it reads first.
@MainActor
final class LatePages {
    /// So many were asked for.
    private(set) var count = 0
    private let method: Method
    private let old: IMP

    convenience init(_ kind: UIViewController.Type, by time: Duration) {
        self.init(kind) { _ in try? await Task.sleep(for: time) }
    }

    /// `wait`: for the page of this number, from 1 on.
    init(_ kind: UIViewController.Type, until wait: @escaping @MainActor (Int) async -> Void) {
        let selector = #selector(UIViewController.present(_:animated:completion:))
        method = class_getInstanceMethod(UIViewController.self, selector)!
        old = method_getImplementation(method)
        typealias Present =
            @convention(c) (UIViewController, Selector, UIViewController, Bool, (() -> Void)?) -> Void
        let present = unsafeBitCast(old, to: Present.self)
        var held: [UIViewController] = []
        let late: @convention(block) (UIViewController, UIViewController, Bool, (() -> Void)?) -> Void = {
            [weak self] page, next, animated, done in
            MainActor.assumeIsolated {
                guard next.isKind(of: kind) else { return present(page, selector, next, animated, done) }
                // Asked once more, it is on its way already.
                guard !held.contains(next) else { return }
                held.append(next)
                self?.count += 1
                let number = held.count
                Task {
                    await wait(number)
                    present(page, selector, next, animated, done)
                }
            }
        }
        method_setImplementation(method, imp_implementationWithBlock(late))
    }

    func end() { method_setImplementation(method, old) }
}

/// The system does not hear the first words to go of a page of this kind.
@MainActor
final class DeafPages {
    /// So many it has not heard.
    private(set) var count = 0
    private let method: Method
    private let old: IMP

    init(_ kind: UIViewController.Type, for most: Int) {
        let selector = #selector(UIViewController.dismiss(animated:completion:))
        method = class_getInstanceMethod(UIViewController.self, selector)!
        old = method_getImplementation(method)
        typealias Dismiss = @convention(c) (UIViewController, Selector, Bool, (() -> Void)?) -> Void
        let dismiss = unsafeBitCast(old, to: Dismiss.self)
        let deaf: @convention(block) (UIViewController, Bool, (() -> Void)?) -> Void = {
            [weak self] page, animated, done in
            MainActor.assumeIsolated {
                if let self, self.count < most, page.presentedViewController?.isKind(of: kind) == true {
                    self.count += 1
                } else {
                    dismiss(page, selector, animated, done)
                }
            }
        }
        method_setImplementation(method, imp_implementationWithBlock(deaf))
    }

    func end() { method_setImplementation(method, old) }
}

import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The picture viewer over the app's room; the core gives files that lie in a folder of the test.
@MainActor
class ViewerTestCase: XCTestCase {
    /// What the core answers, by the address of the whole file.
    final class Files: @unchecked Sendable {
        enum Answer {
            case bytes(Data, String)
            case fails(FfiError)
            /// It has told so much of so much, and waits.
            case held(done: UInt64, total: UInt64)
        }

        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        private let lock = NSLock()
        private var answers: [String: Answer] = [:]
        private var numbers = 0

        /// What waits ends: nobody else would end it.
        func end() { lock.withLock { answers = [:] } }

        func set(_ url: String, _ answer: Answer) { lock.withLock { answers[url] = answer } }

        func load(_ ask: DownloadAsk) async throws -> DownloadedFile {
            var told: UInt64?
            while true {
                let (answer, number) = lock.withLock {
                    numbers += 1
                    return (answers[ask.url], numbers)
                }
                switch answer {
                case .bytes(let bytes, let type):
                    let file = folder.appendingPathComponent("\(number)")
                    try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                    try bytes.write(to: file)
                    return DownloadedFile(path: file.path, contentType: type, size: UInt64(bytes.count))
                case .fails(let error): throw error
                case .held(let done, let total):
                    if told != done { try ask.listener.onProgress(done: done, total: total) }
                    told = done
                    try await Task.sleep(for: .milliseconds(10))
                case nil: throw FfiError.Timeout
                }
            }
        }
    }

    var stage: RoomStage!
    var room: FakeRoom!
    private(set) var files: Files!
    let loaders = PictureLoaders()

    override func setUp() async throws {
        try Ear.listen()
        files = Files()
    }

    override func tearDown() async throws {
        (Say.heard, Say.said, Say.told, Say.standing) = (nil, nil, nil, nil)
        files.end()
        try await stage?.close()
        (stage, room) = (nil, nil)
        try? FileManager.default.removeItem(at: files.folder)
    }

    /// Nil: nothing is played.
    var sound: (any SoundDriver)? { nil }

    static let red = PictureStage.image(480, 300, .red)

    static func png(_ image: UIImage) -> Files.Answer { .bytes(image.pngData() ?? Data(), "image/png") }

    /// A message with one picture, whose small one is there at once.
    func picture(
        _ id: String, at ms: Int64, width: UInt32 = 480, height: UInt32 = 300, name: String? = nil,
        size: UInt64? = 1000, small: String? = nil
    ) -> MessageRow {
        Records.message(
            id, at: ms,
            attachments: [
                RowRecords.image(
                    name: name ?? "\(id).png", size: size, url: small ?? "/small/\(id)", fullUrl: "/large/\(id)",
                    width: width, height: height)
            ])
    }

    /// Pictures p0, p1, … between words.
    func rows(_ count: Int, from: Int = 0) -> [MessageRow] {
        var rows: [MessageRow] = []
        for number in from..<from + count {
            let ms = Int64(number + 100) * 10_000
            rows.append(Records.message("w\(number)", at: ms, body: RowRecords.plain("words \(number)")))
            rows.append(picture("p\(number)", at: ms + 1))
        }
        return rows
    }

    func open(
        _ rows: [MessageRow], _ language: TextLanguage = .en, size: UIContentSizeCategory = .large,
        more: Bool = false, small: UIImage = red, clock: ModelClock = .system
    ) async throws {
        let asset = PictureStage.png(small)
        stage = try await RoomStage(
            language, size: size, clock: clock, pictures: loaders,
            disk: SharedFolder(files.folder.appendingPathComponent("shared")), sound: sound)
        stage.account.onAsset { _ in asset }
        stage.account.onDownload { [files] in try await files!.load($0) }
        room = try await stage.open(Records.timeline(rows, more: more, version: 5))
        try await waitUntil("the small pictures") {
            self.stage.controller?.view.window != nil && self.model.phase == .open
        }
        try await stage.list()
    }

    func serve(_ count: Int, from: Int = 0) {
        for number in from..<from + count { files.set("/large/p\(number)", Self.png(Self.red)) }
    }

    var model: RoomModel { stage.model! }
    var viewer: ViewerModel? { stage.model?.viewer }

    /// Every page over the window's root.
    var presented: [UIViewController] {
        Array(sequence(first: stage.window.rootViewController) { $0?.presentedViewController }.dropFirst())
            .compactMap { $0 }
    }

    var page: ViewerPage? { presented.lazy.compactMap { $0 as? ViewerPage }.first }

    /// Where the picture of a row lies on the window. At some heights of a row the made tap reaches the row's container
    /// and not the picture, a real one does not: `byEar` opens it there.
    func place(_ id: String) throws -> CGPoint {
        let cell = try XCTUnwrap(stage.controller?.cell("m:\(id)"), "it is not on screen")
        let frame = cell.convert(cell.bounds, to: nil)
        return CGPoint(x: frame.minX + 60 + 40, y: frame.maxY - 60)
    }

    func isInSight(_ id: String) -> Bool { stage.controller?.isInSight("m:\(id)") ?? false }

    @discardableResult
    func show(_ id: String, isThere: Bool = true, byEar: Bool = false) async throws -> ViewerPage {
        if byEar {
            try await openByEar(id)
        } else {
            try await TestFinger.tap(try place(id), in: stage.window)
            try await waitUntil("the viewer") { self.isUp }
        }
        let page = try XCTUnwrap(page)
        if isThere { try await waitUntil("the picture") { self.isThere } }
        return page
    }

    func openByEar(_ id: String) async throws {
        let list = try XCTUnwrap(stage.controller?.view)
        let name = stage.shown.texts.resolve(L10n.mobile_files_open_picture)
        let row = try XCTUnwrap(Ear.elements(list).first { $0.id == "row.\(id)" })
        try XCTUnwrap(row.actions.first { $0.name == name }).act()
        try await waitUntil("the viewer") { self.isUp }
    }

    var isUp: Bool { page.map { !$0.isBeingPresented && $0.view.window != nil } ?? false }

    var isThere: Bool { if case .there? = viewer?.state { true } else { false } }

    func waitGone(_ what: String = "gone") async throws {
        try await waitUntil("\(what): viewer \(viewer != nil), pages \(presented.count)") {
            self.viewer == nil && self.presented.isEmpty
        }
    }

    func element(_ id: String) -> Ear.Element? { page.flatMap { Ear.element(id, in: $0.view) } }

    /// What a finger of VoiceOver finds in the middle of an element; nil also where the system has no such question.
    func found(at id: String) throws -> String? {
        let frame = try XCTUnwrap(element(id), id).object.accessibilityFrame
        return found(CGPoint(x: frame.midX, y: frame.midY))
    }

    func found(_ place: CGPoint) -> String? {
        guard #available(iOS 18, *) else { return nil }
        return (stage.window.accessibilityHitTest(place, event: nil) as? NSObject)?
            .value(forKey: "accessibilityIdentifier") as? String
    }

    /// Whether all of an element lies in the bar `number`: the upper one, what is said, the lower one.
    func isWhole(_ id: String, inBar number: Int) throws -> Bool {
        let bars = try XCTUnwrap(page).view.subviews.compactMap { $0 as? ViewerBar }
        let frame = try XCTUnwrap(element(id), id).object.accessibilityFrame
        return bars[number].convert(bars[number].bounds, to: nil).insetBy(dx: -1, dy: -1).contains(frame)
    }

    @discardableResult
    func waitElement(_ id: String) async throws -> Ear.Element {
        try await waitUntil(id) { self.element(id) != nil }
        return try XCTUnwrap(element(id))
    }

    func hit(_ id: String) async throws {
        // A made tap finds no button of SwiftUI in a page of UIKit.
        let element = try await waitElement(id)
        XCTAssertTrue(element.activate(), id)
    }

    /// A finger from one place by so much, that rests at its end.
    func drag(from: CGPoint? = nil, by: CGVector, onWay: () throws -> Void = {}) async throws {
        let bounds = stage.window.bounds
        let from = from ?? CGPoint(x: bounds.midX, y: bounds.midY)
        try await TestFinger.drag(
            (0...12).map { CGPoint(x: from.x + by.dx * CGFloat($0) / 12, y: from.y + by.dy * CGFloat($0) / 12) },
            in: stage.window, onWay: onWay)
    }

    /// Of the window at this place, 0 to 1.
    func color(at place: CGPoint) throws -> (red: CGFloat, green: CGFloat, blue: CGFloat) {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.preferredRange = .standard
        let image = UIGraphicsImageRenderer(size: CGSize(width: 1, height: 1), format: format).image { _ in
            stage.window.drawHierarchy(
                in: stage.window.bounds.offsetBy(dx: -place.x, dy: -place.y), afterScreenUpdates: true)
        }
        let data = try XCTUnwrap(image.cgImage?.dataProvider?.data as Data?)
        let isBlueFirst = image.cgImage?.bitmapInfo.contains(.byteOrder32Little) == true
        let (first, green, third) = (CGFloat(data[0]) / 255, CGFloat(data[1]) / 255, CGFloat(data[2]) / 255)
        return isBlueFirst ? (third, green, first) : (first, green, third)
    }
}

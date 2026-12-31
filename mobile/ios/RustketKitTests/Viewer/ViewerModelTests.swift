import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The states of the picture in the viewer, what is loaded for it, and what is held in memory.
@MainActor
final class ViewerModelTests: XCTestCase {
    private typealias R = PictureRows

    private let account = FakeAccount()
    private let tracker = CallTracker()
    private let disk = FakeDisk()
    private let made = Made()
    private var downloads: Downloads!
    private var viewer: ViewerModel!
    private var large: LargePictures<String>!
    private var rows: PictureLoader<String>?
    private var older = 0
    private var fresh: [FilePlace: MessageFile] = [:]

    /// What the decoder was asked for, and what it says.
    private final class Made: @unchecked Sendable {
        private let lock = NSLock()
        private var paths: [String] = []
        private var gate: Gate?
        private var broken: Set<String> = []
        private var running = 0
        private var most = 0

        var asked: [String] { lock.withLock { paths } }
        var greatest: Int { lock.withLock { most } }

        func hold() -> Gate {
            let gate = Gate()
            lock.withLock { self.gate = gate }
            return gate
        }

        func breaks(_ path: String) { lock.withLock { _ = broken.insert(path) } }

        func decode(_ path: String, _ pixels: Int) async -> String? {
            let gate = lock.withLock {
                paths.append(path)
                running += 1
                most = max(most, running)
                return self.gate
            }
            await gate?.pass()
            return lock.withLock {
                running -= 1
                return broken.contains(path) ? nil : "\(path) \(pixels)"
            }
        }
    }

    override func setUp() async throws {
        downloads = Downloads(calls: account, tracker: tracker, disk: disk, log: { _ in })
        account.onDownload { [disk] ask in Self.done(ask, disk) }
        downloads.watch(UUID()) { [weak self] in self?.viewer?.ended($0) }
    }

    override func tearDown() async throws {
        viewer?.close()
        rows?.close()
        downloads.close()
        try await waitUntil("every call back") { tracker.running == 0 }
    }

    private nonisolated static func path(_ name: String) -> String { "/core/\(name)" }

    private nonisolated static func done(
        _ ask: DownloadAsk, _ disk: FakeDisk, _ bytes: Data = PictureBytes.png(frames: nil),
        type: String? = "image/png", size: UInt64 = 10
    ) -> DownloadedFile {
        let path = path((ask.url as NSString).lastPathComponent)
        disk[path] = bytes
        return DownloadedFile(path: path, contentType: type, size: size)
    }

    private func open(_ name: String, in row: PictureRow, alone: Bool = false) throws {
        let picture = try XCTUnwrap(row.pictures.first { $0.title == name })
        viewer = ViewerModel(
            number: 1, picture, in: alone ? nil : row, downloads: downloads, disk: disk,
            fresh: { [weak self] in self?.fresh[$0] }, loadOlder: { [weak self] in self?.older += 1 })
        large = LargePictures(of: viewer, rows: rows, server: "s", decode: { [made] in await made.decode($0, $1) })
    }

    private var asked: [String] { account.downloads.map { ($0.url as NSString).lastPathComponent } }

    private func waitFor(_ state: ViewerState, line: UInt = #line) async throws {
        try await waitUntil("the state of line \(line)") { viewer.state == state }
    }

    private func held(_ name: String, _ row: PictureRow) -> String? {
        row.pictures.first { $0.title == name }.flatMap { large.large($0) }
    }

    private let three = R.row([R.message("m1", 1, "a.png"), R.message("m2", 2, "b.png"), R.message("m3", 3, "c.png")])

    func testAPictureIsLoadedAndMadeWithALimit() async throws {
        let gate = made.hold()
        try open("a.png", in: three)
        XCTAssertEqual(viewer.state, .loading(.running(done: 0, total: nil)))
        XCTAssertEqual(viewer.state.words, L10n.mobile_viewer_loading)
        try await waitUntil("made") { made.asked == [Self.path("a.png")] }
        guard case .loading(.there) = viewer.state else { return XCTFail("not yet a picture") }
        gate.open()
        try await waitFor(.there(moves: false))
        XCTAssertNil(viewer.state.words)
        XCTAssertEqual(held("a.png", three), "/core/a.png 4096")
        XCTAssertEqual(account.downloads.map(\.most), [ViewerModel.most])
        XCTAssertEqual(viewer.place.position, L10n.room_timeline_image_place(all: "3", n: "1"))
        XCTAssertEqual(viewer.place.turns, [.newer])
        try await quietWindow(0.05)
        XCTAssertEqual(asked, ["a.png"], "nothing before the first step")
    }

    func testThatAPictureMoves() async throws {
        account.onDownload { [disk] in Self.done($0, disk, PictureBytes.gif(frames: 2), type: "image/gif") }
        try open("a.png", in: three)
        try await waitFor(.there(moves: true))
    }

    /// The next one on the way, when it is small and the shown one is there; never more than two in memory.
    func testTheNextOneIsLoadedBeforehand() async throws {
        let four = R.row([
            R.message("m1", 1, "a.png"), R.message("m2", 2, "b.png"), R.message("m3", 3, "c.png"),
            Records.message("m4", at: 4, attachments: [R.image("large.png", size: ViewerModel.mostAhead + 1)]),
            Records.message("m5", at: 5, attachments: [R.image("unknown.png", size: nil)]),
        ])
        try open("a.png", in: four)
        try await waitFor(.there(moves: false))
        viewer.turn(.newer)
        try await waitUntil("the next") { held("c.png", four) != nil }
        XCTAssertEqual(asked, ["a.png", "b.png", "c.png"])
        XCTAssertNotNil(held("b.png", four))
        XCTAssertNil(held("a.png", four))
        for _ in 0..<2 {
            viewer.turn(.newer)
            let shown = viewer.picture.title
            try await waitUntil("shown") { held(shown, four) != nil }
            try await quietWindow(0.05)
            XCTAssertEqual(asked.last, shown, "neither a large one nor one of an unknown size")
        }
        XCTAssertEqual(made.greatest, 1)
    }

    func testTheNextOneWaitsForTheShownOne() async throws {
        let gate = Gate()
        defer { gate.open() }
        account.onDownload { [disk] ask in
            if ask.url.hasSuffix("b.png") { await gate.pass() }
            return Self.done(ask, disk)
        }
        try open("a.png", in: three)
        viewer.turn(.newer)
        try await waitUntil("the shown one asked") { asked.contains("b.png") }
        viewer.follow(three, isDeleted: false)
        try await quietWindow(0.05)
        XCTAssertFalse(asked.contains("c.png"))
        gate.open()
        try await waitUntil("the next") { held("c.png", three) != nil }
    }

    /// The memory of two in the making would add up.
    func testOneIsMadeAtATime() async throws {
        try open("a.png", in: three)
        viewer.turn(.newer)
        try await waitUntil("two") { held("b.png", three) != nil && held("c.png", three) != nil }
        viewer.memoryIsShort()
        let before = made.asked.count
        let gate = made.hold()
        viewer.stays()
        for _ in 0..<3 { viewer.follow(three, isDeleted: false) }
        try await waitUntil("made") { made.asked.count > before }
        try await quietWindow(0.05)
        XCTAssertEqual(made.asked.count, before + 1)
        gate.open()
        try await waitUntil("two") { held("b.png", three) != nil && held("c.png", three) != nil }
        XCTAssertEqual(made.greatest, 1)
        XCTAssertEqual(made.asked.count, before + 2)
    }

    func testANeighbourThatIsNotWantedIsGivenUp() async throws {
        let gate = Gate()
        defer { gate.open() }
        account.onDownload { [disk] ask in
            if ask.url.hasSuffix("c.png") { await gate.pass() }
            return Self.done(ask, disk)
        }
        try open("a.png", in: three)
        viewer.turn(.newer)
        try await waitUntil("the next asked") { asked.contains("c.png") }
        let next = three.pictures[2].file
        guard case .running = downloads.state(of: next) else { return XCTFail("not loading") }
        viewer.turn(.older)
        XCTAssertEqual(downloads.state(of: next), .idle)
        // One that a row has asked for goes on.
        viewer.turn(.newer)
        try await waitUntil("the next asked") { asked.filter { $0 == "c.png" }.count == 2 }
        downloads.start(next)
        viewer.turn(.older)
        guard case .running = downloads.state(of: next) else { return XCTFail("the row's was given up") }
    }

    func testAFailedOneSaysWhyAndIsTriedAgainByThePerson() async throws {
        account.onDownload { _ in throw FfiError.Timeout }
        try open("a.png", in: three)
        let failure = DownloadFailure(FfiError.Timeout)
        try await waitFor(.failed(failure))
        XCTAssertEqual(viewer.state.words, failure.text)
        viewer.stays()
        viewer.follow(three, isDeleted: false)
        try await quietWindow(0.05)
        XCTAssertEqual(asked, ["a.png"])
        account.onDownload { [disk] in Self.done($0, disk) }
        viewer.retry()
        try await waitFor(.there(moves: false))
        XCTAssertEqual(asked, ["a.png", "a.png"])
    }

    func testComingBackToAFailedOneTriesAgain() async throws {
        account.onDownload { _ in throw FfiError.Timeout }
        try open("a.png", in: three)
        try await waitFor(.failed(DownloadFailure(FfiError.Timeout)))
        viewer.turn(.newer)
        viewer.turn(.older)
        try await waitUntil("again") { asked.filter { $0 == "a.png" }.count == 2 }
    }

    func testWhatIsNoPictureIsNotDecodedAndCanBeShared() async throws {
        let cases: [(Data, String?, Bool)] = [
            (Data("<svg".utf8), "image/png", false), (Data("\u{FEFF} \n<?xml".utf8), nil, false),
            (Data([0x1F, 0x8B]), "image/png", false), (PictureBytes.png, "image/svg+xml", false),
            (PictureBytes.png, "text/html", false), (Data("words".utf8), "image/png", true),
        ]
        made.breaks(Self.path("a.png"))
        for (index, (bytes, type, isTried)) in cases.enumerated() {
            let before = made.asked.count
            downloads.drop()
            account.onDownload { [disk] in Self.done($0, disk, bytes, type: type) }
            try open("a.png", in: three)
            try await waitFor(.notAPicture)
            XCTAssertEqual(made.asked.count - before, isTried ? 1 : 0, "\(index)")
            viewer.follow(three, isDeleted: false)
            viewer.stays()
            try await quietWindow(0.02)
            XCTAssertEqual(viewer.state, .notAPicture, "\(index)")
            viewer.close()
        }
        XCTAssertEqual(ViewerState.notAPicture.words, L10n.mobile_viewer_not_a_picture)
    }

    func testALargeOneIsNotLoaded() async throws {
        let row = R.row([
            Records.message("m1", at: 1, attachments: [R.image("a.png", size: ViewerModel.most + 1)]),
            Records.message("m2", at: 2, attachments: [R.image("b.png", size: nil)]),
        ])
        try open("a.png", in: row)
        XCTAssertEqual(viewer.state, .tooLarge)
        account.onDownload { _ in throw FfiError.Refused(refusal: .fileTooLarge) }
        viewer.turn(.newer)
        try await waitFor(.tooLarge)
        XCTAssertEqual(asked, ["b.png"])
        XCTAssertEqual(downloads.state(of: row.pictures[1].file), .idle, "the row can load it")
        // The row has it, whatever its size: it is no picture here all the same.
        account.onDownload { [disk] in Self.done($0, disk, size: ViewerModel.most + 1) }
        downloads.start(row.pictures[1].file)
        try await waitUntil("there") { downloads.isThere(row.pictures[1].file) }
        XCTAssertEqual(viewer.state, .tooLarge)
        XCTAssertEqual(made.asked, [])
    }

    func testOnlyTheSmallOneInTheBackgroundAndAfterAWarning() async throws {
        let pictures = FakePictures()
        let rows = PictureLoader<String>(
            clock: ManualClock().model, .messages(size: { _ in 10 }) { _, _ in "small" })
        rows.connect { server, address in try await pictures.fetch(server, address) }
        self.rows = rows
        let viewerOfRow = UUID()
        let look = try XCTUnwrap(three.pictures[0].look)
        _ = rows.ask(server: "s", address: look.address, pixels: 100, for: viewerOfRow)
        try await waitUntil("the small one") { rows.kept(server: "s", address: look.address) != nil }
        XCTAssertNil(rows.kept(server: "other", address: look.address))
        try open("a.png", in: three)
        try await waitFor(.there(moves: false))
        XCTAssertEqual(large.small(three.pictures[0]), "small")
        viewer.scene(inFront: false)
        rows.leave(viewerOfRow)
        rows.emptyCache()
        XCTAssertNil(held("a.png", three))
        XCTAssertEqual(large.small(three.pictures[0]), "small", "the row's loader has it no more")
        viewer.scene(inFront: true)
        try await waitUntil("back") { held("a.png", three) != nil }
        viewer.memoryIsShort()
        XCTAssertNil(held("a.png", three))
        viewer.follow(three, isDeleted: false)
        try await quietWindow(0.05)
        XCTAssertNil(held("a.png", three), "until the person does something")
        XCTAssertEqual(large.small(three.pictures[0]), "small")
        viewer.stays()
        try await waitUntil("back") { held("a.png", three) != nil }
        XCTAssertEqual(asked, ["a.png"])
        viewer.close()
        XCTAssertNil(large.small(three.pictures[0]))
    }

    func testNothingIsBegunInTheBackground() async throws {
        try open("a.png", in: three)
        try await waitFor(.there(moves: false))
        viewer.scene(inFront: false)
        viewer.turn(.newer)
        try await quietWindow(0.05)
        XCTAssertEqual(asked, ["a.png"])
        viewer.scene(inFront: true)
        try await waitUntil("asked") { asked.contains("b.png") }
    }

    /// The core deletes its files when it needs the room.
    func testAFileThatIsGoneFromTheDiskIsAskedForOnceMore() async throws {
        try open("a.png", in: three)
        try await waitFor(.there(moves: false))
        viewer.scene(inFront: false)
        disk[Self.path("a.png")] = nil
        viewer.scene(inFront: true)
        try await waitUntil("asked again") { asked == ["a.png", "a.png"] }
        try await waitUntil("made again") { held("a.png", three) != nil }
        // It never stays: no circle.
        viewer.scene(inFront: false)
        disk[Self.path("a.png")] = nil
        viewer.scene(inFront: true)
        try await waitFor(.failed(DownloadFailure(FfiError.Storage(failure: .other))))
        XCTAssertEqual(asked.count, 2)
        viewer.retry()
        try await waitUntil("asked again") { asked.count == 3 }
        try await waitFor(.there(moves: false))
    }

    func testTheStepWaitsForThePageThatIsAskedForOnce() async throws {
        let rows = [R.message("m5", 5, "a.png"), R.message("m6", 6, "b.png")]
        try open("b.png", in: R.row(rows, older: .more))
        XCTAssertEqual(older, 0)
        XCTAssertNil(viewer.place.position)
        viewer.turn(.older)
        XCTAssertEqual(viewer.picture.title, "a.png")
        XCTAssertEqual(older, 1)
        XCTAssertEqual(viewer.place.turns, [.older, .newer])
        viewer.follow(R.row(rows, older: .loading), isDeleted: false)
        XCTAssertEqual(viewer.place.older, .loading)
        viewer.turn(.older)
        XCTAssertEqual(older, 1)
        viewer.follow(R.row([R.message("m4", 4, "z.png")] + rows), isDeleted: false)
        XCTAssertEqual(viewer.picture.title, "z.png")
        XCTAssertEqual(viewer.place.position, L10n.room_timeline_image_place(all: "3", n: "1"))
        XCTAssertNil(viewer.place.older)
        XCTAssertEqual(older, 1)
    }

    func testADeletedOneSaysSoAndIsNotLoaded() async throws {
        try open("b.png", in: three)
        try await waitFor(.there(moves: false))
        let left = R.row([R.message("m1", 1, "a.png"), R.message("m3", 3, "c.png")])
        viewer.follow(left, isDeleted: true)
        XCTAssertEqual(viewer.state, .gone)
        XCTAssertEqual(viewer.state.words, L10n.room_timeline_image_gone)
        XCTAssertEqual(viewer.picture.title, "b.png")
        viewer.retry()
        viewer.turn(.newer)
        XCTAssertEqual(viewer.picture.title, "c.png")
        try await waitFor(.there(moves: false))
        XCTAssertEqual(asked.filter { $0 == "b.png" }.count, 1)
    }

    /// One in a quote has no neighbours; the room says that its message is deleted.
    func testOneThatIsShownAlone() async throws {
        try open("b.png", in: three, alone: true)
        XCTAssertEqual(viewer.place.turns, [])
        XCTAssertNil(viewer.place.position)
        viewer.turn(.older)
        XCTAssertEqual(viewer.picture.title, "b.png")
        XCTAssertEqual(older, 0)
        try await waitFor(.there(moves: false))
        viewer.follow(three, isDeleted: true)
        XCTAssertEqual(viewer.state, .gone)
        viewer.follow(three, isDeleted: false)
        try await waitFor(.there(moves: false))
    }

    /// The key of an encrypted file is kept by the process: an older row's address has none.
    func testALostKeyTakesTheAddressOfTheRowOnce() async throws {
        let place = FilePlace(message: "m1", number: 0)
        fresh[place] = R.row([R.message("m1", 1, "new.png")]).pictures[0].file
        account.onDownload { [disk] ask in
            if ask.url.hasSuffix("a.png") { throw FfiError.Refused(refusal: .fileKeyMissing) }
            return Self.done(ask, disk)
        }
        try open("a.png", in: three)
        try await waitFor(.there(moves: false))
        XCTAssertEqual(asked, ["a.png", "new.png"])
        XCTAssertEqual(viewer.picture.place, place)
    }

    func testOneThatWasCancelledInItsRowDoesNotBeginByItself() async throws {
        let gate = Gate()
        defer { gate.open() }
        account.onDownload { [disk] ask in
            await gate.pass()
            return Self.done(ask, disk)
        }
        try open("a.png", in: three)
        downloads.cancel(three.pictures[0].file)
        viewer.follow(three, isDeleted: false)
        XCTAssertEqual(downloads.state(of: three.pictures[0].file), .idle)
        viewer.turn(.newer)
        viewer.turn(.older)
        XCTAssertNotEqual(downloads.state(of: three.pictures[0].file), .idle)
    }

    func testAClosedOneDoesNothing() async throws {
        let gate = made.hold()
        defer { gate.open() }
        try open("a.png", in: three)
        try await waitUntil("made") { !made.asked.isEmpty }
        viewer.close()
        gate.open()
        viewer.turn(.newer)
        viewer.retry()
        viewer.scene(inFront: false)
        viewer.scene(inFront: true)
        try await quietWindow(0.05)
        XCTAssertNil(held("a.png", three))
        XCTAssertEqual(asked, ["a.png"])
        XCTAssertEqual(viewer.picture.title, "a.png")
    }

    func testNothingIsPrinted() async throws {
        let row = R.row([R.message("secret", 1, "secret.png")])
        try open("secret.png", in: row)
        try await waitFor(.there(moves: false))
        let values: [Any] = [
            viewer!, large!, viewer.place, viewer.state, viewer.picture, row,
            LargeWish(
                place: viewer.picture.place, file: LocalFile(path: "/secret", type: nil, bytes: 1)),
            try XCTUnwrap(PictureWalk(row, at: viewer.picture.place)),
        ]
        for (index, value) in values.enumerated() {
            var printed = "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
            XCTAssertFalse(printed.contains("secret"), "value \(index)")
        }
    }
}

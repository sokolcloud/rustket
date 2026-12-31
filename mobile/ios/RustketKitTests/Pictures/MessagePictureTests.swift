import Foundation
import Observation
import RustketCore
import XCTest

@testable import RustketKit

/// The pictures of messages: what is not as with avatars. A picture here is the text of its bytes.
@MainActor
final class MessagePictureTests: XCTestCase {
    private let clock = ManualClock()
    private let server = FakePictures()
    private var loader: PictureLoader<String>!
    private var row: RowPictures<String>!

    override func setUp() async throws { make() }

    override func tearDown() async throws {
        server.openAll()
        row = nil
        loader.close()
        loader = nil
    }

    private func make(limit: Int = 64 << 20) {
        loader?.close()
        row = RowPictures()
        loader = PictureLoader(
            clock: clock.model,
            .messages(limit: limit, size: { $0.utf8.count }) { asset, pixels in
                let text = String(decoding: asset.bytes, as: UTF8.self)
                return text.hasPrefix("odd") ? nil : "\(pixels) \(text)"
            })
        loader.connect { [server] in try await server.fetch($0, $1) }
    }

    private func look(_ address: String, _ number: Int = 0, width: Int? = 100, height: Int? = 60) -> PictureLook {
        PictureLook(
            number: number, address: address, original: address, type: nil,
            place: .of(width: width, height: height))!
    }

    @discardableResult
    private func draw(_ looks: PictureLook..., row: RowPictures<String>? = nil) -> [PictureShown] {
        (row ?? self.row).shown(looks, from: loader, server: "s1", scale: 3)
    }

    private func shows(_ looks: PictureLook..., are shown: [PictureShown]) async throws {
        try await waitUntil("\(shown), it is \(row.shown(looks, from: loader, server: "s1", scale: 3))") {
            row.shown(looks, from: loader, server: "s1", scale: 3) == shown
        }
    }

    private func settled(_ count: Int) async throws {
        try await waitUntil("\(count) downloads, there are \(server.asked.count)") {
            server.asked.count == count && server.inside == 0
        }
        try await quietWindow(0.05)
        XCTAssertEqual(server.asked.count, count)
    }

    /// How often a view that reads this would be drawn anew.
    private final class Drawn { var times = 0 }

    private func watch(_ read: @escaping @MainActor () -> Void) -> Drawn {
        let drawn = Drawn()
        @MainActor func again() {
            withObservationTracking(read) {
                Task { @MainActor in
                    drawn.times += 1
                    again()
                }
            }
        }
        again()
        return drawn
    }

    func testAPictureIsMadeForTheLongerSideOfItsPlace() async throws {
        let picture = look("/a")
        try await shows(picture, are: [.bitmap])
        guard case .there(.picture(let text)) = row.look(picture) else { return XCTFail("no picture") }
        XCTAssertEqual(text, "300 s1 /a")
    }

    /// The avatars' failures come back by themselves, these never.
    func testNoClockTriesAFailedPictureAgain() async throws {
        server.fail("/a", FfiError.Network(reason: "down"))
        try await shows(look("/a"), are: [.failed])
        XCTAssertEqual(clock.waits, [])
        clock.advance(by: .seconds(1_000_000))
        draw(look("/a"))
        // Nor somebody else who shows it.
        XCTAssertEqual(draw(look("/a"), row: RowPictures()), [.failed])
        try await settled(1)
    }

    func testATapAsksAgainAtOnce() async throws {
        server.fail("/a", FfiError.Timeout)
        server.fail("/b", FfiError.NotSignedIn)
        try await shows(look("/a"), look("/b", 1), are: [.failed, .failed])
        server.fail("/a", nil)
        server.fail("/b", nil)
        server.hold("/a")
        row.again(look("/a"))
        XCTAssertEqual(draw(look("/a"), look("/b", 1)), [.loading, .failed])
        server.open("/a")
        try await shows(look("/a"), look("/b", 1), are: [.bitmap, .failed])
        try await settled(3)
        row.again()
        try await shows(look("/a"), look("/b", 1), are: [.bitmap, .bitmap])
        try await settled(4)
    }

    func testAnAccountThatIsReachableAgainAsksForWhatFailed() async throws {
        server.fail("/a", FfiError.Network(reason: "down"))
        try await shows(look("/a"), are: [.failed])
        server.fail("/a", nil)
        loader.retry("s2")
        try await settled(1)
        loader.retry("s1")
        try await shows(look("/a"), are: [.bitmap])
        try await settled(2)
    }

    /// It began before the account was reachable again and fails after that: this is no failure of now.
    func testADownloadOfBeforeTheReturnThatFailsIsAskedForOnceMore() async throws {
        for (fails, end) in [(false, PictureShown.bitmap), (true, .failed)] {
            make()
            let before = server.asked.count
            server.hold("/a")
            server.fail("/a", FfiError.Timeout)
            draw(look("/a"))
            try await waitUntil("under way") { server.inside == 1 }
            if !fails { server.fail("/a", nil) }
            // However often it is back meanwhile.
            loader.retry("s1")
            loader.retry("s1")
            server.open("/a")
            try await shows(look("/a"), are: [end])
            try await settled(before + 2)
        }
    }

    func testADownloadOfBeforeThatCanNeverBeShownIsNotAskedForAgain() async throws {
        server.hold("/a")
        server.fail("/a", FfiError.Unsupported(reason: "too large"))
        draw(look("/a"))
        try await waitUntil("under way") { server.inside == 1 }
        loader.retry("s1")
        server.open("/a")
        try await shows(look("/a"), are: [.file])
        try await settled(1)
    }

    /// The return of another server changes nothing.
    func testAFailureAfterTheReturnOfAnotherServerStays() async throws {
        server.hold("/a")
        server.fail("/a", FfiError.Timeout)
        draw(look("/a"))
        try await waitUntil("under way") { server.inside == 1 }
        loader.retry("s2")
        server.open("/a")
        try await shows(look("/a"), are: [.failed])
        try await settled(1)
    }

    func testWhatCanNeverBeShownIsNotAskedForAgain() async throws {
        server.answer("/odd", Records.asset("odd"))
        server.answer("/svg", Records.asset("<svg/>"))
        server.fail("/large", FfiError.Unsupported(reason: "too large"))
        server.fail("/hash", FfiError.Refused(refusal: .fileHashMismatch))
        let looks = ["/odd", "/svg", "/large", "/hash"].enumerated().map { look($1, $0) }
        func shown() -> [PictureShown] { row.shown(looks, from: loader, server: "s1", scale: 3) }
        try await waitUntil("all have failed") { shown() == Array(repeating: .file, count: 4) }
        row.again()
        loader.retry("s1")
        row.leave()
        XCTAssertEqual(shown(), Array(repeating: .file, count: 4))
        try await settled(4)
        XCTAssertEqual(clock.waits, [])
    }

    /// Anybody can send a file that looks like the server's own picture of a letter.
    func testALetterIsNoPictureOfAMessage() async throws {
        let letter = LetterAvatar(background: 0, foreground: 0, text: "M")
        server.answer("/a", Records.asset("<svg/>", type: "image/svg+xml", letter: letter))
        try await shows(look("/a"), are: [.file])
    }

    // The memory

    func testWhatAPictureTakesIsCounted() async throws {
        // "300 s1 /1" has nine bytes.
        make(limit: 27)
        for name in ["/1", "/2", "/3", "/4"] { try await shows(look(name), are: [.bitmap]) }
        XCTAssertEqual(loader.bytes, 27)
        try await settled(4)
        try await shows(look("/2"), are: [.bitmap])
        try await settled(4)
        try await shows(look("/1"), are: [.bitmap])
        try await settled(5)
    }

    func testWhatIsOnScreenStaysWhenTheMemoryIsEmptied() async throws {
        try await shows(look("/a"), are: [.bitmap])
        loader.emptyCache()
        XCTAssertEqual(loader.bytes, 0)
        XCTAssertEqual(draw(look("/a")), [.bitmap])
        loader.scene(inFront: false)
        loader.scene(inFront: true)
        XCTAssertEqual(draw(look("/a")), [.bitmap])
        try await settled(1)
    }

    func testASignOutWhileOneIsUnderWay() async throws {
        server.hold("/a")
        draw(look("/a"))
        try await waitUntil("under way") { server.inside == 1 }
        server.fail("/a", FfiError.NotSignedIn)
        loader.drop("s1")
        server.openAll()
        try await shows(look("/a"), are: [.failed])
        XCTAssertEqual(loader.bytes, 0)
        server.fail("/a", nil)
        loader.retry("s1")
        try await shows(look("/a"), are: [.bitmap])
    }

    // Who is drawn anew

    func testAPictureThatComesDrawsItsOwnPlaceAlone() async throws {
        let (one, other) = (look("/a"), look("/b", 1))
        server.hold("/a")
        server.hold("/b")
        draw(one, other)
        let whole = watch { [row, loader] in _ = row!.shown([one, other], from: loader!, server: "s1", scale: 3) }
        let first = watch { [row] in _ = row!.look(one) }
        let second = watch { [row] in _ = row!.look(other) }
        server.open("/a")
        try await waitUntil("drawn") { first.times == 1 }
        try await quietWindow(0.05)
        XCTAssertEqual([whole.times, first.times, second.times], [0, 1, 0])
        // A failure is said by the whole row.
        server.fail("/c", FfiError.Timeout)
        server.open("/b")
        try await waitUntil("drawn") { second.times == 1 }
        XCTAssertEqual([whole.times, first.times], [0, 1])
    }

    func testAFailureAndItsRetryDrawTheRow() async throws {
        let one = look("/a")
        server.fail("/a", FfiError.Timeout)
        server.hold("/a")
        let whole = watch { [row, loader] in _ = row!.shown([one], from: loader!, server: "s1", scale: 3) }
        server.open("/a")
        try await waitUntil("failed") { whole.times == 1 }
        server.fail("/a", nil)
        server.hold("/a")
        row.again()
        try await waitUntil("asked again") { whole.times == 2 }
        server.open("/a")
        try await shows(one, are: [.bitmap])
        try await quietWindow(0.05)
        XCTAssertEqual(whole.times, 2)
    }

    func testAReturnAndASignOutAreToldToTheRows() async throws {
        let (failed, there) = (look("/a"), look("/b", 1))
        server.fail("/a", FfiError.Timeout)
        try await shows(failed, there, are: [.failed, .bitmap])
        let whole = watch { [row, loader] in _ = row!.shown([failed, there], from: loader!, server: "s1", scale: 3) }
        let first = watch { [row] in _ = row!.look(failed) }
        let second = watch { [row] in _ = row!.look(there) }
        for name in ["/a", "/b"] { server.hold(name) }
        loader.retry("s1")
        try await waitUntil("asked for again") { whole.times == 1 && first.times == 1 }
        XCTAssertEqual(second.times, 0)
        loader.drop("s1")
        try await waitUntil("forgotten") { second.times == 1 }
        XCTAssertEqual(draw(failed, there), [.loading, .loading])
    }

    /// The row is drawn, and its place not yet.
    func testAnAnswerBeforeThePlaceIsDrawn() async throws {
        for (fails, end) in [(false, PictureShown.bitmap), (true, .failed)] {
            make()
            let one = look("/a")
            server.hold("/a")
            server.fail("/a", fails ? FfiError.Timeout : nil)
            let whole = watch { [row, loader] in _ = row!.shown([one], from: loader!, server: "s1", scale: 3) }
            try await waitUntil("under way") { server.inside == 1 }
            server.open("/a")
            try await waitUntil("ended") { server.inside == 0 }
            try await waitUntil("the row knows") { whole.times == (fails ? 1 : 0) }
            try await waitUntil("the place") { row.look(one).shown == end }
            try await quietWindow(0.05)
            XCTAssertEqual(whole.times, fails ? 1 : 0)
        }
    }

    // A row that leaves

    func testARowThatHasLeftWantsNothing() async throws {
        for number in 0..<4 { server.hold("/\(number)") }
        let others = (0..<4).map { _ in RowPictures<String>() }
        for (number, other) in others.enumerated() { draw(look("/\(number)"), row: other) }
        try await waitUntil("four") { server.inside == 4 }
        draw(look("/a"))
        row.leave()
        others[0].leave()
        server.openAll()
        try await settled(4)
        // What was under way is kept.
        XCTAssertEqual(draw(look("/0"), row: RowPictures()), [.bitmap])
        try await settled(4)
    }

    /// It is not drawn anew by coming back.
    func testARowThatComesBackHearsWhatCameMeanwhile() async throws {
        let one = look("/a")
        server.hold("/a")
        draw(one)
        let drawn = watch { [row] in _ = row!.look(one) }
        try await waitUntil("under way") { server.inside == 1 }
        row.leave()
        server.open("/a")
        try await settled(1)
        XCTAssertEqual(drawn.times, 0)
        row.comesBack()
        try await waitUntil("drawn") { drawn.times == 1 }
        row.leave()
        row.comesBack()
        try await quietWindow(0.05)
        XCTAssertEqual(drawn.times, 1)
        try await settled(1)
    }

    func testARowThatComesBackHearsWhatFailedMeanwhile() async throws {
        let one = look("/a")
        server.hold("/a")
        server.fail("/a", FfiError.Timeout)
        let whole = watch { [row, loader] in _ = row!.shown([one], from: loader!, server: "s1", scale: 3) }
        let place = watch { [row] in _ = row!.look(one) }
        try await waitUntil("under way") { server.inside == 1 }
        row.leave()
        server.open("/a")
        try await settled(1)
        XCTAssertEqual([whole.times, place.times], [0, 0])
        row.comesBack()
        try await waitUntil("drawn") { whole.times == 1 && place.times == 1 }
        XCTAssertEqual(row.look(one).shown, .failed)
    }

    /// Its words have changed: the row knows of the picture then, and its place does not.
    func testThePlaceHearsWhatCameWhenItsRowWasDrawnAnewMeanwhile() async throws {
        for (fails, end) in [(false, PictureShown.bitmap), (true, .failed)] {
            make()
            let one = look("/a")
            server.hold("/a")
            server.fail("/a", fails ? FfiError.Timeout : nil)
            let before = server.asked.count
            draw(one)
            let place = watch { [row] in _ = row!.look(one) }
            try await waitUntil("under way") { server.inside == 1 }
            row.leave()
            server.open("/a")
            try await settled(before + 1)
            XCTAssertEqual(draw(one), [end])
            XCTAssertEqual(place.times, 0)
            row.comesBack()
            try await waitUntil("drawn") { place.times == 1 }
            row.leave()
            row.comesBack()
            try await quietWindow(0.05)
            XCTAssertEqual(place.times, 1)
        }
    }

    func testAPictureThatHasGoneFromTheMemoryStaysInItsPlace() async throws {
        let one = look("/a")
        try await shows(one, are: [.bitmap])
        let place = watch { [row] in _ = row!.look(one) }
        row.leave()
        loader.emptyCache()
        server.hold("/a")
        row.comesBack()
        try await waitUntil("asked for again") { server.inside == 1 }
        try await quietWindow(0.05)
        XCTAssertEqual(place.times, 0, "it goes grey")
        server.open("/a")
        try await waitUntil("drawn") { place.times == 1 }
        XCTAssertEqual(row.look(one).shown, .bitmap)
    }

    func testNothingIsKeptOfAViewerThatHasLeft() async throws {
        final class Owner {}
        var owner: Owner? = Owner()
        weak var left = owner
        let viewer = UUID()
        _ = loader.look(server: "s1", address: "/a", pixels: 300, for: viewer) { [owner] _ in _ = owner }
        owner = nil
        XCTAssertNotNil(left)
        loader.leave(viewer)
        XCTAssertNil(left)
    }

    /// The cell shows one row after another.
    func testAnotherRowHasNothingOfTheLast() async throws {
        try await shows(look("/a"), look("/b", 1), are: [.bitmap, .bitmap])
        server.hold("/c")
        XCTAssertEqual(draw(look("/c")), [.loading])
        guard case .loading = row.look(look("/c")) else { return XCTFail("a picture of the last row") }
        // Nobody holds what the last row showed.
        loader.emptyCache()
        XCTAssertEqual(draw(look("/a"), row: RowPictures()), [.loading])
        XCTAssertEqual(draw(), [])
    }

    func testARowWantsOnlyWhatItShowsNow() async throws {
        server.fail("/b", FfiError.Timeout)
        try await shows(look("/a"), look("/b", 1), are: [.bitmap, .failed])
        draw(look("/a"))
        row.again()
        row.comesBack()
        loader.retry("s1")
        try await settled(2)
    }

    func testARowThatIsThrownAwayWantsNothing() async throws {
        for number in 0..<4 { server.hold("/\(number)") }
        let others = (0..<4).map { _ in RowPictures<String>() }
        for (number, other) in others.enumerated() { draw(look("/\(number)"), row: other) }
        try await waitUntil("four") { server.inside == 4 }
        draw(look("/a"))
        row = RowPictures()
        try await quietWindow(0.05)
        server.openAll()
        try await settled(4)
    }

    func testNothingOfAPictureIsPrinted() async throws {
        server.hold("/7Hq")
        draw(look("/7Hq"))
        let viewer = PictureViewer<String>()
        _ = viewer.look(from: loader, server: "7Hq", address: "/7Hq", pixels: 7)
        let look = PictureLoader<String>.Look.there(.picture("7Hq"))
        for value in [row as Any, viewer, look, loader as Any] {
            var text = "\(value)" + String(reflecting: value)
            dump(value, to: &text)
            XCTAssertFalse(text.contains("7Hq"), "\(type(of: value))")
        }
    }
}

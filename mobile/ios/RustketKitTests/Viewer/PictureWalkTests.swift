import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// A message with pictures of these names, as files of 10 bytes unless told otherwise.
enum PictureRows {
    static func image(_ name: String, size: UInt64? = 10, depth: UInt8 = 0, mime: String? = "image/png") -> Attachment {
        RowRecords.image(
            name: name, size: size, depth: depth, url: "\(RowRecords.server)/thumb/\(name)",
            fullUrl: "\(RowRecords.server)/file-upload/\(name)", mime: mime)
    }

    static func message(_ id: String, _ at: Int64, _ names: String..., revision: UInt64 = 1) -> MessageRow {
        Records.message(id, at: at, revision: revision, attachments: names.map { image($0) })
    }

    static func row(
        _ rows: [MessageRow], older: OlderPictures = .nothing, gap: Int = 0, from: Int64? = nil
    ) -> PictureRow {
        PictureRow(
            pictures: rows.flatMap { row in
                PictureRow.pictures(
                    of: RowValue(row, in: RowRecords.context()).face(startsGroup: true), in: row.id, atMs: row.tsMs)
            }, older: older, gap: gap, fromMs: from)
    }
}

/// The pictures that the viewer goes along, and the person's place among them. After Android's `PictureRowTest`.
final class PictureWalkTests: XCTestCase {
    private typealias R = PictureRows

    private func names(_ row: PictureRow) -> [String] { row.pictures.map(\.title) }

    private func walk(_ row: PictureRow, _ name: String) throws -> PictureWalk {
        let place = try XCTUnwrap(row.pictures.first { $0.title == name }).place
        return try XCTUnwrap(PictureWalk(row, at: place))
    }

    func testTheRowHoldsWhatATapOpens() {
        let mixed = Records.message(
            "m2", at: 2,
            attachments: [
                RowRecords.quote(), R.image("quoted.png", depth: 1), R.image("c.png"),
                R.image("d.svg", mime: "image/svg+xml"), RowRecords.file(),
                // Without an address of the whole file.
                RowRecords.image(name: "none.png", fullUrl: ""), R.image("e.png"),
            ])
        let row = R.row([
            R.message("m1", 1, "a.png", "b.png"), mixed,
            Records.message("m3", at: 3, attachments: [R.image("ignored.png")], collapsed: .ignoredAuthor),
            // The same picture again is another place.
            R.message("m4", 4, "a.png"),
        ])
        XCTAssertEqual(names(row), ["a.png", "b.png", "c.png", "e.png", "a.png"])
        XCTAssertEqual(
            row.pictures.map(\.place),
            [("m1", 0), ("m1", 1), ("m2", 2), ("m2", 6), ("m4", 0)].map { FilePlace(message: $0.0, number: $0.1) })
    }

    func testAPictureOfAQuoteStandsAlone() throws {
        let message = Records.message(
            "m", attachments: [RowRecords.quote(), R.image("a.png", depth: 1), R.image("a.png")])
        let face = RowValue(message, in: RowRecords.context()).face(startsGroup: true)
        let quoted = FilePlace(message: "m", number: 1)
        XCTAssertEqual(PictureRow.picture(quoted, of: face, atMs: 0)?.title, "a.png")
        XCTAssertNil(PictureWalk(R.row([message]), at: quoted))
        XCTAssertNil(PictureRow.picture(FilePlace(message: "m", number: 0), of: face, atMs: 0))
        XCTAssertNil(PictureRow.picture(FilePlace(message: "m", number: 9), of: face, atMs: 0))
    }

    func testAThreadsOlderRepliesComeInAfterItsParent() throws {
        let parent = R.message("p", 1, "parent.png")
        var walk = try walk(R.row([parent, R.message("r9", 9, "r9.png")], older: .more, gap: 1), "r9.png")
        // Not over the replies still to load.
        XCTAssertEqual(walk.step(.older), .load)
        XCTAssertEqual(walk.shown.title, "r9.png")
        let then = R.row([parent, R.message("r5", 5, "r5.png"), R.message("r9", 9, "r9.png")], gap: 1)
        XCTAssertEqual(walk.follow(then), .moved)
        XCTAssertEqual(walk.shown.title, "r5.png")
        XCTAssertEqual(walk.position?.number, 2)
        XCTAssertEqual(walk.position?.all, 3)
        XCTAssertEqual(walk.step(.older), .moved)
        XCTAssertEqual(walk.shown.title, "parent.png")
        XCTAssertFalse(walk.can(.older))
    }

    func testTheOldestAsksForOnePageAndGoesOnWithIt() throws {
        let rows = [R.message("m5", 5, "a.png"), R.message("m6", 6, "b.png")]
        var walk = try walk(R.row(rows, older: .more), "b.png")
        XCTAssertNil(walk.position, "how many is not known")
        XCTAssertNil(walk.older)
        XCTAssertEqual(walk.step(.older), .moved)
        XCTAssertEqual(walk.older, .more)
        XCTAssertEqual(walk.step(.older), .load)
        XCTAssertEqual(walk.follow(R.row(rows, older: .loading)), .stays)
        XCTAssertEqual(walk.older, .loading)
        // Once more while it loads: not asked again, but gone on when it is there.
        XCTAssertEqual(walk.step(.older), .stays)
        XCTAssertEqual(walk.follow(R.row([R.message("m4", 4, "z.png")] + rows)), .moved)
        XCTAssertEqual(walk.shown.title, "z.png")
        XCTAssertEqual(walk.position?.number, 1)
        XCTAssertEqual(walk.step(.older), .stays)
        XCTAssertFalse(walk.can(.older))
    }

    func testAPageWithoutAPictureEndsTheWait() throws {
        let rows = [R.message("m5", 5, "a.png")]
        var walk = try walk(R.row(rows, older: .more), "a.png")
        XCTAssertEqual(walk.step(.older), .load)
        XCTAssertEqual(walk.follow(R.row(rows, older: .loading)), .stays)
        XCTAssertEqual(walk.follow(R.row(rows, older: .more)), .stays)
        // A later page is not the one that was waited for.
        XCTAssertEqual(walk.follow(R.row([R.message("m4", 4, "z.png")] + rows)), .stays)
        XCTAssertEqual(walk.shown.title, "a.png")
    }

    func testAFailedPageStaysAndIsAskedForAgain() throws {
        let rows = [R.message("m5", 5, "a.png"), R.message("m6", 6, "b.png")]
        var walk = try walk(R.row(rows, older: .more), "a.png")
        XCTAssertEqual(walk.step(.older), .load)
        XCTAssertEqual(walk.follow(R.row(rows, older: .loading)), .stays)
        XCTAssertEqual(walk.follow(R.row(rows, older: .failed)), .stays)
        XCTAssertEqual(walk.shown.title, "a.png")
        XCTAssertEqual(walk.older, .failed)
        XCTAssertEqual(walk.step(.older), .load)
        // An unrelated change before the page is on its way: the step still waits.
        XCTAssertEqual(walk.follow(R.row(rows + [R.message("m7", 7, "c.png")], older: .failed)), .stays)
        XCTAssertEqual(walk.follow(R.row([R.message("m4", 4, "z.png")] + rows)), .moved)
        XCTAssertEqual(walk.shown.title, "z.png")
    }

    func testADeletedPictureSaysSoAndTheRowGoesOn() throws {
        let (a, b, c) = (R.message("m1", 1, "a.png"), R.message("m2", 2, "b.png"), R.message("m3", 3, "c.png"))
        for (way, name) in [(Turn.older, "a.png"), (.newer, "c.png")] {
            var walk = try walk(R.row([a, b, c]), "b.png")
            XCTAssertEqual(walk.follow(R.row([a, c, R.message("m4", 4, "new.png")])), .stays)
            XCTAssertEqual(walk.shown.title, "b.png")
            XCTAssertTrue(walk.isGone)
            XCTAssertNil(walk.position)
            XCTAssertEqual(walk.step(way), .moved)
            XCTAssertEqual(walk.shown.title, name)
            XCTAssertFalse(walk.isGone)
        }
    }

    func testAWaitingStepIsForgottenOnceThePictureIsTouched() throws {
        let row = [R.message("m5", 5, "e.png")]
        let then = R.row([R.message("m4", 4, "d.png")] + row)
        var walk = try walk(R.row(row, older: .more), "e.png")
        XCTAssertEqual(walk.step(.older), .load)
        XCTAssertEqual(walk.follow(R.row(row, older: .loading)), .stays)
        walk.stay()
        XCTAssertEqual(walk.follow(then), .stays)
        XCTAssertEqual(walk.shown.title, "e.png")
        XCTAssertEqual(walk.step(.older), .moved)
        XCTAssertEqual(walk.shown.title, "d.png")
    }

    func testANewPictureMovesNothing() throws {
        let (a, b, c) = (R.message("m1", 1, "a.png"), R.message("m2", 2, "b.png"), R.message("m3", 3, "c.png"))
        var walk = try walk(R.row([a, b]), "b.png")
        XCTAssertFalse(walk.can(.newer))
        XCTAssertEqual(walk.follow(R.row([a, b, c])), .stays)
        XCTAssertEqual(walk.shown.title, "b.png")
        XCTAssertEqual(walk.position?.all, 3)
        XCTAssertTrue(walk.can(.newer))
        XCTAssertEqual(walk.follow(R.row([b, c])), .stays)
        XCTAssertEqual(walk.shown.title, "b.png")
        XCTAssertEqual(walk.position?.number, 1)
    }

    /// One of the parent never counts as later than a reply, whatever its clock said.
    func testOneThatIsGoneStandsBehindTheParentOfItsThread() throws {
        let parent = R.message("m", 100, "parent.png")
        let (first, last) = (R.message("m1", 1, "a.png"), R.message("m2", 2, "b.png"))
        var walk = try walk(R.row([parent, first, last], gap: 1), "a.png")
        XCTAssertEqual(walk.follow(R.row([parent, last], gap: 1)), .stays)
        XCTAssertTrue(walk.isGone)
        XCTAssertEqual(walk.step(.older), .moved)
        XCTAssertEqual(walk.shown.title, "parent.png")
    }

    func testAPictureOfAnUnloadedPartIsNotCalledDeleted() throws {
        let last = R.message("m9", 9, "z.png")
        var walk = try walk(R.row([R.message("m1", 1, "a.png"), last]), "a.png")
        // The room loaded anew, from its end.
        XCTAssertEqual(walk.follow(R.row([last], older: .more, from: 9)), .stays)
        XCTAssertFalse(walk.isGone)
        XCTAssertEqual(walk.shown.title, "a.png")
        XCTAssertEqual(walk.step(.newer), .moved)
        XCTAssertEqual(walk.shown.title, "z.png")
        XCTAssertEqual(walk.follow(R.row([], older: .more, from: 9)), .stays)
        XCTAssertTrue(walk.isGone)
    }

    /// Thousands are replaced at once.
    func testALongRowIsFollowed() throws {
        func row(_ prefix: String, from start: Int64) -> [ViewerPicture] {
            let one = R.row([R.message("m", 1, "a.png")]).pictures[0]
            return (0..<4096).map { number in
                ViewerPicture(
                    place: FilePlace(message: "\(prefix)\(number)", number: 0), title: "\(prefix)\(number)",
                    details: nil,
                    file: MessageFile(
                        number: 0, kind: .picture, address: "/\(prefix)\(number)", name: nil, type: nil, bytes: 1),
                    look: one.look, atMs: start + Int64(number))
            }
        }
        let (old, new) = (row("a", from: 0), row("b", from: 4096))
        var walk = try XCTUnwrap(
            PictureWalk(PictureRow(pictures: old, older: .nothing), at: FilePlace(message: "a2048", number: 0)))
        let began = ContinuousClock.now
        _ = walk.follow(PictureRow(pictures: Array(old[..<10]) + new, older: .nothing))
        XCTAssertLessThan(began.duration(to: .now), .seconds(2.5))
        XCTAssertTrue(walk.isGone)
        // Its time gives its place.
        XCTAssertEqual(walk.step(.newer), .moved)
        XCTAssertEqual(walk.shown.title, "b0")
    }

    /// An edit takes another file away: the picture is the same under another number.
    func testAPictureKeepsItsPlaceUnderAnotherNumber() throws {
        var walk = try walk(R.row([R.message("m", 1, "a.png", "b.png", "c.png")]), "b.png")
        XCTAssertEqual(walk.follow(R.row([R.message("m", 1, "b.png", "c.png")])), .stays)
        XCTAssertEqual(walk.shown.title, "b.png")
        XCTAssertEqual(walk.shown.place.number, 0)
        XCTAssertEqual(walk.position?.number, 1)
        // Another key is no other address.
        XCTAssertEqual(walk.follow(R.row([R.message("m", 1, "b.png#key", "c.png")])), .stays)
        XCTAssertEqual(walk.shown.title, "b.png#key")
        XCTAssertFalse(walk.isGone)
    }

    /// Another file has its number then.
    func testAPictureThatIsCutOutOfItsMessageIsGone() throws {
        let (first, last) = (R.message("m1", 1, "x.png"), R.message("m3", 3, "y.png"))
        for (way, name) in [(Turn.older, "a.png"), (.newer, "c.png")] {
            var walk = try walk(R.row([first, R.message("m", 2, "a.png", "b.png", "c.png"), last]), "b.png")
            XCTAssertEqual(walk.follow(R.row([first, R.message("m", 2, "a.png", "c.png"), last])), .stays)
            XCTAssertEqual(walk.shown.title, "b.png")
            XCTAssertTrue(walk.isGone)
            XCTAssertEqual(walk.step(way), .moved)
            XCTAssertEqual(walk.shown.title, name)
        }
    }

    /// Nothing that stood beside it is left.
    func testAPageComesInOnItsSideOfOneThatIsNotLoaded() throws {
        let (a, b, c) = (R.message("m1", 1, "a.png"), R.message("m2", 2, "b.png"), R.message("m3", 3, "c.png"))
        var walk = try walk(R.row([a, b, c]), "a.png")
        _ = walk.follow(R.row([c], older: .more, from: 3))
        XCTAssertEqual(walk.step(.older), .load)
        XCTAssertEqual(walk.follow(R.row([c], older: .loading, from: 3)), .stays)
        XCTAssertEqual(walk.follow(R.row([b, c], older: .more, from: 2)), .stays, "that is a newer one")
        XCTAssertEqual(walk.shown.title, "a.png")
        XCTAssertEqual(walk.step(.newer), .moved)
        XCTAssertEqual(walk.shown.title, "b.png")
    }

    func testOnlyTheWayThatWasTakenLeadsAhead() throws {
        let rows = [R.message("m1", 1, "a.png"), R.message("m2", 2, "b.png"), R.message("m3", 3, "c.png")]
        var walk = try walk(R.row(rows), "a.png")
        XCTAssertNil(walk.ahead)
        XCTAssertEqual(walk.step(.newer), .moved)
        XCTAssertEqual(walk.ahead?.title, "c.png")
        XCTAssertEqual(walk.step(.older), .moved)
        XCTAssertNil(walk.ahead)
    }

    func testWhatIsSaidAtTheOldest() {
        XCTAssertNil(OlderPictures.nothing.words)
        XCTAssertNil(OlderPictures.more.words)
        XCTAssertEqual(OlderPictures.loading.words.map(Texts.english.resolve), "Loading older messages…")
        XCTAssertEqual(
            OlderPictures.failed.words.map(Texts.english.resolve),
            Texts.english.resolve(L10n.room_timeline_history_failed))
    }
}

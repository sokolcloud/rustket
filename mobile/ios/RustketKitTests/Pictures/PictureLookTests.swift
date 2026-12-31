import Foundation
import RustketCore
import XCTest

@testable import RustketKit

private typealias R = RowRecords

/// What a row knows of its pictures, and what it says of them.
final class PictureLookTests: XCTestCase {
    private func face(_ attachments: [Attachment], _ row: ([Attachment]) -> MessageRow = { R.row(attachments: $0) })
        -> RowFace
    {
        RowValue(row(attachments), in: R.context()).face(startsGroup: true)
    }

    private func place(_ width: UInt32?, _ height: UInt32?) -> PicturePlace? {
        face([R.image(width: width, height: height)]).pictures.first?.place
    }

    func testThePlaceComesFromTheRecordAlone() {
        XCTAssertEqual(place(4000, 3000), PicturePlace(width: 280, height: 210))
        XCTAssertEqual(place(nil, nil), PicturePlace(width: 240, height: 180))
        XCTAssertEqual(place(800, nil), PicturePlace(width: 240, height: 180))
        XCTAssertEqual(place(.max, 1), PicturePlace(width: 280, height: 16))
    }

    func testInAQuoteOrACardThereIsHalfTheRoom() {
        for outer in [R.quote(), R.card(title: "Build")] {
            let looks = face([
                outer, R.image(depth: 1, width: 4000, height: 3000), R.image(depth: 1, width: nil),
                R.image(depth: 2, width: 300, height: 4000), R.image(depth: 1, width: 100, height: 60),
            ]).pictures
            XCTAssertEqual(
                looks.map(\.place),
                [(140, 105), (120, 90), (16, 150), (100, 60)].map { PicturePlace(width: $0.0, height: $0.1) })
        }
    }

    func testANarrowerRowShrinksIt() {
        let place = PicturePlace(width: 280, height: 210)
        XCTAssertEqual(place.within(1000), place)
        XCTAssertEqual(place.within(.infinity), place)
        XCTAssertEqual(place.within(140), PicturePlace(width: 140, height: 105))
        XCTAssertEqual(PicturePlace(width: 280, height: 16).within(140), PicturePlace(width: 140, height: 16))
        XCTAssertEqual(place.within(0), PicturePlace(width: 16, height: 16))
    }

    func testAnSvgIsALineFromTheStart() throws {
        for type in ["image/svg+xml", "Image/SVG+XML"] {
            let face = face([R.image(mime: type)])
            XCTAssertEqual(face.pictures, [])
            let file = try XCTUnwrap(face.attachments.first?.file)
            XCTAssertEqual([file.title, file.details], ["cat.png", "121 KB · PNG"])
        }
        // The name says nothing, nor does a type that is not known.
        XCTAssertEqual(face([R.image(name: "table.svg")]).pictures.count, 1)
        XCTAssertEqual(face([R.image(mime: nil)]).pictures.count, 1)
        XCTAssertEqual(face([R.image(url: "")]).pictures, [])
        XCTAssertEqual(face([R.file()]).pictures, [])
    }

    func testEachPictureHasItsAddressAndItsNumber() {
        let looks = face([
            R.image(url: "a", fullUrl: "A"), R.file(), R.quote(), R.image(depth: 1, encrypted: true, url: "b"),
            R.image(url: "c", fullUrl: ""),
        ]).pictures
        XCTAssertEqual(looks.map(\.number), [0, 3, 4])
        XCTAssertEqual(looks.map(\.address), ["a", "b", "c"])
        XCTAssertEqual(looks.first?.original, "A")
        XCTAssertNil(looks.last?.original)
    }

    /// An encrypted one is not brought to the disk by a row.
    func testARowKnowsThatItDrawsTheWholeFile() {
        let looks = face([
            R.image(name: "a.png", url: "a", fullUrl: "a"), R.image(url: "b", fullUrl: "B"),
            R.image(encrypted: true, url: "c#k", fullUrl: "c#k"), R.image(name: nil, url: "d", fullUrl: "d"),
        ]).pictures
        XCTAssertEqual(looks.map(\.whole), [WholeFile(name: "a.png"), nil, nil, WholeFile(name: nil)])
    }

    /// The card that is left out while its link is covered takes no number of another picture.
    func testANumberStaysWhenASpoilerIsShown() {
        let link = "https://example.org/a"
        let row = R.row(
            R.rich(R.block(.paragraph, R.span("x", spoiler: true, link: link))),
            attachments: [R.card(title: "x", link: link), R.image(depth: 1, url: "in"), R.image(url: "out")])
        let value = RowValue(row, in: R.context())
        XCTAssertEqual(value.face(startsGroup: true).pictures.map(\.number), [2])
        XCTAssertEqual(value.face(startsGroup: true, showsSpoilers: true).pictures.map(\.number), [1, 2])
    }

    func testACollapsedRowHasNone() {
        for why in [Collapsed.ignoredAuthor, .blockedAuthor] {
            let value = RowValue(R.row(attachments: [R.image()], collapsed: why), in: R.context())
            XCTAssertEqual(value.face(startsGroup: true).pictures, [])
            XCTAssertEqual(value.face(startsGroup: true, showsAnyway: true).pictures.count, 1)
        }
    }

    // By ear

    private func opening(_ row: MessageRow, _ shown: [PictureShown]? = nil, showsSpoilers: Bool = false) -> [String] {
        let face = RowValue(row, in: R.context()).face(startsGroup: true, showsSpoilers: showsSpoilers)
        let pictures = face.pictures
        let spoken = face.spoken.with(
            shown ?? pictures.map { _ in .bitmap }, of: pictures, files: face.choices.files, .english)
        return spoken.actions.compactMap {
            switch $0.kind {
            case .openPicture(let number): "\(number) \($0.name)"
            case .openFile(let file): "\(file.number) \($0.name)"
            default: nil
            }
        }
    }

    func testEachPictureHasAnActionThatOpensIt() {
        XCTAssertEqual(opening(R.row(attachments: [R.image()])), ["0 Open picture"])
        let three = R.row(attachments: [R.image(name: "a.png"), R.image(name: "b.png"), R.image(name: "a.png")])
        let names = opening(three)
        XCTAssertEqual(names.prefix(2), ["0 Open picture (a.png)", "1 Open picture (b.png)"])
        XCTAssertEqual(Set(names).count, 3, "two of the same name")
        XCTAssertEqual(
            opening(three, [.loading, .failed, .file]), ["0 Open picture (a.png)", "2 Open file (a.png 2)"])
        // A tap in a quote goes to its message, and a covered row shows what it covers first.
        XCTAssertEqual(opening(R.row(attachments: [R.quote(), R.image(depth: 1)])), [])
        let covered = R.row(R.rich(R.block(.paragraph, R.span("secret", spoiler: true))), attachments: [R.image()])
        XCTAssertEqual(opening(covered), [])
        XCTAssertEqual(opening(covered, showsSpoilers: true), ["0 Open picture"])
        // Without the whole file there is nothing to open.
        XCTAssertEqual(opening(R.row(attachments: [R.image(fullUrl: "")])), [])
    }

    /// One that is no picture is opened as any other file, and no two actions of a row sound the same.
    func testWhatIsNoPictureIsOpenedAsAFile() {
        XCTAssertEqual(opening(R.row(attachments: [R.image()]), [.file]), ["0 Open file"])
        // One that has no place of its own.
        let svg = R.image(name: "v.svg", mime: "image/svg+xml")
        XCTAssertEqual(opening(R.row(attachments: [svg])), ["0 Open file"])
        let mixed = R.row(attachments: [R.file(name: "a.pdf"), R.image(name: "b.png"), svg])
        XCTAssertEqual(opening(mixed), ["1 Open picture", "0 Open file", "2 Open file (v.svg)"])
        XCTAssertEqual(opening(mixed, [.file]), ["1 Open file (b.png)", "0 Open file", "2 Open file (v.svg)"])
        XCTAssertEqual(opening(R.row(attachments: [R.image(fullUrl: "")]), [.file]), [])
        XCTAssertEqual(opening(R.row(attachments: [R.quote(), R.image(depth: 1)]), [.file]), [])
    }

    func testTheRowSaysWhatHasFailedAtItsEnd() {
        let spoken = face([R.image()]).spoken
        XCTAssertTrue(spoken.label.contains("Image, cat.png, 121 KB"))
        for quiet in [PictureShown.loading, .bitmap] { XCTAssertEqual(spoken.with([quiet], .english), spoken) }
        let failed = spoken.with([.bitmap, .failed, .failed], .english)
        XCTAssertEqual(failed.label, spoken.label + "\nThe picture did not load. Tap to try again.")
        XCTAssertEqual(failed.actions.map(\.name), ["Retry"] + spoken.actions.map(\.name))
        XCTAssertEqual(failed.actions.first?.kind, .loadPictures)
        let never = spoken.with([.file], .english)
        XCTAssertEqual(never.label, spoken.label + "\nThis file cannot be shown here.")
        XCTAssertEqual(never.actions, spoken.actions)
    }

    /// A message that did not go out, with a picture in what it quotes.
    func testTwoRetriesHaveTwoNames() {
        let spoken = face([R.quote(), R.image(depth: 1)]) {
            R.row(attachments: $0, delivery: .failed(error: ErrorInfo(kind: .network, reason: nil)))
        }.spoken.with([.failed], .english)
        XCTAssertEqual(spoken.actions.prefix(3).map(\.name), ["Retry", "Discard", "Retry (Image)"])
    }

    /// The line of the thread is kept by its place, also where only its mark has made it, and what failed comes after it.
    func testThePicturesOfAMessageWithAThreadAreSaidAfterItsLine() {
        for replies in [UInt64(3), nil] {
            let row = R.row(thread: replies.map { Records.summary($0) }, attachments: [R.image(), R.image()])
            let face = RowValue(row, in: R.context()).face(startsGroup: true, hasThreadText: true)
            let spoken = face.spoken.with([.failed, .file], .english)
            XCTAssertEqual(
                spoken.label.split(separator: "\n").map(String.init),
                [
                    "Bob, 10:30", "hello", "Image, cat.png, 121 KB", "Image, cat.png, 121 KB",
                    "\(replies ?? 0) replies, Draft", "This file cannot be shown here.",
                    "The picture did not load. Tap to try again.",
                ])
            XCTAssertEqual(spoken.actions.count { $0.kind == .openThread }, 1)
            XCTAssertEqual(spoken.actions.count { $0.kind == .loadPictures }, 1)
        }
    }

    func testNothingOfAPictureIsPrinted() throws {
        let look = try XCTUnwrap(face([R.image(name: "n-7Hq", url: "u-7Hq", fullUrl: "f-7Hq")]).attachments.first)
        let picture = try XCTUnwrap(look.file?.picture)
        for value in [look, picture] as [Any] {
            var text = "\(value)" + String(reflecting: value)
            dump(value, to: &text)
            XCTAssertFalse(text.contains("7Hq"), "\(type(of: value))")
        }
    }
}

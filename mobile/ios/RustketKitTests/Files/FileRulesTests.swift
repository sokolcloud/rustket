import Foundation
import RustketCore
import XCTest

@testable import RustketKit

final class FileRulesTests: XCTestCase {
    /// The system's page goes by the ending, which is the sender's.
    func testTheCopyForTheSystemEndsAsItsType() {
        let names: [(String?, String, String)] = [
            ("plan.pdf", "application/pdf", "plan.pdf"), ("PLAN.PDF", "application/pdf", "PLAN.PDF"),
            ("page.html", "application/pdf", "page.html.pdf"), ("page.webarchive", "text/plain", "page.webarchive.txt"),
            ("plan", "application/pdf", "plan.pdf"), (nil, "text/csv", "file.csv"),
            ("a/../x.svg", "text/plain", "x.svg.txt"),
            ("notes.md", "text/markdown", "notes.md.txt"), (nil, "application/json", "file.json.txt"),
        ]
        for (index, (given, type, name)) in names.enumerated() {
            XCTAssertEqual(CopyName.forSystem(given, type: type), name, "\(index)")
        }
        let long = CopyName.forSystem(String(repeating: "a", count: 300) + ".html", type: "text/plain")
        XCTAssertTrue(long.utf8.count == CopyName.most && long.hasSuffix(".txt"))
        for (type, ending) in FileOpening.systems {
            XCTAssertTrue(CopyName.forSystem("x.html", type: type).hasSuffix(".\(ending)"))
        }
    }

    func testACopyWithoutAnEndingGetsThatOfItsType() {
        XCTAssertEqual(CopyName.of("report", type: "application/pdf"), "report.pdf")
        XCTAssertEqual(CopyName.of("v1.2 of it", type: "application/pdf"), "v1.2 of it.pdf")
        XCTAssertEqual(CopyName.of("report.html", type: "application/pdf"), "report.html")
        XCTAssertEqual(CopyName.of(".pdf", type: "application/pdf"), ".pdf.pdf")
        XCTAssertEqual(CopyName.of("report", type: "x/unknown"), "report")
        XCTAssertEqual(CopyName.of("a.\u{212A}ab", type: nil), "a.\u{212A}ab")
    }

    /// The server's own words, with whatever they carry: the page must not go by the sender's ending.
    func testAnyWritingOfATypeGivesItsEnding() {
        for type in ["application/rtf; q=1", "Application/RTF", " application/rtf "] {
            XCTAssertEqual(CopyName.forSystem("letter.html", type: type), "letter.html.rtf")
        }
    }

    /// `invoice`, right to left, `fdp.exe`, back, `.pdf`: a bar would show `invoiceexe.pdf`.
    func testANameShowsWhatItIs() {
        let given = "invoice\u{202E}fdp.exe\u{202C}.pdf"
        XCTAssertEqual(CopyName.of(given, type: "application/pdf"), "invoicefdp.exe.pdf")
        XCTAssertEqual(CopyName.forSystem(given, type: "application/pdf"), "invoicefdp.exe.pdf")
        XCTAssertEqual(CopyName.of("a\u{2028}b\u{2029}.pdf", type: nil), "ab.pdf")
    }

    /// Alone they are the folder itself or the one above it.
    func testDotsThatTheCutLeavesAreNoName() {
        let spaces = String(repeating: " ", count: 300)
        XCTAssertEqual(CopyName.of("..\(spaces)x", type: nil), "file")
        XCTAssertEqual(CopyName.of(".\(spaces)x", type: nil), "file")
        XCTAssertEqual(CopyName.of("..\(spaces)x.pdf", type: nil), "file.pdf")
        XCTAssertEqual(CopyName.of("a..\(spaces)x", type: nil), "a..")
    }

    func testThePlainNameOfAKind() {
        XCTAssertEqual(CopyName.plain("any.jpeg", type: "image/jpeg"), "image.jpeg")
        XCTAssertEqual(CopyName.plain("any", type: "video/mp4"), "video")
        XCTAssertEqual(CopyName.plain("any.pdf", type: nil), "file.pdf")
    }

    func testTheWordsOfADownload() {
        let context = RowRecords.context()
        func words(_ done: UInt64, _ total: UInt64?) -> String? {
            FileWords.progress(.running(done: done, total: total), in: context).map(Texts.english.resolve)
        }
        XCTAssertEqual(words(1_258_291, 3 << 20), "Downloading 1.2 MB of 3.0 MB")
        XCTAssertEqual(words(1_258_291, nil), "Downloading 1.2 MB")
        // What a server can say.
        XCTAssertEqual(words(2048, 1024), "Downloading 2.0 KB")
        XCTAssertEqual(words(0, 0), "Downloading 0 B")
        XCTAssertEqual(words(1024, .max), "Downloading 1.0 KB")
        XCTAssertNil(words(.max, .max))
        XCTAssertNil(FileWords.progress(.idle, in: context))
        XCTAssertEqual(FileWords.share(.running(done: 1, total: 4)), 0.25)
        let unknown: [DownloadState] = [
            .running(done: 1, total: nil), .running(done: 2, total: 1), .running(done: 0, total: 0), .idle,
        ]
        for state in unknown { XCTAssertNil(FileWords.share(state)) }
    }

    /// Whoever keeps room for these words stands still while a file loads.
    func testTheLongestWordsOfADownload() {
        let context = RowRecords.context()
        func words(_ done: UInt64, _ total: UInt64?) -> String? {
            FileWords.longest(.running(done: done, total: total), in: context).map(Texts.english.resolve)
        }
        XCTAssertNil(FileWords.longest(.idle, in: context))
        XCTAssertEqual(words(0, 900), "Downloading 900 B of 900 B")
        XCTAssertEqual(words(0, 5 << 20), "Downloading 1023 KB of 5.0 MB")
        XCTAssertEqual(words(0, 3 << 30), "Downloading 1023 KB of 3.0 GB")
        XCTAssertEqual(words(2 << 20, nil), "Downloading 1023 KB")
        XCTAssertEqual(words(0, nil), "Downloading 1023 KB")
    }

    // What a row and its menu offer

    private func face(_ attachments: Attachment..., covered: Bool = false) -> RowFace {
        let words = RowRecords.rich(RowRecords.block(.paragraph, RowRecords.span("words", spoiler: covered)))
        return RowValue(RowRecords.row(words, attachments: attachments), in: RowRecords.context())
            .face(startsGroup: true)
    }

    private func names(_ face: RowFace) -> [String] { face.spoken.actions.map(\.name) }

    func testOneFileIsOpenedAndSharedWithoutItsName() {
        let one = face(RowRecords.file(name: "plan.pdf"))
        XCTAssertEqual(
            names(one),
            ["Open file", "Quote", "Copy text", "Select text…", "Share file", "More", "Bob: User info"])
        XCTAssertEqual(names(face(RowRecords.file(media: .audio))).first, "Play")
        XCTAssertEqual(names(face(RowRecords.image())).prefix(1), ["Open picture"])
        XCTAssertTrue(names(face(RowRecords.image())).contains("Share file"))
    }

    func testOfSeveralEachHasItsName() {
        let both = face(
            RowRecords.file(name: "a.pdf"), RowRecords.image(name: "p.png"), RowRecords.file(name: "a.pdf"),
            RowRecords.file(name: "gone.pdf", url: ""), RowRecords.quote(), RowRecords.file(name: "q.pdf", depth: 1))
        XCTAssertEqual(both.choices.files.map(\.number), [0, 1, 2], "none without an address, none of a quote")
        XCTAssertEqual(
            both.choices.files.map { Texts.english.resolve($0.share) },
            ["Share a.pdf", "Share p.png", "Share a.pdf 2"])
        let names = names(both).filter { $0.hasPrefix("Open") }
        XCTAssertEqual(names, ["Open picture", "Open file (a.pdf)", "Open file (a.pdf 2)"])
    }

    /// As on the page that shows it.
    func testNoNameMisleadsInAMenuOrTheEar() {
        let name = "../../\u{202E}fdp\u{2028}.\n\u{2066}exe"
        let row = face(
            RowRecords.file(name: name), RowRecords.image(name: "a/\u{200F}"),
            RowRecords.file(name: "x/..", media: .audio))
        XCTAssertEqual(
            row.choices.files.map { Texts.english.resolve($0.share) },
            ["Share \(CopyName.of(name, type: nil))", "Share Image", "Share Audio"])
        XCTAssertEqual(CopyName.of(name, type: nil), "fdp.exe")
        XCTAssertTrue(names(row).contains("Open file (fdp.exe)"))
        let two = face(RowRecords.image(name: name), RowRecords.image(name: "p.png"))
        XCTAssertTrue(names(two).contains("Open picture (fdp.exe)"))
        for face in [row, two] {
            let all = names(face).joined() + face.spoken.label.replacingOccurrences(of: "\n", with: "")
            for sign in ["\u{202E}", "\u{2028}", "\u{2066}", "\u{200F}", "/", "\n"] {
                XCTAssertFalse(all.contains(sign), "\(sign.unicodeScalars.first!.value)")
            }
        }
    }

    func testACoveredRowOffersNoFile() {
        XCTAssertEqual(face(RowRecords.file(), covered: true).choices.files, [])
    }

    func testTheNameOfATapGoesWithTheState() throws {
        let one = face(RowRecords.file(name: "a.mp3", media: .audio), RowRecords.file(name: "b.pdf"))
        let actions = one.spoken.actions
        func now(_ index: Int, _ state: DownloadState, _ sound: SoundModel.Phase? = nil) -> String {
            actions[index].now(state, sound, in: .english).name
        }
        let runs = DownloadState.running(done: 1, total: nil)
        XCTAssertEqual(now(0, .idle), "Play (a.mp3)")
        XCTAssertEqual(now(0, runs), "Cancel download (a.mp3)")
        XCTAssertEqual(now(0, .idle, .playing), "Pause (a.mp3)")
        XCTAssertEqual(now(0, .idle, .paused), "Play (a.mp3)")
        XCTAssertEqual(now(0, .idle, .loading), "Stop loading (a.mp3)")
        XCTAssertEqual(now(1, .idle), "Open file (b.pdf)")
        XCTAssertEqual(now(1, runs), "Cancel download (b.pdf)")
        XCTAssertEqual(now(2, runs), "Quote")
        XCTAssertEqual(
            actions[1].now(.idle, nil, isPreparing: true, in: .english).name, "Stop loading (b.pdf)")
    }

    /// After what copies, before what changes the message.
    func testTheFilesHaveTheirPlaceInTheMenu() {
        let own = face(RowRecords.file(name: "a.pdf")).choices
        let menu = MenuRules.menu([.quote, .copyLink, .pin, .delete], own: own)
        XCTAssertEqual(
            menu.parts,
            [
                .entries([.quote]), .entries([.copyText, .selectText, .copyLink]), .files(own.files), .entries([.pin]),
                .entries([.delete]),
            ])
        XCTAssertEqual(MenuRules.menu([.pin], own: .none).parts, [.entries([.pin])])
        let only = RowChoices(quote: false, copy: false, more: false, files: own.files)
        XCTAssertTrue(only.any)
        XCTAssertFalse(MenuRules.menu([], own: only).isEmpty)
    }

    func testWhyADownloadFailed() {
        let cases: [(FfiError, String, Bool)] = [
            (.Refused(refusal: .fileTooLarge), "This file is too large.", false),
            (.Refused(refusal: .fileHashMismatch), "The decrypted file does not match its checksum", false),
            (.Refused(refusal: .fileKeyMissing), "The key of this encrypted file is not available", true),
            (.Storage(failure: .full), "Not enough disk space", true),
            (.Server(reason: "secret"), "Download failed: The server reported an error.", true),
            (.NotSignedIn, "Download failed: You are not signed in to this workspace.", false),
        ]
        for (index, (error, words, mayPass)) in cases.enumerated() {
            let failure = DownloadFailure(error)
            XCTAssertEqual(Texts.english.resolve(failure.text), words, "\(index)")
            XCTAssertEqual(failure.mayPass, mayPass, "\(index)")
        }
        struct Other: Error {}
        XCTAssertEqual(
            Texts.english.resolve(DownloadFailure(Other()).text), "Download failed: Something went wrong.")
    }

    func testAFileOfAMessage() throws {
        let image = try XCTUnwrap(MessageFile(RowRecords.image(), number: 3))
        XCTAssertEqual(image.kind, .picture)
        XCTAssertEqual(image.number, 3)
        XCTAssertTrue(image.address.hasSuffix("/1/cat.png"), "the whole file")
        XCTAssertEqual(image.bytes, 123_456)
        XCTAssertEqual(MessageFile(RowRecords.file(media: .audio), number: 0)?.kind, .audio)
        XCTAssertNil(MessageFile(RowRecords.quote(), number: 0))
        XCTAssertNil(MessageFile(RowRecords.removed(), number: 0))
    }
}

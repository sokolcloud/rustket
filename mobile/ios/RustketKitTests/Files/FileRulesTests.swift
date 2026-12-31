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

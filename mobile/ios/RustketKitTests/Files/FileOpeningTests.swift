import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// How a loaded file is opened: by the server's type and by its first bytes.
final class FileOpeningTests: XCTestCase {
    private static let old = Data([0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1])
    private static let zip = Data([0x50, 0x4B, 0x03, 0x04])
    private static let office = "application/vnd.openxmlformats-officedocument"

    private func text(_ words: String) -> Data { Data(words.utf8) }

    private func opening(_ type: String?, _ start: Data, _ bytes: UInt64? = nil) -> FileOpening {
        FileOpening.of(type, start: start, bytes: bytes ?? UInt64(start.count))
    }

    func testHowEachTypeIsOpened() {
        let words = text("words")
        let cases: [(FileOpening, [(String?, Data)])] = [
            (
                .viewer,
                [
                    ("image/png", words), ("image/jpeg", words), ("image/gif", words), ("image/webp", words),
                    (" IMAGE/PNG; q=1", words),
                ]
            ),
            (.player, [("audio/mpeg", words), ("audio/ogg", words)]),
            (.video, [("video/mp4", words), ("video/quicktime", words)]),
            (
                .system,
                [
                    ("application/pdf", text("%PDF-1.4")), ("application/pdf", Data(count: 1019) + text("%PDF-")),
                    ("application/rtf", text(#"{\rtf1"#)), ("text/rtf", text(#"{\rtf"#)),
                    ("application/msword", Self.old), ("application/vnd.ms-excel", Self.old),
                    ("application/vnd.ms-powerpoint", Self.old), ("\(Self.office).wordprocessingml.document", Self.zip),
                    ("\(Self.office).spreadsheetml.sheet", Self.zip),
                    ("\(Self.office).presentationml.presentation", Self.zip),
                    ("text/plain", words), ("text/plain; charset=utf-8", words), ("TEXT/PLAIN", words),
                    ("text/plain;text/html", words), ("text/csv", words), ("text/tab-separated-values", words),
                    ("text/markdown", words), ("application/json", text("{}")), ("text/x-log", words),
                    // Words, whatever they are about: the copy is a text.
                    ("text/plain", text("<html>")), ("text/markdown", text("<h1>")),
                ]
            ),
            (.unreadable, [("text/plain", Data()), ("text/csv", Data()), ("application/json", Data())]),
            (
                .share,
                [
                    (nil, words), ("", words), ("image/svg+xml", words), ("IMAGE/SVG+XML; x", words),
                    ("text/html", words), ("text/html;charset=text/plain", words), ("application/xhtml+xml", words),
                    ("application/x-webarchive", words), ("multipart/related", words), ("message/rfc822", words),
                    ("text/xml", words), ("application/xml", words), ("application/octet-stream", words),
                    ("application/zip", Self.zip), ("application/x-msdownload", words), ("image/heic", words),
                    ("text/vcard", words), ("text/calendar", words), ("model/vnd.usdz+zip", Self.zip),
                    ("../../x", words), ("application/pdf\nX: 1", text("%PDF-")),
                ]
            ),
        ]
        for (wanted, files) in cases {
            for (index, (type, start)) in files.enumerated() {
                XCTAssertEqual(opening(type, start), wanted, "\(wanted) \(index)")
            }
        }
        XCTAssertEqual(Set(cases.map(\.0)), Set(FileOpening.allCases))
        for type in FileOpening.systems.keys { XCTAssertEqual(FileOpening.of(type), .system) }
    }

    func testWhatItsBytesDoNotBearOutIsShared() {
        let web = text("<html>")
        let cases: [(String, Data)] = [
            // iOS 26 shows these as a page, and loads what that asks for.
            ("application/rtf", web), ("text/rtf", text(" {\\rtf1")), ("text/rtf", text("\u{FEFF}{\\rtf1")),
            ("application/rtf", Data()), ("application/pdf", web), ("application/pdf", Data()),
            ("application/pdf", Data(count: 1020) + text("%PDF-")), ("application/msword", web),
            ("application/msword", Self.zip), ("application/vnd.ms-excel", Data(Self.old.prefix(7))),
            ("\(Self.office).wordprocessingml.document", web), ("\(Self.office).spreadsheetml.sheet", Self.old),
            ("\(Self.office).presentationml.presentation", text("PK")),
            ("text/plain", Data([0x61, 0, 0x62])), ("text/csv", Data(repeating: 0x61, count: 4095) + Data([0])),
            ("text/markdown", Data([0x89, 0x50, 0])),
        ]
        for (index, (type, start)) in cases.enumerated() {
            XCTAssertEqual(opening(type, start), .share, "\(index)")
        }
    }

    func testATextHasALimitAndMayBeWide() {
        for mark in [[0xFF, 0xFE], [0xFE, 0xFF]] as [[UInt8]] {
            XCTAssertEqual(opening("text/plain", Data(mark + [0x61, 0])), .system)
        }
        XCTAssertEqual(opening("text/plain", text("a"), 5 << 20), .system)
        XCTAssertEqual(opening("text/plain", text("a"), 5 << 20 + 1), .share)
        XCTAssertEqual(opening("text/csv", Data([0xFF, 0xFE, 0x61, 0]), 5 << 20 + 1), .share)
        XCTAssertEqual(opening("application/pdf", text("%PDF-"), 500 << 20), .system)
        // Only so much of it is looked at.
        XCTAssertEqual(opening("text/plain", Data(repeating: 0x61, count: 4096) + Data([0])), .system)
    }

    /// It names addresses that the system's player asks.
    func testAListOfWhatIsToBePlayedIsNeverPlayed() {
        let types = [
            "audio/mpegurl", "audio/x-mpegurl", "application/x-mpegurl", "application/vnd.apple.mpegurl",
            "audio/x-scpls", "video/x-mpegurl", "video/vnd.mpegurl", "audio/x-pls", "video/x-ms-asx", "audio/x-ms-wax",
        ]
        for type in types { XCTAssertEqual(opening(type, text("ID3")), .share, type) }
        let starts = [
            "#EXTM3U", "\u{FEFF}#EXTM3U\n", " \r\n\t#EXTM3U", "\u{FEFF} \n#extm3u", "[playlist]", "[Playlist]\n",
            "<asx>",
            "\n<?xml", "   ",
        ]
        for type in ["audio/mpeg", "video/mp4"] {
            for start in starts { XCTAssertEqual(opening(type, text(start)), .share, "\(type) \(start)") }
            XCTAssertNotEqual(opening(type, Data([0, 0, 0, 0x18]) + text("ftypmp42")), .share)
            XCTAssertNotEqual(opening(type, Data()), .share)
        }
    }

    func testOfAFileOnTheDisk() async throws {
        let disk = FakeDisk()
        func opening(_ type: String) async throws -> FileOpening {
            try await FileOpening.of(LocalFile(path: "/a", type: type, bytes: 9), on: disk)
        }
        disk["/a"] = text("%PDF-1.7")
        let pdf = try await opening("application/pdf")
        XCTAssertEqual(pdf, .system)
        disk.breaksPDF("/a")
        let broken = try await opening("application/pdf")
        XCTAssertEqual(broken, .unreadable)
        let written = try await opening("Application/PDF; q=1")
        XCTAssertEqual(written, .unreadable)
        let words = try await opening("text/plain")
        XCTAssertEqual(words, .system)
        disk["/a"] = nil
        do {
            _ = try await opening("video/mp4")
            XCTFail("it is gone")
        } catch { XCTAssertEqual(error as? FfiError, .Storage(failure: .other)) }
    }
}

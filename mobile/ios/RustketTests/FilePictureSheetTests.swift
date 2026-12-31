import AVKit
import QuickLook
import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Files in every state, and the pages that show one, for a person to look at: written into the folder that
/// `RUSTKET_ROW_PICTURES` names, and skipped without it.
@MainActor
final class FilePictureSheetTests: FileTestCase {
    private struct Look {
        let name: String
        let language: TextLanguage
        let size: UIContentSizeCategory
        let style: UIUserInterfaceStyle
        var isTurned = false
    }

    private static let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge
    private static let looks = [
        Look(name: "en", language: .en, size: .large, style: .light),
        Look(name: "ru-dark", language: .ru, size: .large, style: .dark),
        Look(name: "en-largest", language: .en, size: largest, style: .light),
        Look(name: "ru-largest-dark", language: .ru, size: largest, style: .dark),
        Look(name: "en-right-to-left", language: .en, size: .large, style: .light, isTurned: true),
    ]

    private var folder = ""

    private func dress(_ look: Look) {
        stage.window.overrideUserInterfaceStyle = look.style
        if look.isTurned { stage.window.traitOverrides.layoutDirection = .rightToLeft }
    }

    private func keep(_ name: String) async throws {
        try await Task.sleep(for: .milliseconds(700))
        try XCTUnwrap(stage.picture().pngData()).write(
            to: URL(fileURLWithPath: folder).appendingPathComponent("file-\(name).png"))
    }

    private func end() async throws {
        files.end()
        try await stage.close()
        stage = nil
    }

    func testEveryState() async throws {
        folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"] ?? ""
        guard !folder.isEmpty else { throw XCTSkip("no folder for the pictures") }
        let rows: [(String, String, FileMedia)] = [
            ("idle", "minutes of the meeting.pdf", .other), ("size", "plan of the garden.pdf", .other),
            ("unknown", "notes.txt", .other), ("failed", "a table of boxes.csv", .other), ("film", "ball.mp4", .video),
            ("sound", "bell over the town.wav", .audio), ("playing", "second bell.wav", .audio),
            ("broken", "third bell.wav", .audio),
        ]
        for look in Self.looks {
            let step = look.size == .large ? 4 : 1
            let parts = stride(from: 0, to: 8, by: step).map { Array(rows[$0..<$0 + step]) }
            for (number, part) in parts.enumerated() {
                files.set("/plan of the garden.pdf", .held(done: 1_200_000, total: 3_400_000))
                files.set("/notes.txt", .held(done: 0, total: 0))
                files.set("/a table of boxes.csv", .fails(.NotConnected))
                give("second bell.wav", Self.wav(95), "audio/wav")
                give("third bell.wav", Data(repeating: 7, count: 3000), "audio/wav")
                let messages = part.enumerated().map {
                    file($1.0, $1.1, $1.2, at: 2_000_000 + Int64($0), size: $1.0 == "unknown" ? nil : 3_400_000)
                }
                try await open(messages, look.language, size: look.size)
                dress(look)
                // The one that plays is the last: each new one stops it.
                for id in ["size", "unknown", "failed", "broken", "playing"] {
                    guard part.contains(where: { $0.0 == id }) else { continue }
                    acts.tapFile(at(id))
                    try await Task.sleep(for: .milliseconds(300))
                }
                if part.contains(where: { $0.0 == "playing" }) {
                    try await waitUntil("it plays") { self.model.files.sound(at: self.at("playing")) == .playing }
                    model.files.seek(at: at("playing"), to: 35)
                }
                try await keep("rows-\(look.name)-\(number)")
                if step > 1, part.contains(where: { $0.0 == "broken" }) {
                    acts.tapFile(at("broken"))
                    try await keep("rows-\(look.name)-broken")
                }
                try await end()
            }
        }
    }

    func testEveryPage() async throws {
        folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"] ?? ""
        guard !folder.isEmpty else { throw XCTSkip("no folder for the pictures") }
        for look in Self.looks {
            give("plan.pdf", Self.pdf("The plan of the garden"), "application/pdf")
            try give(mock: "ball.mp4", "video/mp4")
            give("torn.pdf", Data("%PDF-1.4 torn".utf8), "application/pdf")
            give("no film.mp4", Data(repeating: 7, count: 4000), "video/mp4")
            give("a sound under another name.bin", Self.wav(95), "audio/wav")
            let names: [(String, String)] = [
                ("document", "plan.pdf"), ("film", "ball.mp4"), ("unreadable", "torn.pdf"), ("no-film", "no film.mp4"),
                ("player", "a sound under another name.bin"),
            ]
            for (what, name) in names {
                try await open([file("f", name)], look.language, size: look.size)
                dress(look)
                acts.tapFile(at("f"))
                try await waitUntil("the page of \(what)") { self.presented.count == 1 }
                try await Task.sleep(for: .milliseconds(what == "document" ? 2500 : 600))
                if what == "player" { model.files.seek(at: at("f"), to: 35) }
                try await keep("page-\(what)-\(look.name)")
                model.closeOver()
                try await waitNothing()
                try await stage.close()
                stage = nil
            }
            // The entries of the menu, by its sheet.
            try await open([file("f", "plan.pdf")], look.language, size: look.size)
            dress(look)
            acts.more("f", 2_000_000, nil)
            try await waitUntil("the menu") { self.presented.count == 1 }
            try await keep("menu-\(look.name)")
            model.closeOver()
            try await stage.close()
            stage = nil
        }
    }
}

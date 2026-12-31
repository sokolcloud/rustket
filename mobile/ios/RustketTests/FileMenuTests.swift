import QuickLook
import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// "Share" of a file in the menu of its message. Until the system has told the menu's end the room counts as covered.
@MainActor
final class FileMenuTests: FileTestCase {
    private func openRow(_ row: MessageRow) async throws {
        give("a.pdf", Self.pdf(), "application/pdf")
        files.set("/large/p", Self.png(Self.red))
        try await open(words(0..<3) + [row])
    }

    /// Loads it, and leaves it.
    private func load(_ id: String) async throws {
        if id == "p" { acts.openPicture(at(id)) } else { acts.tapFile(at(id)) }
        try await waitUntil("it is loaded") {
            guard let file = self.model.file(at: self.at(id)) else { return false }
            return self.model.files.account.downloads.isThere(file) && self.presented.count == 1
        }
        model.closeOver()
        try await waitNothing()
    }

    func testAFingerOnTheMenusShareOpensTheSheet() async throws {
        for isLoaded in [false, true] {
            for row in [file("f", "a.pdf"), picture("p", at: 2_000_000)] {
                let what = "\(row.id), loaded \(isLoaded)"
                try await openRow(row)
                if isLoaded { try await load(row.id) }
                let place = try line(row.id)
                try await rest(at: CGPoint(x: place.midX, y: place.midY))
                try await waitUntil("\(what): the menu") { !self.labels("Share file").isEmpty }
                // It still moves.
                try await Task.sleep(for: .milliseconds(700))
                let entry = try XCTUnwrap(labels("Share file").first)
                let middle = entry.convert(CGPoint(x: entry.bounds.midX, y: entry.bounds.midY), to: nil)
                try await TestFinger.tap(middle, in: try XCTUnwrap(entry.window))
                try await page(UIActivityViewController.self)
                XCTAssertEqual(copies, 1, what)
                model.closeOver()
                try await waitNothing(what)
                try await stage.close()
                stage = nil
            }
        }
    }

    /// The menu of the system's calls, with "Share" chosen in it.
    private func choose() async throws -> MadeMenu {
        let menu = try XCTUnwrap(try MadeMenu(try XCTUnwrap(stage.controller), on: "m:f"))
        try await menu.open(over: stage.page)
        let entry = try XCTUnwrap(
            try menu.actions().first { $0.accessibilityIdentifier == "menu.shareFile.0" })
        entry.performWithSender(nil, target: nil)
        return menu
    }

    func testTheSheetWaitsForAMenuThatTakesItsTime() async throws {
        for isLoaded in [false, true] {
            // Also when the system never tells its end.
            for isTold in [true, false] {
                try await openRow(file("f", "a.pdf"))
                if isLoaded { try await load("f") }
                let menu = try await choose()
                try await Task.sleep(for: .milliseconds(1000))
                XCTAssertNil(handed, "the menu is still there")
                try await menu.fades()
                try await Task.sleep(for: .milliseconds(1200))
                if isTold { menu.ends() }
                try await page(UIActivityViewController.self)
                model.closeOver()
                try await waitNothing()
                try await stage.close()
                stage = nil
            }
        }
    }

    func testWhoHasGoneElsewhereMeanwhileGetsNoSheet() async throws {
        try await openRow(file("f", "a.pdf"))
        let room = model
        let menu = try await choose()
        try await menu.fades()
        stage.app.openThread(of: "w0", in: room)
        menu.ends()
        try await Task.sleep(for: .milliseconds(1500))
        XCTAssertNil(room.files.handed)
        XCTAssertEqual(presented.count, 0)
        XCTAssertEqual(stage.account.downloads.count, 0)
    }

    /// One thing at a time: the last one.
    func testAnotherFileTakesItsPlace() async throws {
        give("a.pdf", Self.pdf(), "application/pdf")
        give("b.pdf", Self.pdf(), "application/pdf")
        try await open([file("f", "a.pdf"), file("g", "b.pdf", at: 2_000_001)])
        let menu = try await choose()
        try await menu.fades()
        files.set("/b.pdf", .held(done: 1, total: 10))
        acts.tapFile(at("g"))
        menu.ends()
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(stage.account.downloads.map(\.url), ["/b.pdf"])
        give("b.pdf", Self.pdf(), "application/pdf")
        try await page(QLPreviewController.self)
        XCTAssertEqual(handed?.place.message, "g")
        model.closeOver()
        try await waitNothing()
    }

    /// What is chosen there may ask for the room that lay under the sheet. The list looks twice a second for what lies
    /// over it, and in each frame of a movement: without one it is told only here.
    func testAChoiceInTheSheetFindsTheRoomFree() async throws {
        try await openRow(file("f", "a.pdf"))
        var wasCovered: Bool?
        acts.quote = { [model] _, _ in wasCovered = model.reading.isUnderSomething }
        UIView.setAnimationsEnabled(false)
        defer { UIView.setAnimationsEnabled(true) }
        for _ in 0..<6 {
            wasCovered = nil
            acts.more("f", 2_000_000, nil)
            let sheet = try await page(HostedPage.self)
            try await waitUntil("the entry") { Ear.element("menu.quote", in: sheet.view) != nil }
            try await waitUntil("the room knows of it") { self.model.reading.isUnderSomething }
            XCTAssertTrue(try XCTUnwrap(Ear.element("menu.quote", in: sheet.view)).activate())
            try await waitUntil("chosen") { wasCovered != nil }
            XCTAssertEqual(wasCovered, false)
            try await waitNothing()
        }
    }
}

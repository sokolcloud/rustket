import QuickLook
import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The line of a file in a room: a button, whose state is drawn alone.
@MainActor
final class FileLineTests: FileTestCase {
    func testAWordOfProgressDrawsNoRowAndMovesNoLine() async throws {
        for isLast in [false, true] {
            files.set("/plan", .held(done: 0, total: 5 << 20))
            // Neither its size nor its kind is known: the line under its name is there all the same.
            let below = isLast ? [] : words(9..<14, at: 3_000_000)
            try await open(words(0..<8) + [file("f", "plan", size: nil)] + below)
            let recorder = TimelineRecorder(try XCTUnwrap(stage.controller))
            recorder.start()
            let before = try stage.now()
            XCTAssertNotNil(before.lines["m:f"])
            var (rows, lines, words) = (0, 0, 0)
            RowView.heard = { _ in rows += 1 }
            FileLine.heard = { _ in lines += 1 }
            FileDetails.heard = { words += 1 }
            try await tap("f")
            for part in 1...5 {
                let done = UInt64(part) * 1000 * 1000
                files.set("/plan", .held(done: done, total: 5 << 20))
                let running = DownloadState.running(done: done, total: 5 << 20)
                let said = FileWords.progress(running, in: try XCTUnwrap(acts.context)).map(stage.shown.texts.resolve)
                try await waitUntil("word \(part)") { (try? self.value("f")) == said }
                try await stage.frames(10)
            }
            XCTAssertGreaterThanOrEqual(words, 5, "the words change")
            XCTAssertEqual([rows, lines], [0, 0], "last: \(isLast)")
            stands(recorder, before, "last: \(isLast)")
            (RowView.heard, FileLine.heard, FileDetails.heard) = (nil, nil, nil)
            files.end()
            try await stage.close()
            stage = nil
        }
    }

    /// Where its words need more than one line the row grows once, when it begins.
    func testNoWordOfProgressMovesALineOfLargeText() async throws {
        let total: UInt64 = 5 << 20
        files.set("/plan.pdf", .held(done: 1, total: total))
        try await open(words(0..<3) + [file("f", "plan.pdf")], size: .accessibilityExtraExtraExtraLarge)
        acts.tapFile(at("f"))
        try await waitUntil("under way") { (try? self.value("f"))?.isEmpty == false }
        // The list goes to its new end in steps.
        var before = try stage.now()
        for _ in 0..<10 {
            try await stage.frames(20)
            let now = try stage.now()
            if now.lines == before.lines { break }
            before = now
        }
        var lengths: Set<Int> = []
        for done in [999, 1000 * 1000, 1_048_575, 3 << 20, 5_242_000] as [UInt64] {
            files.set("/plan.pdf", .held(done: done, total: total))
            let said = FileWords.progress(.running(done: done, total: total), in: try XCTUnwrap(acts.context))
                .map(stage.shown.texts.resolve)
            lengths.insert(said?.count ?? 0)
            try await waitUntil("its word") { (try? self.value("f")) == said }
            try await stage.frames(10)
            XCTAssertEqual(try stage.now().lines["m:f"], before.lines["m:f"])
        }
        XCTAssertGreaterThan(lengths.count, 1)
    }

    func testTheWholeWidthOfTheLineIsTheButton() async throws {
        try await open(words(0..<3) + [file("f", "a.pdf", size: nil)])
        XCTAssertGreaterThanOrEqual(try line("f").height, 44)
        for part in [0.02, 0.5, 0.97] as [CGFloat] {
            files.set("/a.pdf", .held(done: 1, total: 10))
            let old = stage.account.downloads.count
            let held = try await tap("f", at: part)
            try await waitUntil("asked at \(part), held for \(held)") { self.stage.account.downloads.count == old + 1 }
            // And stops by the next one.
            try await tap("f", at: part)
            try await waitUntil("stopped") { (try? self.value("f")) == "" }
        }
        XCTAssertNil(handed)
    }

    /// "Cancel", and at once again.
    func testAfterACancelItLoadsAnewAndOpensOnce() async throws {
        files.set("/a.pdf", .held(done: 1, total: 10))
        try await open([file("f", "a.pdf")])
        var said: [LocalizedText] = []
        Say.said = { said.append($0) }
        for _ in 0..<3 { acts.tapFile(at("f")) }
        XCTAssertEqual(said, [L10n.mobile_error_cancelled])
        give("a.pdf", Self.pdf(), "application/pdf")
        try await waitUntil("opened") { self.presented.count == 1 }
        model.closeOver()
        try await waitNothing()
    }

    func testAFailureSaysWhyHoldsTheListAndATapTriesAgain() async throws {
        files.set("/a.pdf", .fails(.NotConnected))
        try await open(words(0..<30) + [file("f", "a.pdf")] + words(31..<33, at: 3_000_000))
        var said: [LocalizedText] = []
        Say.said = { said.append($0) }
        let before = try stage.now()
        try await tap("f")
        try await waitUntil("it says why") { (try? self.value("f"))?.isEmpty == false }
        try await stage.frames(20)
        let after = try stage.now()
        // The list stood at its end, and stays there: only what is above goes up.
        let (low, high) = (try XCTUnwrap(before.lines["m:w32"]), try XCTUnwrap(after.lines["m:w32"]))
        XCTAssertEqual(high.lowerBound, low.lowerBound, accuracy: 0.1)
        XCTAssertEqual(said, [DownloadFailure(FfiError.NotConnected).text])
        XCTAssertEqual(try value("f"), stage.shown.texts.resolve(DownloadFailure(FfiError.NotConnected).text))
        XCTAssertEqual(try row("f").actions.first?.name, "Open file")
        give("a.pdf", Self.pdf(), "application/pdf")
        try await tap("f")
        try await waitUntil("opened") { self.presented.count == 1 }
        model.closeOver()
        try await waitNothing()
        // Under its page the row cannot be read.
        try await waitUntil("its word is gone") { (try? self.value("f")) == "" }
    }

    func testInAQuoteAndUnderASpoilerTheTapBelongsToThose() async throws {
        let quoted = Records.message(
            "q", at: 2_000_000,
            attachments: [RowRecords.quote(id: "w0"), RowRecords.file(name: "a.pdf", depth: 1, url: "/a.pdf")])
        let covered = Records.message(
            "c", at: 2_000_001,
            body: RowRecords.rich(RowRecords.block(.paragraph, RowRecords.span("secret", spoiler: true))),
            attachments: [RowRecords.file(name: "b.pdf", url: "/b.pdf")])
        try await open(words(0..<2) + [quoted, covered])
        try await tap("c")
        try await waitUntil("uncovered") {
            (try? self.row("c"))?.actions.contains { $0.name == "Open file" } == true
        }
        try await tap("q")
        try await waitUntil("at the quoted one") { self.model.reading.lit == "m:w0" }
        XCTAssertEqual(stage.account.downloads.count, 0)
        XCTAssertFalse(try row("q").actions.contains { $0.name.contains("file") })
    }

    /// Without an address there is nothing to load.
    func testALineWithoutAFileIsNoButton() async throws {
        let empty = Records.message("e", at: 2_000_000, attachments: [RowRecords.file(name: "a.pdf", url: "")])
        try await open([empty])
        try await tap("e")
        try await stage.frames(10)
        XCTAssertEqual(stage.account.downloads.count, 0)
        XCTAssertEqual(try value("e"), "")
    }

    func testByEarEachStateHasItsWordsAndItsName() async throws {
        files.set("/a.pdf", .held(done: 1 << 20, total: 3 << 20))
        let clock = ManualClock()
        try await open([file("f", "a.pdf")], clock: clock.model)
        XCTAssertEqual(try row("f").actions.map(\.name).filter { $0.contains("file") }, ["Open file", "Share file"])
        var said: [LocalizedText] = []
        Say.said = { said.append($0) }
        try XCTUnwrap(try row("f").actions.first).act()
        try await waitUntil("under way") { (try? self.value("f")) == "Downloading 1.0 MB of 3.0 MB" }
        XCTAssertEqual(said, [], "not at once")
        XCTAssertEqual(try row("f").actions.first?.name, "Cancel download")
        clock.advance(by: RoomFiles.quiet)
        try await waitUntil("told after a moment") { said.count == 1 }
        XCTAssertEqual(stage.shown.texts.resolve(try XCTUnwrap(said.first)), "Downloading 1.0 MB of 3.0 MB")
        try XCTUnwrap(try row("f").actions.first).act()
        try await waitUntil("stopped") { (try? self.value("f")) == "" }
        XCTAssertEqual(said.last, L10n.mobile_error_cancelled)
    }

    /// It is loaded, and the system still reads it.
    func testWhatIsPreparedIsUnderWayUntilItsPageIsThere() async throws {
        give("a.pdf", Self.pdf(), "application/pdf")
        try await open(words(0..<3) + [file("f", "a.pdf")])
        let (first, second) = (Gate(), Gate())
        let late = LatePages(QLPreviewController.self) { await ($0 == 1 ? first : second).pass() }
        defer {
            first.open()
            second.open()
            late.end()
        }
        var said: [LocalizedText] = []
        Say.said = { said.append($0) }
        try await tap("f")
        try await waitUntil("it is prepared") { (try? self.value("f")) == "Preparing…" }
        try await waitUntil("its action") { (try? self.row("f"))?.actions.first?.name == "Stop loading" }
        try await tap("f")
        try await waitUntil("ended") { (try? self.value("f")) == "" }
        XCTAssertNil(handed)
        XCTAssertEqual(said, [L10n.mobile_error_cancelled])
        first.open()
        try await waitUntil("it came") { !self.presented.isEmpty }
        try await waitNothing()
        try await tap("f")
        try await waitUntil("it is prepared") { (try? self.value("f")) == "Preparing…" }
        let list = try XCTUnwrap(stage.controller?.view)
        second.open()
        try await waitUntil("its page") { self.presented.count == 1 }
        try await waitUntil("under it the row stands still") {
            Ear.elements(list).first { $0.id == "row.f" }?.object.accessibilityValue ?? "" == ""
        }
        model.closeOver()
        try await waitNothing()
    }

    // The menu

    func testTheMenuSharesEachFileByItsName() async throws {
        let two = Records.message(
            "f", at: 2_000_000,
            attachments: [
                RowRecords.file(name: "a.pdf", url: "/a.pdf"),
                RowRecords.image(name: "p.png", url: "/s", fullUrl: "/p"),
            ])
        give("a.pdf", Self.pdf(), "application/pdf")
        try await open([two])
        let menu = try XCTUnwrap(try MadeMenu(try XCTUnwrap(stage.controller), on: "m:f"))
        let entries = try menu.actions().filter { $0.accessibilityIdentifier?.hasPrefix("menu.shareFile") == true }
        XCTAssertEqual(entries.map(\.title), ["Share a.pdf", "Share p.png"])
        XCTAssertEqual(entries.map(\.accessibilityIdentifier), ["menu.shareFile.0", "menu.shareFile.1"])
        entries[0].performWithSender(nil, target: nil)
        let sheet = try await page(UIActivityViewController.self)
        XCTAssertEqual(sheet.overrideUserInterfaceStyle, .unspecified, "as light as the room")
        try await waitUntil("its row stands still") { !self.model.files.isPreparing(self.at("f")) }
        XCTAssertEqual(copies, 1)
        var heard: [UIView] = []
        Say.heard = { heard.append($0) }
        sheet.completionWithItemsHandler?(.copyToPasteboard, true, nil, nil)
        sheet.dismiss(animated: true)
        try await waitNothing()
        try await waitUntil("VoiceOver is back") { heard.last === self.stage.controller?.cell("m:f") }
    }

    func testTheSheetOfTheMenuSharesToo() async throws {
        give("a.pdf", Self.pdf(), "application/pdf")
        try await open([file("f", "a.pdf")])
        acts.more("f", 2_000_000, nil)
        let sheet = try await page(HostedPage.self)
        try await waitUntil("the entry") { Ear.element("menu.shareFile.0", in: sheet.view) != nil }
        XCTAssertTrue(try XCTUnwrap(Ear.element("menu.shareFile.0", in: sheet.view)).activate())
        try await waitUntil("the system's sheet") { self.presented.first is UIActivityViewController }
        XCTAssertEqual(presented.count, 1)
        model.closeOver()
        try await waitNothing()
    }
}

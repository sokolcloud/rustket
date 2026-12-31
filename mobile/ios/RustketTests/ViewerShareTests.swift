import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// "Share" in the viewer: the system's sheet, and what is left when it goes.
@MainActor
final class ViewerShareTests: ViewerTestCase {
    private var sheet: UIActivityViewController? { presented.lazy.compactMap { $0 as? UIActivityViewController }.first }

    private var copies: Int {
        let folder = files.folder.appendingPathComponent("shared")
        return (try? FileManager.default.contentsOfDirectory(atPath: folder.path).count) ?? 0
    }

    private func waitSheet() async throws -> UIActivityViewController {
        try await waitUntil("the sheet") { self.sheet.map { !$0.isBeingPresented && $0.view.window != nil } ?? false }
        return try XCTUnwrap(sheet)
    }

    func testTheSheetComesOverTheViewerAndEveryEndClosesIt() async throws {
        serve(2)
        try await open(rows(2))
        let page = try await show("p1")
        let ways: [(String, (UIActivityViewController) -> Void)] = [
            // The system takes it away and says so, or takes it away and says nothing.
            (
                "done",
                { sheet in
                    sheet.completionWithItemsHandler?(.copyToPasteboard, true, nil, nil)
                    sheet.dismiss(animated: true)
                }
            ),
            ("without a word", { $0.dismiss(animated: false) }),
        ]
        for (what, way) in ways {
            try await hit("viewer.share")
            let sheet = try await waitSheet()
            XCTAssertEqual(presented.count, 2, "one sheet over the viewer")
            XCTAssertTrue(sheet.presentingViewController === page)
            XCTAssertEqual(copies, 1)
            // The system shows it once, however long it takes.
            try await Task.sleep(for: .milliseconds(500))
            XCTAssertEqual(presented.count, 2)
            way(sheet)
            try await waitUntil("\(what): it has gone") { self.sheet == nil && self.model.files.handed == nil }
            try await waitUntil("\(what): no copy is left") { self.copies == 0 }
            try await Task.sleep(for: .milliseconds(300))
            XCTAssertNil(sheet.presentingViewController, "\(what): it comes again")
            XCTAssertTrue(viewer != nil && presented.count == 1, what)
        }
        // A finger beside the sheet closes that at most.
        try await hit("viewer.share")
        _ = try await waitSheet()
        try await drag(from: CGPoint(x: 200, y: 150), by: CGVector(dx: 0, dy: 330))
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertNotNil(viewer)
        XCTAssertTrue(self.page === page)
    }

    func testWhileTheFileLoadsTheButtonSaysSoAndStartsNothingMore() async throws {
        files.set("/large/p0", .held(done: 1 << 20, total: 100 << 20))
        try await open([picture("p0", at: 1000, size: 100 << 20)])
        try await show("p0", isThere: false)
        try await hit("viewer.share")
        try await waitUntil("it says so") {
            (self.element("viewer.share")?.object.accessibilityValue ?? "").contains("MB")
        }
        let said = try await waitElement("viewer.said")
        XCTAssertTrue(said.label.contains("100 MB"))
        for _ in 0..<3 { element("viewer.share")?.activate() }
        XCTAssertEqual(stage.account.downloads.count, 1)
        files.set("/large/p0", Self.png(Self.red))
        _ = try await waitSheet()
        try await waitUntil("it says nothing more") {
            (self.element("viewer.share")?.object.accessibilityValue ?? "").isEmpty
        }
        XCTAssertEqual(stage.account.downloads.count, 1)
    }

    func testAFailedOneOfALargeFileIsSaid() async throws {
        files.set("/large/p0", .fails(FfiError.Timeout))
        try await open([picture("p0", at: 1000, size: 100 << 20)])
        try await show("p0", isThere: false)
        let first = try await waitElement("viewer.said").label
        try await hit("viewer.share")
        try await waitUntil("why") { self.element("viewer.said")?.label != first }
        XCTAssertNil(sheet)
        XCTAssertEqual(element("viewer.share")?.object.accessibilityValue ?? "", "")
    }

    /// What ends the viewer ends the sheet over it too.
    func testNothingIsLeftWhenThePageIsTakenAway() async throws {
        let ways: [(String, (ViewerShareTests) throws -> Void)] = [
            ("closeOver", { $0.model.closeOver() }),
            ("back", { $0.stage.app.setPath([], for: "a") }),
            (
                "a sign-out",
                {
                    $0.stage.account.set(Records.state(900, id: "a", phase: .signedOut(reason: nil)))
                    try $0.stage.account.publish()
                }
            ),
        ]
        for (what, way) in ways {
            serve(1)
            try await open(rows(1))
            try await show("p0")
            try await hit("viewer.share")
            _ = try await waitSheet()
            try way(self)
            try await waitUntil("\(what): all has gone") { self.presented.isEmpty }
            try await waitUntil("\(what): no copy is left") { self.copies == 0 }
            try await Task.sleep(for: .milliseconds(300))
            XCTAssertTrue(presented.isEmpty, what)
            try await stage.close()
            stage = nil
        }
    }

    /// The file is taken away, as at the end of the session, while the page is there.
    func testTheSheetGoesWithItsFile() async throws {
        serve(1)
        try await open(rows(1))
        let page = try await show("p0")
        try await hit("viewer.share")
        let sheet = try await waitSheet()
        model.files.close()
        try await waitUntil("the sheet has gone") { self.sheet == nil && sheet.presentingViewController == nil }
        XCTAssertTrue(self.page === page && viewer != nil)
        try await waitUntil("no copy is left") { self.copies == 0 }
    }

    func testAMovingOneStandsUnderTheSheetAndGoesOn() async throws {
        files.set("/large/p0", .bytes(try PictureStage.file("clock.gif").bytes, "image/gif"))
        try await open(rows(1))
        let page = try await show("p0")
        try await waitUntil("it plays") { (page.player?.framesShown ?? 0) > 1 }
        let player = try XCTUnwrap(page.player)
        try await hit("viewer.share")
        let sheet = try await waitSheet()
        XCTAssertFalse(player.isPlaying)
        let count = player.framesShown
        try await stage.turn(.landscapeRight)
        XCTAssertEqual(player.framesShown, count)
        sheet.dismiss(animated: false)
        try await waitUntil("it goes on") { player.framesShown > count && page.player === player }
    }
}

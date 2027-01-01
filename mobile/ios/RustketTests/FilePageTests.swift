import AVKit
import QuickLook
import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// What shows a file over the room: one page, and nothing of it left when it has gone.
@MainActor
final class FilePageTests: FileTestCase {
    private func openPlan(_ more: [MessageRow] = []) async throws {
        give("plan.pdf", Self.pdf(), "application/pdf")
        try await open(words(0..<3) + [file("f", "plan.pdf")] + more)
    }

    private func item(_ page: QLPreviewController) throws -> any QLPreviewItem {
        try XCTUnwrap(page.dataSource?.previewController(page, previewItemAt: 0))
    }

    func testTheSystemsPageShowsTheCopyAndChangesNothing() async throws {
        try await openPlan()
        XCTAssertTrue(model.around.isInFront())
        var heard: [UIView] = []
        Say.heard = { heard.append($0) }
        try await tap("f")
        let page = try await page(QLPreviewController.self)
        XCTAssertEqual(page.view.accessibilityIdentifier, "file.page")
        XCTAssertEqual(page.modalPresentationStyle, .fullScreen)
        let item = try item(page)
        XCTAssertEqual(item.previewItemTitle ?? nil, "plan.pdf")
        XCTAssertEqual(page.delegate?.previewController?(page, editingModeFor: item), .disabled)
        XCTAssertEqual(copies, 1)
        // What lies under it is not read.
        XCTAssertFalse(model.around.isInFront())
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(presented.count, 1, "no second one")
        page.dismiss(animated: true)
        try await waitNothing()
        XCTAssertTrue(model.around.isInFront())
        try await waitUntil("VoiceOver is back") { heard.last === self.stage.controller?.cell("m:f") }
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(presented.count, 0, "it does not come again")
    }

    /// It is asked about as any link of a message is, and not over the file.
    func testALinkInAFileGoesTheAppsOwnWayOnceThePageHasGone() async throws {
        try await openPlan()
        try await tap("f")
        let page = try await page(QLPreviewController.self)
        let item = try item(page)
        for bad in ["file:///etc/passwd", "tel:123", "rocketchat://auth?token=1"] {
            let link = try XCTUnwrap(URL(string: bad))
            XCTAssertEqual(page.delegate?.previewController?(page, shouldOpen: link, for: item), false)
            XCTAssertNotNil(handed, "nothing comes of it")
        }
        let link = try XCTUnwrap(URL(string: "https://example.org/x"))
        XCTAssertEqual(page.delegate?.previewController?(page, shouldOpen: link, for: item), false)
        XCTAssertEqual(stage.shown.links, [])
        try await waitUntil("the link") { self.stage.shown.links == [link] }
        try await waitNothing()
    }

    func testTheKeyboardComesBackOnlyIfItWasThere() async throws {
        try await openPlan()
        for was in [false, true] {
            if was { try await stage.openKeyboard() }
            let field = try XCTUnwrap(stage.page).field
            acts.tapFile(at("f"))
            let page = try await page(QLPreviewController.self)
            XCTAssertFalse(field.isFirstResponder)
            page.dismiss(animated: true)
            try await waitNothing()
            if was {
                try await waitUntil("the keyboard") { field.isFirstResponder }
            } else {
                try await Task.sleep(for: .milliseconds(400))
                XCTAssertFalse(field.isFirstResponder)
            }
        }
    }

    /// What the system says of a page that did not go.
    private func state(_ page: UIViewController) -> String {
        var words = ["\(type(of: page))"]
        if page.isBeingPresented { words.append("comes") }
        if page.isBeingDismissed { words.append("goes") }
        if page.viewIfLoaded?.window == nil { words.append("not on screen") }
        if page.transitionCoordinator != nil { words.append("moves") }
        if page.presentingViewController == nil { words.append("over nothing") }
        return words.joined(separator: ", ")
    }

    /// No page over the room, nor one that comes after all.
    private func gone(_ what: String, for time: TimeInterval = 0.6) async throws {
        var since = Date()
        try await waitUntil("\(what): \(presented.map(state))") {
            if !self.presented.isEmpty { since = Date() }
            return Date().timeIntervalSince(since) > time
        }
    }

    /// Also while it is only on its way.
    func testWhateverTakesTheRoomTakesThePage() async throws {
        let ways: [(String, (FilePageTests) async throws -> Void)] = [
            ("closeOver", { $0.model.closeOver() }),
            ("another room", { $0.stage.app.navigator.path = HomePath(server: "a", places: [.room(rid: "random")]) }),
            (
                "a sign-out",
                {
                    $0.stage.account.set(Records.state(900, id: "a", phase: .signedOut(reason: nil)))
                    try $0.stage.account.publish()
                }
            ),
            ("back", { $0.stage.app.setPath([], for: "a") }),
            ("a thread", { $0.stage.app.openThread(of: "w0", in: $0.model) }),
        ]
        for (what, way) in ways {
            for waits in [true, false] {
                for name in ["plan.pdf", "ball.mp4", "page.html"] {
                    give("plan.pdf", Self.pdf(), "application/pdf")
                    give("page.html", Data("<p>words</p>".utf8), "text/html")
                    try give(mock: "ball.mp4", "video/mp4")
                    try await open(words(0..<1) + [file("f", name, name == "ball.mp4" ? .video : .other)])
                    let room = model
                    acts.tapFile(at("f"))
                    try await waitUntil("opened") { self.handed != nil }
                    if waits { try await waitUntil("on screen") { self.presented.first?.isBeingPresented == false } }
                    try await way(self)
                    try await gone("\(what), \(waits), \(name)")
                    XCTAssertNil(room.files.handed, what)
                    XCTAssertEqual(copies, 0, what)
                    XCTAssertFalse(PhoneAudio.isTaken, "\(what): the film goes on")
                    try await stage.close()
                    stage = nil
                }
            }
        }
    }

    /// The system reads a document first, and shows it whatever has become of the room.
    func testAPageThatComesLateGoesAgain() async throws {
        let ways: [(String, (FilePageTests) throws -> Void)] = [
            ("closeOver", { $0.model.closeOver() }),
            ("a thread", { $0.stage.app.openThread(of: "w0", in: $0.model) }),
            ("a second tap", { $0.acts.tapFile($0.at("f")) }),
        ]
        for (what, way) in ways {
            try await openPlan()
            let gate = Gate()
            let late = LatePages(QLPreviewController.self) { _ in await gate.pass() }
            defer {
                gate.open()
                late.end()
            }
            acts.tapFile(at("f"))
            try await waitUntil("\(what): asked for") { late.count == 1 }
            try way(self)
            gate.open()
            try await waitUntil("\(what): it comes") { !self.presented.isEmpty }
            XCTAssertEqual(copies, 0)
            try await gone(what, for: 1)
            try await stage.close()
            stage = nil
        }
    }

    /// Later than anybody waits, as on a busy phone, and one that does not hear the first word.
    func testAPageThatComesLateGoesInTheEnd() async throws {
        for (time, unheard) in [(900, 3), (7000, 0)] {
            let what = "after \(time) ms, unheard \(unheard)"
            try await openPlan()
            let late = LatePages(QLPreviewController.self, by: .milliseconds(time))
            defer { late.end() }
            let deaf = DeafPages(QLPreviewController.self, for: unheard)
            defer { deaf.end() }
            acts.tapFile(at("f"))
            try await waitUntil("\(what): asked for") { late.count == 1 }
            model.closeOver()
            try await waitUntil("\(what): it comes") { !self.presented.isEmpty }
            try await gone(what, for: 1)
            XCTAssertEqual(deaf.count, unheard, what)
            try await stage.close()
            stage = nil
        }
    }

    /// Nobody asks any more.
    func testAPageThatIsNotWantedGoesByItself() async throws {
        try await openPlan()
        acts.tapFile(at("f"))
        try await waitUntil("opened") { self.handed != nil }
        let handed = try XCTUnwrap(handed)
        let page = try await page(QLPreviewController.self)
        page.dismiss(animated: true)
        try await gone("the room's own")
        let deaf = DeafPages(QLPreviewController.self, for: 2)
        defer { deaf.end() }
        let made = FilePages.made(
            handed, of: model.files, try XCTUnwrap(stage.page?.timeline?.drawing), isWanted: { false }, closed: {},
            open: { _ in }, share: {})
        try XCTUnwrap(stage.page).present(made.page, animated: true)
        try await waitUntil("it comes") { !self.presented.isEmpty }
        try await gone("not wanted", for: 1)
    }

    /// By the system's own time.
    func testAPageOnItsWayGoesInEachMoment() async throws {
        for wait in [0, 60, 180, 300, 420, 700] {
            for isThread in [false, true] {
                try await openPlan()
                acts.tapFile(at("f"))
                try await waitUntil("opened") { self.handed != nil }
                try await Task.sleep(for: .milliseconds(wait))
                if isThread { stage.app.openThread(of: "w0", in: model) } else { model.closeOver() }
                try await gone("after \(wait) ms, thread \(isThread)", for: 1.5)
                XCTAssertEqual(copies, 0)
                try await stage.close()
                stage = nil
            }
        }
    }

    func testTheKeyboardComesBackAfterTheSystemsSheet() async throws {
        give("page.html", Data("<p>words</p>".utf8), "text/html")
        try await open([file("f", "page.html")])
        try await stage.openKeyboard()
        let field = try XCTUnwrap(stage.page).field
        acts.tapFile(at("f"))
        let sheet = try await page(UIActivityViewController.self)
        XCTAssertFalse(field.isFirstResponder)
        sheet.completionWithItemsHandler?(nil, false, nil, nil)
        sheet.dismiss(animated: true)
        try await waitNothing()
        try await waitUntil("the keyboard") { field.isFirstResponder }
    }

    func testAFileThatComesWhileThePersonIsElsewhereIsOnlyThere() async throws {
        files.set("/plan.pdf", .held(done: 1, total: 10))
        try await open([file("f", "plan.pdf")])
        let model = model
        acts.tapFile(at("f"))
        stage.app.navigator.path = HomePath(server: "a", places: [.room(rid: "random")])
        give("plan.pdf", Self.pdf(), "application/pdf")
        try await waitUntil("the other room") { self.stage.model.map { $0 !== model } ?? false }
        try await Task.sleep(for: .milliseconds(600))
        XCTAssertNil(model.files.handed)
        XCTAssertEqual(presented.count, 0)
        XCTAssertEqual(copies, 0)
    }

    func testOfTwoQuickTapsTheLastOneOpens() async throws {
        try await openPlan([file("g", "other.pdf", at: 2_000_001)])
        give("other.pdf", Self.pdf(), "application/pdf")
        acts.tapFile(at("f"))
        acts.tapFile(at("g"))
        let page = try await page(QLPreviewController.self)
        XCTAssertEqual(try item(page).previewItemTitle ?? nil, "other.pdf")
        try await waitUntil("one copy") { self.copies == 1 }
        // Under a page nothing more is opened.
        acts.tapFile(at("f"))
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(handed?.place.message, "g")
        page.dismiss(animated: true)
        try await waitNothing()
    }

    func testAFileStaysOpenWhenItsMessageIsDeleted() async throws {
        try await openPlan()
        acts.tapFile(at("f"))
        let page = try await page(QLPreviewController.self)
        try room.publish(Records.timeline(words(0..<3), version: 9))
        try await waitUntil("it is deleted") { self.model.view.lines.filter(\.isMessage).count == 3 }
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertNotNil(handed)
        XCTAssertEqual(presented.count, 1)
        page.dismiss(animated: true)
        try await waitNothing()
    }

    func testInAThreadTooAndItGoesWithTheThread() async throws {
        try await openPlan()
        stage.app.openThread(of: "w0", in: model)
        try await waitUntil("the thread") { self.stage.model?.chat.thread == "w0" && self.model.phase == .open }
        let thread = try XCTUnwrap(stage.account.opened.last { $0.tmid() == "w0" })
        let first = Records.message("w0", at: 1_000_000, body: RowRecords.plain("words 0"))
        try await stage.publish(
            Records.timeline(
                [file("t", "plan.pdf")], version: 6,
                thread: Records.thread("w0", parent: first, replies: 1, following: .notFollowing)), in: thread)
        try await stage.list()
        try await tap("t")
        let page = try await page(QLPreviewController.self)
        page.dismiss(animated: true)
        try await waitNothing()
        stage.controller?.drawing.acts.tapFile(at("t"))
        try await self.page(QLPreviewController.self)
        stage.app.navigator.path = HomePath(server: "a", places: [.room(rid: RoomStage.rid)])
        try await gone("the thread is left")
        XCTAssertEqual(copies, 0)
    }

    // What cannot be shown

    func testAnUnreadableFileSaysSoAndIsShared() async throws {
        give("plan.pdf", Data("%PDF-1.4 and nothing more".utf8), "application/pdf")
        try await open([file("f", "plan.pdf")])
        try await tap("f")
        let sheet = try await page(HostedPage.self)
        try await waitUntil("said") { Ear.element("file.said", in: sheet.view) != nil }
        XCTAssertEqual(Ear.element("file.said", in: sheet.view)?.label, "This file cannot be shown here.")
        XCTAssertEqual(copies, 0)
        // The system draws a sheet of half the height smaller than it is.
        let button = try XCTUnwrap(Ear.element("file.share", in: sheet.view))
        XCTAssertGreaterThanOrEqual(button.object.accessibilityFrame.height, 43.9)
        XCTAssertTrue(button.activate())
        try await waitUntil("the system's sheet") { self.presented.first is UIActivityViewController }
        XCTAssertEqual(presented.count, 1)
        model.closeOver()
        try await waitNothing()
        acts.tapFile(at("f"))
        let again = try await page(HostedPage.self)
        try await waitUntil("its button") { Ear.element("file.close", in: again.view) != nil }
        XCTAssertTrue(try XCTUnwrap(Ear.element("file.close", in: again.view)).activate())
        try await waitNothing()
    }

    // Films

    func testAFilmPlaysAndAsksNobody() async throws {
        try give(mock: "ball.mp4", "video/mp4")
        try await open([file("f", "ball.mp4", .video)])
        try await tap("f")
        let page = try await page(AVPlayerViewController.self)
        let player = try XCTUnwrap(page.player)
        try await waitUntil("it plays") { player.currentTime().seconds > 0 }
        XCTAssertFalse(player.allowsExternalPlayback)
        XCTAssertFalse(page.allowsPictureInPicturePlayback)
        XCTAssertFalse(page.updatesNowPlayingInfoCenter)
        XCTAssertTrue(PhoneAudio.isTaken)
        XCTAssertEqual(AVAudioSession.sharedInstance().category, .playback)
        page.dismiss(animated: true)
        try await waitNothing()
        XCTAssertFalse(PhoneAudio.isTaken)
        XCTAssertEqual(player.rate, 0)
        XCTAssertTrue(player.currentItem == nil)
    }

    func testAFilmThatCannotBePlayedIsNoBlackPage() async throws {
        let whole = try PictureStage.file("ball.mp4").bytes
        // One that is cut off opens, and shows nothing.
        for (what, bytes) in [("cut", whole.prefix(3000)), ("no film", Data(repeating: 7, count: 5000))] {
            give("ball.mp4", Data(bytes), "video/mp4")
            try await open([file("f", "ball.mp4", .video)])
            acts.tapFile(at("f"))
            try await waitUntil("\(what): the sentence") { self.presented.first is HostedPage }
            let sheet = try await page(HostedPage.self)
            try await waitUntil("\(what): said") {
                Ear.element("file.said", in: sheet.view)?.label
                    == "This video can't be played here; open it with another app."
            }
            XCTAssertFalse(PhoneAudio.isTaken)
            model.closeOver()
            try await waitNothing()
            try await stage.close()
            stage = nil
        }
    }

    /// It breaks off while it stands there.
    func testAFilmThatBreaksOffMakesRoomForTheSentence() async throws {
        try give(mock: "ball.mp4", "video/mp4")
        try await open([file("f", "ball.mp4", .video)])
        acts.tapFile(at("f"))
        _ = try await page(AVPlayerViewController.self)
        model.files.fails(try XCTUnwrap(handed?.number))
        try await waitUntil("the sentence") { self.presented.count == 1 && self.presented.first is HostedPage }
        XCTAssertFalse(PhoneAudio.isTaken)
        model.closeOver()
        try await waitNothing()
    }
}

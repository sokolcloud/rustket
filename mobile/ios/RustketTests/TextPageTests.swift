import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// "Copy text", and the page of "Select text…" over the real page of a room. No failure names a message.
final class TextPageTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private var copies: [(words: String, staysHere: Bool)] = []

    override func setUp() async throws {
        try await super.setUp()
        Clipboard.heard = { [unowned self] in copies.append(($0.words, $0.staysHere)) }
    }

    override func tearDown() async throws {
        Clipboard.heard = nil
        try await super.tearDown()
    }

    private var acts: TimelineActs { controller.drawing.acts }

    /// The navigation that is presented, with the page in it.
    private var sheet: UINavigationController? {
        stage.window.rootViewController?.presentedOver.lazy.compactMap { $0 as? UINavigationController }
            .first { $0.viewControllers.first is TextPage }
    }

    private func words(_ page: TextPage) throws -> SelectableText {
        try XCTUnwrap(page.view.subviews.lazy.compactMap { $0 as? SelectableText }.first)
    }

    private func openPage(_ id: String) async throws -> TextPage {
        acts.selectText(id, (Int64(id) ?? 0) * 1000)
        try await waitUntil("the page") {
            self.sheet.map { $0.transitionCoordinator == nil && $0.view.window != nil && !$0.isBeingPresented } ?? false
        }
        return try XCTUnwrap(sheet?.viewControllers.first as? TextPage)
    }

    private func expectGone(_ what: String, line: UInt = #line) async throws {
        try await waitUntil("\(what): the page goes", line: line) { self.sheet == nil }
    }

    private func openRoom(_ last: MessageRow? = nil) async throws {
        try await open(Records.timeline(rows(0..<30) + [last].compactMap { $0?.named("30", atMs: 30_000) }))
    }

    private func publish(_ rows: [MessageRow], epoch: UInt64 = 1, loaded: Bool = true) async throws {
        let version = room.snapshot().version + 1
        try room.publish(Records.timeline(rows, epoch: epoch, loaded: loaded, version: version))
        try await waitUntil("taken") {
            self.stage.model.map { $0.newest?.version == version || $0.isHeld } ?? false
        }
    }

    // The copy

    /// On screen nothing says that it was copied, by ear a word does.
    func testCopyTextSaysWhereItGoesAndThatItIsThere() async throws {
        let cut = R.rich(R.block(.paragraph, R.span("the words")), cut: true)
        let cases: [(MessageRow, Bool, LocalizedText)] = [
            (R.row(R.plain("the words")), false, L10n.room_timeline_copied),
            (R.row(R.plain("the words"), encrypted: .decrypted), true, L10n.room_timeline_copied),
            (R.row(cut), false, L10n.room_timeline_copied_beginning),
        ]
        for (row, staysHere, sentence) in cases {
            try await openRoom(row)
            var said: [LocalizedText] = []
            Say.said = { said.append($0) }
            copies = []
            acts.copy("30", 30_000)
            XCTAssertEqual(copies.count, 1)
            XCTAssertTrue(copies.first?.words == "the words")
            XCTAssertEqual(copies.first?.staysHere, staysHere)
            XCTAssertEqual(said, [sentence])
            XCTAssertNil(stage.app.messages.current)
            try await stage.close()
            stage = nil
        }
    }

    // The page

    func testThePageShowsTheTextOfOneMessage() async throws {
        let body = R.rich(
            R.block(.paragraph, R.span("see "), R.span("the notes", link: "https://example.org/a")),
            R.block(.listItem(ordered: false, number: nil, level: 0), R.span("one")))
        try await openRoom(R.row(body, author: R.author("Priya")))
        let page = try await openPage("30")
        let words = try words(page)
        XCTAssertTrue(page.title == "Priya")
        XCTAssertTrue(words.text == stage.model?.copy("30")?.words)
        XCTAssertTrue(words.text.contains("the notes"))
        XCTAssertFalse(words.isEditable)
        XCTAssertTrue(words.isSelectable)
        XCTAssertEqual(words.selectedRange.length, 0)
        XCTAssertTrue(words.adjustsFontForContentSizeCategory)
        XCTAssertEqual([words.description, words.debugDescription], ["SelectableText", "SelectableText"])
        words.attributedText.enumerateAttribute(
            .link, in: NSRange(location: 0, length: words.attributedText.length)
        ) { link, _, _ in XCTAssertNil(link, "a link that leads somewhere") }
        XCTAssertTrue(words.note.isHidden)
        XCTAssertEqual(page.navigationItem.rightBarButtonItem?.title, "Close")
        XCTAssertNil(sheet?.restorationIdentifier)
        try await waitUntil("hidden") { self.room.calls.last == "hidden" }
    }

    func testALineThatNamesNobodyHasATitleToo() async throws {
        try await openRoom(Records.message("x", text: "Leo has joined"))
        let page = try await openPage("30")
        XCTAssertEqual(page.title, "Select text")
    }

    func testTheLineAboutACutTextStandsUnderIt() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraExtraExtraLarge] {
            for count in [1, 400] {
                let text = String(repeating: "some words ", count: count)
                let row = R.row(R.rich(R.block(.paragraph, R.span(text)), cut: true)).named("30", atMs: 30_000)
                try await open(Records.timeline(rows(0..<30) + [row]), size)
                let page = try await openPage("30")
                let words = try words(page)
                XCTAssertFalse(words.note.isHidden)
                XCTAssertFalse(words.text.contains(words.note.text ?? "-"), "it can be selected")
                words.scrollRangeToVisible(NSRange(location: words.textStorage.length, length: 0))
                try await waitUntil("its end") {
                    words.contentOffset.y = max(
                        -words.adjustedContentInset.top,
                        words.contentSize.height - words.bounds.height + words.adjustedContentInset.bottom)
                    words.layoutIfNeeded()
                    let note = words.convert(words.note.bounds, from: words.note)
                    let end = words.caretRect(for: words.endOfDocument).maxY
                    return note.height > 10 && note.minY >= end && note.maxY <= words.contentSize.height
                        && note.maxY <= words.bounds.maxY - words.adjustedContentInset.bottom + 1
                }
                // The text view gives its text as an element of its own.
                let ear = Ear.elements(page.view)
                XCTAssertEqual(ear.count, 2)
                XCTAssertEqual(ear.last?.id, "text.cut")
                try await stage.close()
                stage = nil
            }
        }
    }

    func testACopyFromThePage() async throws {
        for staysHere in [false, true] {
            try await openRoom(R.row(R.plain("one two three"), encrypted: staysHere ? .decrypted : nil))
            let words = try words(try await openPage("30"))
            copies = []
            words.copy(nil)
            XCTAssertEqual(copies.count, 0, "nothing is selected")
            words.selectedRange = NSRange(location: 4, length: 3)
            words.copy(nil)
            XCTAssertEqual(copies.count, 1)
            XCTAssertTrue(copies.first?.words == "two")
            XCTAssertEqual(copies.first?.staysHere, staysHere)
            try await stage.close()
            stage = nil
        }
    }

    // How long it is there

    func testThePageStaysWhateverElseHappens() async throws {
        try await openRoom()
        let page = try await openPage("20")
        let text = try words(page).text
        var edited = rows(0..<31)
        edited[20] = Records.message("20", at: 20_000, revision: 2, body: R.plain("something else"))
        try await publish(edited)
        try await publish([], epoch: 2, loaded: false)
        try await publish(rows(0..<31), epoch: 2)
        // All lines are drawn anew.
        stage.shown.texts = Texts(directory: KitFiles.strings, language: .ru) { XCTFail($0) }
        try await waitUntil("drawn anew") { self.stage.controller?.drawing.texts.language == .ru }
        // No list at all for a moment.
        try await publish([], epoch: 3, loaded: false)
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertTrue(sheet?.viewControllers.first === page)
        XCTAssertTrue(try words(page).text == text)
    }

    func testThereIsOnlyOnePage() async throws {
        try await openRoom()
        acts.selectText("20", 20_000)
        acts.selectText("21", 21_000)
        let page = try await openPage("22")
        XCTAssertTrue(try words(page).text == stage.model?.copy("20")?.words)
        let pages = stage.window.rootViewController?.presentedOver.count
        XCTAssertEqual(pages, 1)
        try close(page)
        try await expectGone("closed")
        XCTAssertNil(stage.model?.selecting)
        let next = try await openPage("21")
        XCTAssertTrue(try words(next).text == stage.model?.copy("21")?.words)
        acts.selectText("22", 22_000)
        // It still goes with its own message.
        try await publish(rows(0..<30).filter { $0.id != "21" })
        try await expectGone("deleted")
    }

    private func close(_ page: TextPage) throws {
        try XCTUnwrap(page.navigationItem.rightBarButtonItem?.primaryAction).performWithSender(nil, target: nil)
    }

    func testThePageGoesWithItsMessage() async throws {
        for isRow in [true, false] {
            try await openRoom()
            _ = try await openPage("20")
            var left = rows(0..<30)
            left.remove(at: 20)
            if isRow { left.insert(Records.message("20", at: 20_000, body: .removed), at: 20) }
            try await publish(left)
            try await expectGone("deleted")
            XCTAssertNotNil(stage.controller, "the room has gone too")
            try await waitUntil("read again") { self.room.isShown }
            try await stage.close()
            stage = nil
        }
    }

    /// Between the choice and the page: the system shows it only once the menu has gone.
    func testAMessageThatIsDeletedWhileItsPageComes() async throws {
        try await openRoom()
        acts.selectText("20", 20_000)
        var left = rows(0..<30)
        left.remove(at: 20)
        try await publish(left)
        try await Task.sleep(for: .seconds(1))
        try await expectGone("deleted")
    }

    /// Nobody could close it while the system still held it back.
    func testAPageThatComesTooLateClosesItself() async throws {
        try await openRoom()
        let model = try XCTUnwrap(stage.model)
        var isWanted = true
        let text = try XCTUnwrap(model.copy("20"))
        let page = TextPage(text, in: controller.drawing.texts) {
            isWanted
        } closed: {
        }
        page.show(over: try XCTUnwrap(stage.page))
        XCTAssertNotNil(sheet)
        isWanted = false
        try await expectGone("not wanted any more")
    }

    func testThePageGoesWithTheRoom() async throws {
        let ends: [(String, () throws -> Void)] = [
            ("the room is gone", { try self.room.end(.gone) }), ("signed out", { try self.room.end(.signedOut) }),
            ("left", { self.stage.app.setPath([], for: "a") }),
            ("another workspace", { self.stage.app.select("b") }),
        ]
        for (what, end) in ends {
            stage = try await RoomStage(hasOther: true)
            room = try await stage.open(Records.timeline(rows(0..<30)))
            _ = try await openPage("20")
            try end()
            try await expectGone(what)
            try await waitUntil("nothing lies over the app") {
                self.stage.window.rootViewController?.presentedOver.isEmpty ?? true
            }
            try await stage.close()
            stage = nil
        }
    }

    /// By a pull downwards.
    func testAPageThatWasPulledAwayIsForgotten() async throws {
        try await openRoom()
        let page = try await openPage("20")
        let sheet = try XCTUnwrap(sheet?.presentationController)
        XCTAssertTrue(sheet.delegate === page)
        page.dismiss(animated: false)
        page.presentationControllerDidDismiss(sheet)
        XCTAssertNil(stage.model?.selecting)
        try await expectGone("pulled")
    }

    /// Another page takes its place, as the question about a link does: nobody has closed it.
    func testAPageThatSomethingElseTakesAwayIsForgotten() async throws {
        try await openRoom()
        _ = try await openPage("20")
        XCTAssertNotNil(stage.model?.selecting)
        try XCTUnwrap(stage.page).dismiss(animated: true)
        try await expectGone("taken away")
        try await waitUntil("forgotten") { self.stage.model?.selecting == nil }
        XCTAssertNil(stage.app.messages.current)
    }

    /// What lies over it takes nothing away.
    func testAPageUnderAnotherStays() async throws {
        try await openRoom()
        let page = try await openPage("20")
        let over = UIViewController()
        over.modalPresentationStyle = .fullScreen
        page.present(over, animated: false)
        try await waitUntil("it lies over it") { page.view.window == nil }
        XCTAssertNotNil(stage.model?.selecting)
        page.dismiss(animated: false)
        try await waitUntil("back") { page.view.window != nil }
        XCTAssertNotNil(stage.model?.selecting)
    }

    /// The system takes no word to go while a finger pulls at the sheet, and says nothing when it lets go.
    private final class PulledSheet: UINavigationController {
        var isPulled = false
        override var isBeingDismissed: Bool { isPulled || super.isBeingDismissed }
    }

    func testAPageThatIsPulledAtGoesOnceItIsLetGoOf() async throws {
        try await openRoom()
        let text = try XCTUnwrap(stage.model?.copy("20"))
        let page = TextPage(text, in: controller.drawing.texts, isWanted: { true }, closed: {})
        let pulled = PulledSheet(rootViewController: page)
        try XCTUnwrap(stage.page).present(pulled, animated: false)
        try await waitUntil("the page") { page.view.window != nil }
        pulled.isPulled = true
        page.goes()
        page.goes()
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertNotNil(sheet)
        pulled.isPulled = false
        try await expectGone("let go of")
    }

    /// A menu of the list was open: its end, told late, hides nothing of the page.
    func testThePageFromTheMenu() async throws {
        try await openRoom()
        let menu = try XCTUnwrap(MadeMenu(controller, on: "m:29"))
        try await menu.open()
        try menu.choose(2)
        try await menu.fades()
        try await waitUntil("the page") { self.sheet != nil }
        try await waitUntil("hidden") { self.asked.last == "hidden" }
        let calls = asked.count
        menu.ends()
        try await Task.sleep(for: .milliseconds(700))
        XCTAssertEqual(asked.count, calls)
        XCTAssertNotNil(sheet)
        try close(try XCTUnwrap(sheet?.viewControllers.first as? TextPage))
        try await waitUntil("read again") { self.told.contains("29") }
    }
}

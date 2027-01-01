import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The third-party notices, and the way to them in "My account".
@MainActor
final class NoticesPageTests: XCTestCase {
    private var stage: RoomStage!
    private var said: [LocalizedText] = []

    private let words = """
        Software in the app
        ===================

        The words at the start, with an address: https://example.com/a/rather/long/way/to/the/licence

        \(String(repeating: "-", count: 78))
        one 1.0 (LICENSE)
        \(String(repeating: "-", count: 78))

        The words of the licence.
        """

    override func setUp() async throws {
        try Ear.listen()
        Say.said = { [unowned self] in said.append($0) }
    }

    override func tearDown() async throws {
        Say.said = nil
        try await stage?.close()
        stage = nil
    }

    private func file(_ words: String? = nil) -> NoticesFile {
        let bytes = Data((words ?? self.words).utf8)
        return NoticesFile { bytes }
    }

    private func part(_ id: String) -> Ear.Element? { Ear.element(id, in: stage.window) }

    private var pages: UINavigationController? {
        func stack(_ from: UIViewController) -> UINavigationController? {
            from as? UINavigationController ?? from.children.lazy.compactMap(stack).first
        }
        return stage.window.rootViewController.flatMap(stack)
    }

    private var isStill: Bool { pages?.transitionCoordinator == nil }

    private var scroll: UIScrollView? { pages?.topViewController?.viewIfLoaded.flatMap { scrollView(in: $0) } }

    private func openAccount() async throws {
        stage.app.open(.account)
        try await waitUntil("my account") { self.part("home.remove") != nil && self.isStill }
    }

    private func enter() async throws {
        try await openAccount()
        try XCTUnwrap(part("home.notices"), "no line").activate()
        try await waitUntil("the page") { self.stage.app.places == [.account, .notices] }
    }

    private func read() async throws {
        try await enter()
        // The stack can bring the page once more (`goBack`): then for a moment there is no list on it.
        try await waitUntil("the text") { self.part("notices.0") != nil && self.isStill && self.scroll != nil }
    }

    /// In the first moment of a page the stack takes its way back for a page that was refused, and brings it once more
    /// (`PageStack`): no finger is that quick.
    private func goBack() async throws {
        try await waitUntil("back") {
            if self.isStill, self.stage.app.places.count == 2, self.pages?.viewControllers.count == 3 {
                self.pages?.popViewController(animated: true)
            }
            return self.stage.app.places == [.account] && self.pages?.viewControllers.count == 2 && self.isStill
        }
    }

    func testTheLineIsThereOnlyWithAFile() async throws {
        stage = try await RoomStage()
        try await openAccount()
        XCTAssertNil(part("home.notices"))
        try await stage.close()
        stage = try await RoomStage(notices: file())
        try await openAccount()
        let line = try XCTUnwrap(part("home.notices"))
        XCTAssertEqual(line.label, stage.shown.texts.resolve(L10n.legal_third_party))
        XCTAssertTrue(line.object.accessibilityTraits.contains(.button))
        let way = try XCTUnwrap(part("home.signOut"))
        XCTAssertLessThanOrEqual(line.object.accessibilityFrame.maxY, way.object.accessibilityFrame.minY)
    }

    /// Two versions stand on the page, and each says whose it is.
    func testTheAppsVersionIsTheLastLine() async throws {
        stage = try await RoomStage(notices: file())
        try await openAccount()
        let line = try XCTUnwrap(part("home.build"), "no version")
        let version = try XCTUnwrap(Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String)
        let build = try XCTUnwrap(Bundle.main.infoDictionary?["CFBundleVersion"] as? String)
        XCTAssertEqual(line.label, "Rustket \(version) (\(build))")
        let way = try XCTUnwrap(part("home.remove"))
        XCTAssertGreaterThanOrEqual(line.object.accessibilityFrame.minY, way.object.accessibilityFrame.maxY)
        let server = stage.shown.texts.resolve(L10n.mobile_add_server_version(version: "8.9"))
        XCTAssertEqual(server, "Server version 8.9")
    }

    func testThePageOpensAndGoesBack() async throws {
        stage = try await RoomStage(notices: file())
        try await read()
        let texts = stage.shown.texts
        XCTAssertEqual(pages?.topViewController?.navigationItem.title, texts.resolve(L10n.legal_third_party))
        let blocks = try (0..<4).map { try XCTUnwrap(part("notices.\($0)"), "no block \($0)") }
        // The lines around a title are for no ear.
        XCTAssertEqual(blocks[0].label, "Software in the app")
        XCTAssertEqual(blocks[2].label, "one 1.0 (LICENSE)")
        XCTAssertEqual(blocks[3].label, "The words of the licence.")
        XCTAssertEqual(
            blocks.map { $0.object.accessibilityTraits.contains(.header) }, [true, false, true, false])
        // An address is plain text.
        XCTAssertFalse(blocks[1].object.accessibilityTraits.contains(.link))
        try await goBack()
        XCTAssertNotNil(part("home.notices"))
        XCTAssertNil(part("notices.0"))
        // Once more.
        try XCTUnwrap(part("home.notices")).activate()
        try await waitUntil("the text again") { self.part("notices.0") != nil }
        XCTAssertEqual(said, [])
    }

    func testALinkClosesIt() async throws {
        stage = try await RoomStage(notices: file())
        try await read()
        stage.core.onLink { _ in .openRoom(serverId: "a", rid: RoomStage.rid, path: nil, messageId: nil) }
        stage.app.handleLink("rocketchat://x")
        try await waitUntil("the room") {
            self.stage.app.places == [.room(rid: RoomStage.rid)] && self.stage.page != nil && self.isStill
        }
        XCTAssertEqual(pages?.viewControllers.count, 2)
        XCTAssertNil(part("notices.0"))
    }

    func testEachTextSizeAndTurned() async throws {
        let sizes: [UIContentSizeCategory] = [
            .extraSmall, .large, .extraExtraExtraLarge, .accessibilityMedium, .accessibilityExtraExtraExtraLarge,
        ]
        for (size, language) in sizes.flatMap({ [($0, TextLanguage.en), ($0, .ru)] }) {
            stage = try await RoomStage(language, size: size, notices: file())
            for isTurned in [false, true] {
                let what = "\(size.rawValue) \(language) \(isTurned)"
                if isTurned { try await stage.turn(.landscapeRight) }
                try await openAccount()
                let line = try XCTUnwrap(part("home.notices")).object.accessibilityFrame
                let window = stage.window.bounds
                XCTAssertGreaterThanOrEqual(line.height, 44, what)
                XCTAssertTrue(line.minX >= 0 && line.maxX <= window.width, what)
                // With more room than the words have beside the chevron.
                let font = UIFont.preferredFont(
                    forTextStyle: .body, compatibleWith: UITraitCollection(preferredContentSizeCategory: size))
                let least = (stage.shown.texts.resolve(L10n.legal_third_party) as NSString).boundingRect(
                    with: CGSize(width: line.width - 32, height: .greatestFiniteMagnitude),
                    options: .usesLineFragmentOrigin, attributes: [.font: font], context: nil)
                XCTAssertGreaterThanOrEqual(line.height, least.height + 23, what)
                try XCTUnwrap(part("home.notices")).activate()
                try await waitUntil("the text") { self.part("notices.1") != nil && self.isStill }
                let block = try XCTUnwrap(part("notices.1")).object.accessibilityFrame
                // By ear a text that can be selected is a little wider than its words.
                XCTAssertTrue(block.minX >= 0 && block.maxX <= window.width, what)
                if isTurned { try await stage.turn(.portrait) }
                pages?.popToRootViewController(animated: false)
                try await waitUntil("the rooms") { self.stage.app.places.isEmpty && self.isStill }
            }
            try await stage.close()
            stage = nil
        }
    }

    func testTheRingComesOnlyAfterAWhile() async throws {
        let gate = DispatchSemaphore(value: 0)
        defer { gate.signal() }
        stage = try await RoomStage(
            notices: NoticesFile {
                gate.wait()
                return Data("words".utf8)
            })
        try await openAccount()
        let start = ContinuousClock.now
        try XCTUnwrap(part("home.notices")).activate()
        try await waitUntil("the ring") { self.part("notices.loading") != nil }
        XCTAssertGreaterThanOrEqual(ContinuousClock.now - start, .milliseconds(500))
        gate.signal()
        try await waitUntil("the text") { self.part("notices.0") != nil }
        XCTAssertNil(part("notices.loading"))
    }

    func testAFileThatCannotBeRead() async throws {
        stage = try await RoomStage(notices: NoticesFile { throw CocoaError(.fileReadCorruptFile) })
        try await enter()
        let sentence = stage.shown.texts.resolve(L10n.app_error)
        try await waitUntil("the sentence") {
            Ear.elements(self.stage.window).contains { $0.label.contains(sentence) }
        }
        try await waitUntil("said") { self.said == [L10n.app_error] }
    }

    /// The file of this build, where it has one: to its last block, as the scroll bar goes.
    func testTheWholeFile() async throws {
        guard let real = NoticesFile.bundled else { throw XCTSkip("this build has no notices") }
        guard case .shown(let blocks) = await real.read() else { return XCTFail("not read") }
        stage = try await RoomStage(notices: real)
        try await read()
        try await toTheEnd("notices.\(blocks.count - 1)")
        XCTAssertNil(part("notices.0"), "every block is made")
        try expectAnEdge(try XCTUnwrap(scroll))
    }

    private func toTheEnd(_ last: String) async throws {
        let scroll = try XCTUnwrap(scroll)
        try await waitUntil("the end", timeout: 30) {
            // The height of the blocks that were never drawn is a guess until they are.
            let below = scroll.adjustedContentInset.bottom - scroll.bounds.height
            scroll.contentOffset.y = scroll.contentSize.height + below
            return self.part(last) != nil
        }
    }

    // Pictures

    func testPictures() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge
        let looks: [(String, TextLanguage, UIUserInterfaceStyle, UIContentSizeCategory)] = [
            ("light-en", .en, .light, .large), ("dark-ru", .ru, .dark, .large),
            ("largest-light-ru", .ru, .light, largest), ("largest-dark-en", .en, .dark, largest),
        ]
        for (name, language, style, size) in looks {
            stage = try await RoomStage(language, size: size, style: style, notices: NoticesFile.bundled ?? file())
            var count = 0
            func shoot() async throws {
                try await Task.sleep(for: .seconds(1))
                count += 1
                try XCTUnwrap(stage.picture().pngData()).write(
                    to: URL(fileURLWithPath: folder).appendingPathComponent("notices-\(name)-\(count).png"))
            }
            func shootTurned() async throws {
                try await stage.turn(.landscapeRight)
                try await shoot()
                try await stage.turn(.portrait)
            }
            try await openAccount()
            let account = try XCTUnwrap(scroll)
            account.contentOffset.y = max(
                -account.adjustedContentInset.top,
                account.contentSize.height + account.adjustedContentInset.bottom - account.bounds.height)
            try await shoot()
            try XCTUnwrap(part("home.notices")).activate()
            try await waitUntil("the text") { self.part("notices.0") != nil && self.isStill }
            try await shoot()
            try await shootTurned()
            try XCTUnwrap(scroll).contentOffset.y += 2600
            try await shoot()
            try await stage.close()
            stage = nil
        }
    }
}

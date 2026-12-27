import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The sign-in after the server has ended the session. The core counts its own copies of what was typed, which it has
/// deleted; the app has kept the texts for the same person, so nothing is called deleted.
@MainActor
final class LostSessionTests: XCTestCase {
    private var window: UIWindow!
    private var app: AppModel!

    override func setUp() async throws { try Ear.listen() }

    override func tearDown() async throws {
        window?.leave()
        window = nil
        await app?.close()
        app = nil
    }

    private func open(
        _ reason: SignedOutReason?, _ lost: LostUnsent?, _ language: TextLanguage = .en,
        style: UIUserInterfaceStyle = .light, size: UIContentSizeCategory = .large
    ) async throws {
        let account = FakeAccount("a")
        account.set(Records.info("a"))
        account.set(Records.state(2, id: "a", phase: .signedOut(reason: reason), login: Records.login(lost: lost)))
        let app = AppModel(core: FakeCore([account]), log: { _ in })
        self.app = app
        app.launch()
        app.scene(.active)
        try await waitUntil("the workspace") { !app.accounts.isEmpty }
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.traitOverrides.preferredContentSizeCategory = size
        window.overrideUserInterfaceStyle = style
        let texts = Texts(directory: KitFiles.strings, language: language) { XCTFail($0) }
        window.rootViewController = UIHostingController(
            rootView: LoginScreen(title: .verbatim(text: "Demo"), app: app, account: app.accounts[0]).environment(
                \.texts, texts))
        window.isHidden = false
        try await waitUntil("the page") { Ear.element("login.title", in: self.window) != nil }
    }

    func testTheReasonIsSaidAndNothingIsCalledDeleted() async throws {
        try await open(.forceLogout, LostUnsent(messages: 2, drafts: 1))
        let reason = try XCTUnwrap(Ear.element("login.notice", in: window)).label
        XCTAssertEqual(reason, Texts.english.resolve(try XCTUnwrap(SignedOutReason.forceLogout.text())))
        // Heard where VoiceOver lands.
        XCTAssertEqual(try XCTUnwrap(Ear.element("login.title", in: window)).object.accessibilityValue, reason)
        XCTAssertNil(Ear.element("login.lost", in: window))
        for element in Ear.elements(window) {
            for words in [element.label, element.object.accessibilityValue ?? ""] {
                for lost in ["deleted", "draft", "unsent"] {
                    XCTAssertFalse(words.lowercased().contains(lost), "\(element.id): \(lost)")
                }
            }
        }
    }

    func testPictures() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        let looks: [(String, TextLanguage, UIUserInterfaceStyle, UIContentSizeCategory)] = [
            ("light-en", .en, .light, .large), ("dark-ru", .ru, .dark, .large),
            ("largest-th", .th, .light, .accessibilityExtraExtraExtraLarge),
        ]
        for (name, language, style, size) in looks {
            try await open(.forceLogout, LostUnsent(messages: 2, drafts: 5), language, style: style, size: size)
            try await Task.sleep(for: .milliseconds(500))
            let picture = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
                window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
            }
            let file = URL(fileURLWithPath: folder).appendingPathComponent("login-ended-\(name).png")
            try XCTUnwrap(picture.pngData()).write(to: file)
            await app.close()
            window.leave()
        }
    }
}

import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The sign-in after the server has ended the session, with what went with it.
@MainActor
final class LostSessionTests: XCTestCase {
    private var window: UIWindow!
    private var app: AppModel!

    override func setUp() async throws { try Ear.listen() }

    override func tearDown() async throws {
        window?.rootViewController = nil
        window?.isHidden = true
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

    func testWhatWentWithTheSessionIsSaid() async throws {
        try await open(.forceLogout, LostUnsent(messages: 2, drafts: 1))
        let words = "Deleted with the ended session: 2 unsent messages, 1 draft."
        XCTAssertEqual(Ear.element("login.lost", in: window)?.label, words)
        XCTAssertNotNil(Ear.element("login.notice", in: window))
        // Heard where VoiceOver lands, behind the reason.
        let value = try XCTUnwrap(Ear.element("login.title", in: window)).object.accessibilityValue
        XCTAssertTrue(value?.hasSuffix("\n\(words)") ?? false)
    }

    func testNothingIsSaidWhereNothingWent() async throws {
        try await open(.forceLogout, LostUnsent(messages: 0, drafts: 0))
        XCTAssertNil(Ear.element("login.lost", in: window))
        XCTAssertNotNil(Ear.element("login.notice", in: window))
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
            let file = URL(fileURLWithPath: folder).appendingPathComponent("login-lost-\(name).png")
            try XCTUnwrap(picture.pngData()).write(to: file)
            await app.close()
            window.isHidden = true
        }
    }
}

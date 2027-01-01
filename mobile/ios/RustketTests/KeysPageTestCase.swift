import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The app's own root over a workspace whose encryption keys wait for the password. No failure names what was typed.
class KeysPageTestCase: PersonPageTestCase {
    nonisolated static let password = "walnut cedar"

    var keys: EncryptionModel { stage.app.accounts[0].encryption }
    var said: [LocalizedText] = []
    var spoken: [String] = []

    override func tearDown() async throws {
        if stage != nil { sheet?.view.endEditing(true) }
        (Say.told, Say.said) = (nil, nil)
        try await super.tearDown()
    }

    func core(says state: Encryption, insecure: Bool = false) {
        stage.account.set(state, insecure: insecure)
        stage.app.accounts[0].readState()
    }

    /// The rooms of the workspace, with the banner over them.
    func start(_ size: UIContentSizeCategory = .large, _ language: TextLanguage = .en) async throws {
        stage = try await RoomStage(language, size: size, pictures: PictureLoaders())
        core(says: .passphraseNeeded(lastWrong: false))
        Say.said = { [weak self] in self?.said.append($0) }
        Say.told = { [weak self] in self?.spoken.append($0) }
        try await waitUntil("the banner") { self.there("rooms.keys") != nil }
    }

    /// Anywhere on the window but in a page over it.
    func there(_ id: String) -> Ear.Element? {
        stage.window.rootViewController.flatMap { Ear.element(id, in: $0.view) }
    }

    @discardableResult
    func tap(_ id: String, line: UInt = #line) async throws -> CGRect {
        try await waitUntil("\(id) is on", line: line) {
            self.there(id).map { !$0.object.accessibilityTraits.contains(.notEnabled) } ?? false
        }
        let one = try XCTUnwrap(there(id), line: line)
        let frame = one.object.accessibilityFrame
        one.activate()
        return frame
    }

    func unlockPage(line: UInt = #line) async throws -> (model: UnlockModel, field: SecretField) {
        try await waitUntil("the page", line: line) { self.isThere("unlock.sheet") && self.secretField != nil }
        return (try XCTUnwrap(stage.app.unlocking, line: line), try XCTUnwrap(secretField, line: line))
    }

    var secretField: SecretField? {
        func find(_ view: UIView) -> SecretField? {
            (view as? SecretField) ?? view.subviews.lazy.compactMap(find).first
        }
        return sheet.flatMap { find($0.view) }
    }

    /// Whether a text on the window or a page over it holds the password.
    func isShown(_ words: String = password) -> Bool {
        ([stage.window.rootViewController].compactMap { $0 } + over).flatMap { Ear.elements($0.view) }.contains {
            $0.label.contains(words) || ($0.object.accessibilityValue ?? "").contains(words)
        }
    }

    // An encrypted room

    func locked(_ numbers: Range<Int>) -> [MessageRow] {
        numbers.map {
            Records.message("\($0)", at: Int64($0) * 1000, body: .encrypted(reason: .locked), follows: $0 % 3 != 0)
        }
    }

    func header(_ body: EncryptedBody? = .enterPassphrase, _ block: EncryptionBlock = .locked) -> RoomHeader {
        Records.header(body: body, send: .encryptionRequired(block: block), encrypted: true)
    }

    func openLocked(_ rows: [MessageRow], _ header: RoomHeader? = nil) async throws {
        room = try await stage.open(Records.timeline(rows).with(header: header ?? self.header()))
        if !rows.isEmpty { try await rest() }
    }
}

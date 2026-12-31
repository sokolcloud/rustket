import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Pictures of the sheet and the strip, for a person to look at, as `RoomThreadPicturesTests` makes them.
@MainActor
final class SendFilesPicturesTests: SendFilesStageCase {
    private var folder = URL(fileURLWithPath: "/")

    private struct Look {
        let name: String
        let language: TextLanguage
        let style: UIUserInterfaceStyle
        let size: UIContentSizeCategory
    }

    private static let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge
    private let looks = [
        Look(name: "light-en", language: .en, style: .light, size: .large),
        Look(name: "dark-ru", language: .ru, style: .dark, size: .large),
        Look(name: "largest-light-ru", language: .ru, style: .light, size: largest),
        Look(name: "largest-dark-en", language: .en, style: .dark, size: largest),
    ]

    func testAll() async throws {
        guard let path = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !path.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        folder = URL(fileURLWithPath: path)
        for (index, look) in looks.enumerated() {
            try await pictures(look, isMirrored: index == 0)
            page.field.resignFirstResponder()
            try await stage.close()
            stage = nil
        }
    }

    private func shoot(_ name: String) async throws {
        try await settle(.milliseconds(800))
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1.3
        let window = stage.window
        let image = UIGraphicsImageRenderer(bounds: window.bounds, format: format).image { _ in
            window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }
        try XCTUnwrap(image.pngData()).write(to: folder.appendingPathComponent("\(name).png"))
    }

    private func find<Part: UIView>(_ kind: Part.Type, in view: UIView) -> Part? {
        view as? Part ?? view.subviews.lazy.compactMap { self.find(kind, in: $0) }.first
    }

    private func scrollView(in view: UIView) -> UIScrollView? {
        if let list = view as? UIScrollView, !(view is UITextView) { return list }
        return view.subviews.lazy.compactMap(scrollView).first
    }

    private func toTheEnd() {
        guard let page = sheets.first?.view, let list = scrollView(in: page) else { return }
        let end = list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height
        list.contentOffset.y = max(-list.adjustedContentInset.top, end)
    }

    private func pictures(_ look: Look, isMirrored: Bool) async throws {
        // Made of the same words in each language: names of files stay as they are.
        let gate = Gate()
        let cleaner: FileCleaner = { file, folder, moved in
            if file.lastPathComponent.hasPrefix("film") {
                moved(0.42)
                await gate.pass()
            }
            return try await Self.cleaner(file, folder, moved)
        }
        try await open(look.language, rows: 12, size: look.size, style: look.style, cleaner: cleaner)
        try await shoot("page-\(look.name)")
        if #available(iOS 17.4, *) {
            composer.attachButton.performPrimaryAction()
            try await shoot("menu-\(look.name)")
            composer.attachButton.contextMenuInteraction?.dismissMenu()
            try await settle()
        }
        camera.isAllowed = false
        composer.attaches(.camera)
        try await waitUntil("why there is no camera") { self.page.presentedOver.first is UIAlertController }
        try await shoot("camera-\(look.name)")
        page.presentedOver.first?.dismiss(animated: false)
        try await nothingIsThere()
        let failure = UploadState.failed(error: ErrorInfo(kind: .network, reason: nil))
        func row(_ id: String, _ name: String, _ state: UploadState, maybe: Bool = false) -> UploadRow {
            UploadRow(id: id, name: name, size: 1000, sent: 420, state: state, asks: false, maybeSent: maybe)
        }
        try room.publish(uploads: [
            row("a", "IMG_20261231_102030.jpg", .uploading), row("b", "The notes of the whole year.pdf", .waiting),
            row("c", "film.mp4", failure, maybe: true),
        ])
        try await shoot("strip-\(look.name)")
        try await stage.openKeyboard()
        try await shoot("strip-keyboard-\(look.name)")
        try room.publish(uploads: [])
        page.field.resignFirstResponder()
        try await settle()

        ChosenFiles.take(
            [try photo("IMG_20261231_102030.jpg"), try photo("film.jpg", .systemPink)], from: .photos, into: sheet)
        let notes = try source("The notes of the whole year.pdf", Data(repeating: 1, count: 120_000))
        ChosenFiles.take([notes, files.appendingPathComponent("gone")], into: sheet)
        try await sheetIsThere()
        try await shoot("sheet-\(look.name)")
        if look.size == .large {
            try await stage.turn(.landscapeRight)
            try await shoot("sheet-turned-\(look.name)")
            try await stage.turn(.portrait)
        }
        gate.open()
        try room.publish(
            try stage.lastTimeline(header: Records.header(encrypted: true, sending: .agreed)))
        ChosenFiles.take(try (0..<8).map { try photo("more \($0).jpg") }, from: .photos, into: sheet)
        try await waitUntil("the note") { self.sheet.note != nil && self.sheet.warning != nil }
        sheet.type("A few words that go with the first of them, and take more than one line of the field.")
        try await shoot("sheet-full-\(look.name)")
        try await waitUntil("the button is on") { self.sheet.canSend && self.sheet.restsUntil == nil }
        let field = try XCTUnwrap(find(UITextView.self, in: sheets[0].view))
        XCTAssertTrue(field.becomeFirstResponder())
        try await settle(.seconds(1))
        try await shoot("sheet-keyboard-\(look.name)")
        toTheEnd()
        try await shoot("sheet-keyboard-end-\(look.name)")
        try await stage.turn(.landscapeRight)
        toTheEnd()
        try await shoot("sheet-turned-keyboard-\(look.name)")
        try await stage.turn(.portrait)
        field.resignFirstResponder()
        try await settle()
        toTheEnd()
        let sending = Gate()
        room.onFile { _ in await sending.pass() }
        sheet.send(sheet.button)
        try await shoot("sheet-sending-\(look.name)")
        sending.open()
        try await waitUntil("nothing is sent any more") { !self.sheet.isSending }
        try room.publish(uploads: [])
        if !sheet.isOpen { try await choose("IMG_20261231_102030.jpg") }
        try await sheetIsThere()
        if isMirrored {
            stage.window.semanticContentAttribute = .forceRightToLeft
            sheets.first?.traitOverrides.layoutDirection = .rightToLeft
            try await shoot("sheet-rtl-\(look.name)")
        }
        sheet.close()
        try await nothingIsThere()
        stage.app.messages.post(
            L10n.mobile_notice_upload_failed, target: PushTarget(account: "a", room: "random", thread: nil))
        try await shoot("message-\(look.name)")
    }
}

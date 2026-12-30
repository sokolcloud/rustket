import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Pictures of a thread's page and of the ways to it, for a person to look at, as `RoomEditPicturesTests` makes them.
@MainActor
final class RoomThreadPicturesTests: XCTestCase {
    private struct Look {
        let name: String
        let language: TextLanguage
        let person, words: String
        let style: UIUserInterfaceStyle
        let size: UIContentSizeCategory
    }

    private let looks: [Look] = {
        let english = "The build is green again, and the notes are in the usual place."
        let russian = "Сборка снова зелёная, а заметки лежат там же, где и всегда."
        let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge
        return [
            Look(
                name: "light-en", language: .en, person: "Maya Lindqvist", words: english, style: .light, size: .large),
            Look(
                name: "dark-ru", language: .ru, person: "Екатерина Воробьёва", words: russian, style: .dark,
                size: .large),
            Look(
                name: "largest-light-ru", language: .ru, person: "Екатерина Воробьёва", words: russian, style: .light,
                size: largest),
            Look(
                name: "largest-dark-en", language: .en, person: "Maya Lindqvist", words: english, style: .dark,
                size: largest),
        ]
    }()

    private var stage: RoomStage!

    override func tearDown() async throws {
        try await stage?.close()
        stage = nil
    }

    func testThread() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for look in looks {
            let (upright, turned) = try await pictures(look)
            for (name, pictures) in [("thread", upright), ("thread-turned", turned)] {
                try XCTUnwrap(sheet(pictures, columns: name == "thread" ? 4 : 2).pngData()).write(
                    to: URL(fileURLWithPath: folder).appendingPathComponent("\(name)-\(look.name).png"))
            }
        }
    }

    private func sheet(_ pictures: [UIImage], columns: Int) -> UIImage {
        let (format, part) = (UIGraphicsImageRendererFormat(), pictures[0].size)
        format.scale = 1.4
        let lines = (pictures.count + columns - 1) / columns
        let size = CGSize(
            width: CGFloat(columns) * (part.width + 12), height: CGFloat(lines) * (part.height + 12))
        return UIGraphicsImageRenderer(size: size, format: format).image { context in
            UIColor.orange.setFill()
            context.fill(CGRect(origin: .zero, size: size))
            for (index, picture) in pictures.enumerated() {
                picture.draw(
                    at: CGPoint(
                        x: CGFloat(index % columns) * (part.width + 12),
                        y: CGFloat(index / columns) * (part.height + 12)))
            }
        }
    }

    private func pictures(_ look: Look) async throws -> (upright: [UIImage], turned: [UIImage]) {
        stage = try await RoomStage(look.language, size: look.size, style: look.style)
        var (upright, turned): ([UIImage], [UIImage]) = ([], [])
        /// `at`: how far down the list, 0 to 1; nil: where it stands.
        func shoot(at place: CGFloat? = nil, isTurned: Bool = false) async throws {
            if isTurned { try await stage.turn(.landscapeRight) }
            try await Task.sleep(for: .seconds(1.2))
            if let place, let list = stage.controller?.view as? UICollectionView {
                let top = -list.adjustedContentInset.top
                let end = max(top, list.contentSize.height + list.adjustedContentInset.bottom - list.bounds.height)
                list.contentOffset.y = top + (end - top) * place
                try await Task.sleep(for: .seconds(0.5))
            }
            if isTurned { turned.append(stage.picture()) } else { upright.append(stage.picture()) }
            if isTurned { try await stage.turn(.portrait) }
        }
        let person = RowRecords.author(look.person)
        func message(
            _ number: Int, thread: ThreadSummary? = nil, unsent: UnsentMark? = nil, inThread: String? = nil
        ) -> MessageRow {
            MessageRow(
                id: "\(number)", revision: 1, tsMs: RowRecords.at + Int64(number) * 60_000, author: person,
                body: RowRecords.plain(look.words), edited: false, thread: thread, tmid: nil, inThread: inThread,
                attachments: [], moreAttachments: 0, partHidden: false, reactions: [], moreReactions: 0,
                delivery: .sent, ephemeral: false, followsPrevious: false, maybeSent: false, threadUnsent: unsent)
        }
        let summary = ThreadSummary(
            replies: 12, lastReplyMs: RowRecords.at, participants: [], following: .following,
            unread: ThreadMark(variant: .thread, filled: false))
        try await stage.open()
        let rows = [
            message(1, thread: summary), message(2, thread: summary, unsent: .waiting),
            message(3, thread: summary, unsent: .failed), message(4, inThread: look.words),
        ]
        try await stage.publish(Records.timeline(rows, version: 3), in: try XCTUnwrap(stage.account.opened.last))
        for place in look.size == .large ? [0] : [0, 0.33, 0.66, 0.9] { try await shoot(at: place) }
        try await shoot(at: 0, isTurned: true)

        stage.app.openThread(of: "1", in: try XCTUnwrap(stage.model))
        try await waitUntil("the thread") { self.stage.model?.chat.thread == "1" && self.stage.model?.phase == .open }
        let thread = try XCTUnwrap(stage.account.opened.last)
        var version: UInt64 = 10
        func show(
            _ parent: MessageRow?, error: ErrorInfo? = nil, following: FollowState = .following, count: Int = 2
        ) throws {
            version += 1
            let info = ThreadInfo(
                tmid: "1", parent: parent, parentError: error, title: L10n.mobile_text(text: look.words), replies: 12,
                following: following, alsoSendDefault: false)
            try thread.publish(
                Records.timeline(
                    (0..<count).map { message(10 + $0) }, version: version, thread: info))
        }
        // The page's own ring, before the first timeline.
        try await shoot()
        try show(nil, error: ErrorInfo(kind: .timeout, reason: nil), following: .notFollowing)
        try await shoot(at: 0)
        let gate = Gate()
        defer { gate.open() }
        thread.onOlder {
            await gate.pass()
            return true
        }
        try XCTUnwrap(stage.model).loadOlder()
        try await shoot(at: 0)
        try show(message(1), following: .unknown)
        gate.open()
        try await shoot(at: 0)
        try await shoot(at: 0, isTurned: true)

        // The box on, over a quote and with a long error.
        let model = try XCTUnwrap(stage.model)
        model.sendAlsoToRoom(true)
        _ = model.quote("11")
        try await shoot()
        thread.onSend { _ in throw FfiError.MessageTooLong(max: 5000) }
        let page = try XCTUnwrap(stage.page)
        page.field.insertText(look.words)
        try await waitUntil("on") { page.sendButton.isEnabled }
        page.sendButton.sendActions(for: .primaryActionTriggered)
        try await waitUntil("the error") { page.composer.value.line != nil }
        try await shoot()
        try await shoot(isTurned: true)
        try await stage.openKeyboard()
        try await shoot()
        try await shoot(isTurned: true)
        page.field.closeKeyboard()

        try await stage.close()
        stage = nil
        return (upright, turned)
    }
}

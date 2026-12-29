import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// Pictures of what can be done with a message, for a person to look at: written into the folder that
/// `RUSTKET_ROW_PICTURES` names, and skipped without it.
@MainActor
final class MessagePicturesTests: XCTestCase {
    private typealias R = RowRecords

    private struct Look {
        let name: String
        let language: TextLanguage
        let person, words: String
        let style: UIUserInterfaceStyle
        let size: UIContentSizeCategory
    }

    private let looks = [
        Look(
            name: "light-en", language: .en, person: "Maya Lindqvist",
            words: "The build is green again, and the notes are in the usual place.", style: .light, size: .large),
        Look(
            name: "dark-ru", language: .ru, person: "Екатерина Воробьёва",
            words: "Сборка снова зелёная, а заметки лежат там же, где и всегда.", style: .dark, size: .large),
        Look(
            name: "largest-ru", language: .ru, person: "Екатерина Воробьёва",
            words: "Сборка снова зелёная.", style: .dark, size: .accessibilityExtraExtraExtraLarge),
        Look(
            name: "largest-en", language: .en, person: "Maya Lindqvist", words: "The build is green again.",
            style: .light, size: .accessibilityExtraExtraExtraLarge),
    ]

    private var stage: RoomStage!

    override func tearDown() async throws {
        try await stage?.close()
        stage = nil
    }

    func testReactionsAndSheets() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for look in looks {
            let pictures = try await pictures(look)
            let (format, part) = (UIGraphicsImageRendererFormat(), pictures[0].size)
            format.scale = 1.4
            let lines = (pictures.count + 3) / 4
            let size = CGSize(width: 4 * (part.width + 12), height: CGFloat(lines) * (part.height + 12))
            let sheet = UIGraphicsImageRenderer(size: size, format: format).image { context in
                UIColor.orange.setFill()
                context.fill(CGRect(origin: .zero, size: size))
                for (index, picture) in pictures.enumerated() {
                    picture.draw(
                        at: CGPoint(
                            x: CGFloat(index % 4) * (part.width + 12), y: CGFloat(index / 4) * (part.height + 12)))
                }
            }
            try XCTUnwrap(sheet.pngData()).write(
                to: URL(fileURLWithPath: folder).appendingPathComponent("message-\(look.name).png"))
        }
    }

    /// Two reactions with one emoji, each with its people.
    func testWhoReactedWithTwoAlike() async throws {
        guard let folder = ProcessInfo.processInfo.environment["RUSTKET_ROW_PICTURES"], !folder.isEmpty else {
            throw XCTSkip("no folder for the pictures")
        }
        for look in looks where look.style == .light {
            stage = try await RoomStage(look.language, size: look.size, style: look.style)
            let row = R.row(
                R.plain(look.words), author: R.author(look.person),
                reactions: [R.reaction("👍", count: 2, mine: true, key: ":+1:"), R.reaction("👍", key: ":thumbsup:")])
            let room = try await stage.open(Records.timeline([row.named("1", atMs: R.at)]))
            room.onWho { _ in
                func users(_ key: String, _ names: [String], mine: Bool = false) -> ReactionUsers {
                    ReactionUsers(
                        key: key, emoji: "👍", imageUrl: nil, count: UInt32(names.count), mine: mine,
                        users: names.map { Reactor(username: $0.lowercased(), name: $0, avatarUrl: "") }, moreUsers: 0)
                }
                return WhoReacted(
                    reactions: [users(":+1:", ["Leo", "Priya"], mine: true), users(":thumbsup:", ["Tom"])],
                    moreReactions: 0)
            }
            stage.model?.showWho("1")
            try await Task.sleep(for: .seconds(1.5))
            try XCTUnwrap(stage.picture().pngData()).write(
                to: URL(fileURLWithPath: folder).appendingPathComponent("who-alike-\(look.name).png"))
            try await close()
            try await stage.close()
            stage = nil
        }
    }

    private func pictures(_ look: Look) async throws -> [UIImage] {
        stage = try await RoomStage(look.language, size: look.size, style: look.style)
        var pictures: [UIImage] = []
        func shoot() async throws {
            try await Task.sleep(for: .seconds(1))
            pictures.append(stage.picture())
        }
        let stubs = [
            R.reaction("👍", count: 12, mine: true, key: ":+1:"), R.reaction("🎉", count: 3, key: ":tada:"),
            R.reaction("❤️", key: ":heart:"), R.reaction(":parrot:", count: 2, key: ":parrot:", imageUrl: "x"),
            R.reaction("😀", key: ":grinning:"), R.reaction("🤔", count: 104, key: ":thinking:"),
        ]
        func row(_ id: Int, _ stubs: [ReactionStub] = [], follows: Bool = false, thread: Bool = false) -> MessageRow {
            R.row(
                R.plain(look.words), author: R.author(look.person),
                thread: thread
                    ? ThreadSummary(replies: 4, lastReplyMs: nil, participants: [], following: .unknown, unread: nil)
                    : nil, reactions: stubs, moreReactions: stubs.count > 3 ? 7 : 0
            ).named("\(id)", atMs: R.at + Int64(id) * 60_000, followsPrevious: follows)
        }
        let isLarge = look.size.isAccessibilityCategory
        let rows =
            isLarge
            ? [row(1, Array(stubs.prefix(2))), row(2, follows: true)]
            : [
                row(0), row(1, stubs), row(2, follows: true), row(3, Array(stubs.prefix(2)), follows: true),
                row(4, Array(stubs.prefix(1)), thread: true),
            ]
        let room = try await stage.open(Records.timeline(rows))
        let gate = Gate()
        defer { gate.open() }
        room.onChange { _ in await gate.pass() }
        let acts = try XCTUnwrap(stage.controller).drawing.acts
        try await shoot()
        for id in isLarge ? ["1", "2"] : ["0", "2", "3", "4"] { acts.choose(.pin, id, atMs: 0) }
        stage.model?.tap(ReactionChip(key: ":+1:", emoji: "👍", isCustom: false, count: "12", isMine: true), of: "1")
        try await shoot()
        gate.open()

        let answer = Gate()
        defer { answer.open() }
        room.onActions { _ in
            await answer.pass()
            return [.react, .quote, .reactions, .copyLink, .pin, .star, .markUnread, .delete]
        }
        acts.more("1", R.at + 60_000, nil)
        try await shoot()
        answer.open()
        try await shoot()
        try await close()
        acts.more("1", R.at + 60_000, nil)
        try await shoot()
        try await close()
        room.onActions { _ in throw FfiError.NotConnected }
        acts.more("2", R.at + 120_000, nil)
        try await shoot()
        try await close()
        acts.pick("1", R.at + 60_000)
        try await shoot()
        try await close()
        room.onWho { _ in throw FfiError.NotConnected }
        acts.showWho("1")
        try await shoot()
        try await close()
        room.onWho { _ in
            func people(_ names: [String]) -> [Reactor] {
                names.map { Reactor(username: $0.lowercased(), name: "\($0) \(look.person)", avatarUrl: "") }
            }
            return WhoReacted(
                reactions: [
                    ReactionUsers(
                        key: ":+1:", emoji: "👍", imageUrl: nil, count: 12, mine: true,
                        users: people(["Leo", "Priya", "Tom"]), moreUsers: 9),
                    ReactionUsers(
                        key: ":tada:", emoji: "🎉", imageUrl: nil, count: 1, mine: false, users: people(["Ana"]),
                        moreUsers: 0),
                ], moreReactions: 5)
        }
        acts.showWho("1")
        try await shoot()
        try await close()
        acts.choose(.delete, "1", atMs: R.at + 60_000)
        try await Task.sleep(for: .seconds(1))
        try await shoot()
        try await close()
        try await stage.close()
        stage = nil
        return pictures
    }

    private func close() async throws {
        stage.model?.closeOver()
        try await waitUntil("closed") { self.stage.page?.presentedOver.isEmpty ?? true }
        try await stage.frames(10)
    }
}

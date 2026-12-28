import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A message that changes on screen looks as one that was so when the room was opened. What comes into a cell while the
/// list is laid out can stay invisible for good, although the tree has it. No failure tells what a message says.
@MainActor
final class RowChangeTests: RoomReadingTestCase {
    private typealias R = RowRecords

    private static let failure = Delivery.failed(error: ErrorInfo(kind: .network, reason: nil))

    private func changed(_ row: MessageRow, revision: UInt64) -> MessageRow {
        MessageRow(
            id: "20", revision: revision, tsMs: 20_000, author: row.author, body: row.body, edited: row.edited,
            thread: row.thread, tmid: row.tmid, inThread: row.inThread, attachments: row.attachments,
            moreAttachments: row.moreAttachments, partHidden: row.partHidden, reactions: row.reactions,
            moreReactions: row.moreReactions, delivery: row.delivery, ephemeral: row.ephemeral,
            encrypted: row.encrypted, collapsed: row.collapsed, call: row.call, maybeSent: row.maybeSent,
            openLock: row.openLock, lostWithApp: row.lostWithApp)
    }

    /// The end of the list, once it stands still.
    private func picture() async throws -> Data? {
        func now() -> Data? {
            let format = UIGraphicsImageRendererFormat()
            format.scale = 1
            let bounds = stage.window.bounds
            let area = CGRect(x: 0, y: bounds.midY, width: bounds.width, height: bounds.height / 2 - 100)
            return UIGraphicsImageRenderer(bounds: area, format: format).pngData { _ in
                stage.window.drawHierarchy(in: bounds, afterScreenUpdates: true)
            }
        }
        var last = now()
        for _ in 0..<50 {
            try await Task.sleep(for: .milliseconds(100))
            let next = now()
            if next == last { return next }
            last = next
        }
        XCTFail("the picture does not stand still")
        return last
    }

    private func expectNoTrace(
        _ states: [(name: String, row: MessageRow)], _ size: UIContentSizeCategory
    ) async throws {
        var alone: [Data?] = []
        for (_, row) in states {
            try await stage?.close()
            try await open(Records.timeline(rows(0..<20) + [changed(row, revision: 1)]), size)
            alone.append(try await picture())
        }
        for (index, picture) in alone.enumerated() {
            XCTAssertFalse(alone[..<index].contains(picture), "\(states[index].name) looks as another one")
        }
        var revision: UInt64 = 1
        func show(_ state: Int) async throws -> Data? {
            revision += 1
            let row = changed(states[state].row, revision: revision)
            try await stage.publish(room.snapshot().with(rows: room.snapshot().rows.dropLast() + [row]), in: room)
            return try await picture()
        }
        for from in states.indices {
            for to in states.indices where to != from {
                _ = try await show(from)
                let picture = try await show(to)
                XCTAssertTrue(picture == alone[to], "\(states[to].name) after \(states[from].name) at \(size.rawValue)")
            }
        }
    }

    /// "Retry" and "Discard" come into a row that was on its way.
    func testAMessageThatWasOnItsWayLooksAsOneMadeAnew() async throws {
        for size in [UIContentSizeCategory.large, .accessibilityExtraLarge] {
            try await expectNoTrace(
                [
                    ("on its way", R.row(delivery: .sending)),
                    ("not sent", R.row(delivery: Self.failure)),
                    ("maybe sent", R.row(delivery: Self.failure, maybeSent: true)),
                    ("sent", R.row()),
                ], size)
        }
    }

    func testAMessageThatChangesLooksAsOneMadeAnew() async throws {
        let thread = ThreadSummary(
            replies: 4, lastReplyMs: 1000, participants: [], following: .following, unread: nil)
        try await expectNoTrace(
            [
                ("bare", R.row()),
                ("edited, with an open lock", R.row(edited: true, openLock: true)),
                ("with reactions", R.row(edited: true, reactions: [R.reaction("+1"), R.reaction("eyes", count: 3)])),
                ("with a quote", R.row(attachments: [R.quote()])),
                ("with a preview", R.row(attachments: [R.preview()], reactions: [R.reaction("+1")])),
                ("with a file", R.row(attachments: [R.file(caption: R.text("words"))])),
                ("in a thread", R.row(thread: thread)),
                (
                    "with a code",
                    R.row(R.rich(R.block(.paragraph, quote: 2, R.span("one")), R.block(.rule), R.block(.paragraph)))
                ),
                ("removed", R.row(.removed)),
            ], .large)
    }
}

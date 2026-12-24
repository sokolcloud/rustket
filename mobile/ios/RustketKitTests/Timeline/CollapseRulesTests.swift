import RustketCore
import XCTest

@testable import RustketKit

private typealias R = RowRecords

final class CollapseRulesTests: XCTestCase {
    private func full(_ collapsed: Collapsed?, delivery: Delivery = .sent) -> MessageRow {
        R.row(
            R.plain("words https"), edited: true,
            thread: ThreadSummary(replies: 4, lastReplyMs: nil, participants: [], following: .following, unread: nil),
            inThread: "parent", attachments: [R.image()], moreAttachments: 1, partHidden: true,
            reactions: [R.reaction("👍")], delivery: delivery, encrypted: .decrypted, collapsed: collapsed)
    }

    func testACollapsedRowIsItsAuthorAndTheLineAndNothingOfTheMessage() {
        let lines: [(Collapsed, String)] = [
            (.ignoredAuthor, "This message was ignored"), (.blockedAuthor, "Message from a blocked user"),
        ]
        for (collapsed, line) in lines {
            let value = RowValue(full(collapsed), in: R.context())
            let face = value.face(startsGroup: true)
            XCTAssertEqual(face.names, ["header", "collapsed"])
            XCTAssertEqual(face.parts.last, .collapsed(CollapsedLine(text: line, show: "Show message")))
            XCTAssertEqual(value.face(startsGroup: false).names, ["collapsed"])
            // Nor with its spoilers shown.
            XCTAssertEqual(value.face(startsGroup: true, showsSpoilers: true), face)
            XCTAssertEqual(face.spoken.label, "Bob, 10:30\n\(line)")
            XCTAssertEqual(face.spoken.actions, [RowAction(name: "Show message", kind: .show)])
            let all = strings(in: face)
            for word in ["words", "parent", "cat", "👍", "edited", "Encrypted", "4 "] {
                XCTAssertFalse(all.contains { $0.contains(word) }, "of the message")
            }
        }
    }

    func testAShownRowIsLikeAnyOther() {
        let plain = RowValue(full(nil), in: R.context())
        for collapsed in [Collapsed.ignoredAuthor, .blockedAuthor] {
            let value = RowValue(full(collapsed), in: R.context())
            for starts in [true, false] {
                XCTAssertEqual(value.face(startsGroup: starts, showsAnyway: true), plain.face(startsGroup: starts))
            }
        }
    }

    func testASystemMessageIsNeverCollapsedAndAFailureIsAlwaysSaid() {
        let system = R.row(.system(text: L10n.room_render_sys_rm), collapsed: .ignoredAuthor)
        XCTAssertEqual(RowValue(system, in: R.context()).face(startsGroup: true).names, ["system"])
        let failed = full(.blockedAuthor, delivery: .failed(error: ErrorInfo(kind: .network, reason: nil)))
        XCTAssertEqual(RowValue(failed, in: R.context()).face(startsGroup: false).names, ["collapsed", "failed"])
    }
}

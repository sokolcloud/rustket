import RustketCore
import XCTest

@testable import RustketKit

/// What a row of the list of threads and the room's button show and say. The words are English on purpose.
final class ThreadListRulesTests: XCTestCase {
    private func value(_ row: ThreadListRow?, waiting: String? = nil, isFailed: Bool = false) -> ThreadListRowValue {
        ThreadListRowValue(
            "p", row, waiting: waiting.map { WaitingText(thread: "p", text: $0, isFailed: isFailed) },
            in: RowRecords.context(now: RowRecords.at))
    }

    func testAWholeRow() {
        let hour: Int64 = 3_600_000
        let row = Records.threadRow(
            "p", at: RowRecords.at - 48 * hour, name: "Ann", preview: "the plan", replies: 3,
            lastReply: RowRecords.at - hour, followers: 2, count: 5, following: .following,
            unread: ThreadMark(variant: .mention, filled: true))
        let shown = value(row)
        let formats = RowRecords.formats()
        XCTAssertEqual(shown.author?.name, "Ann")
        XCTAssertEqual(shown.author?.letter, "A")
        XCTAssertEqual(shown.time, formats.stamp(row.tsMs))
        XCTAssertEqual(shown.preview, "the plan")
        XCTAssertEqual(shown.replies, "Replies: 3")
        XCTAssertEqual(shown.lastReply, "last \(formats.time(RowRecords.at - hour) ?? "")")
        XCTAssertEqual(shown.followers?.more, "+3")
        XCTAssertEqual(shown.unread?.tone, .mention)
        XCTAssertNil(shown.waits)
        XCTAssertNil(shown.mark)
        XCTAssertEqual(
            shown.spoken,
            [
                "Ann", shown.time, "the plan", "Replies: 3", shown.lastReply, "5 followers", shown.unread?.words,
                Texts.english.resolve(L10n.room_panel_thread_following),
            ].compactMap { $0 }.joined(separator: ", "))
        XCTAssertEqual(shown.actions.map(\.kind), [.open, .ring(.unfollow)])
        XCTAssertEqual(shown.actions.map(\.name), ["Replies: 3", "Unfollow thread"])
        // Today the time alone.
        let today = Records.threadRow("p", at: RowRecords.at - hour)
        XCTAssertEqual(value(today).time, formats.time(today.tsMs))
        XCTAssertEqual(value(Records.threadRow("p", following: .unknown)).actions.count, 3)
    }

    /// Android's `aRowShowsTwoFacesAndTheOthersOrTheCount`.
    func testARowShowsTwoFacesAndTheOthersOrTheCount() throws {
        for (faces, count, shown, more, words) in [
            (3, 5, 2, "+3", "5 followers"), (2, 2, 2, nil, "2 followers"), (1, 1, 1, nil, "1 follower"),
            (0, 4, 0, nil, "4 followers"), (2, 1, 2, nil, "2 followers"),
        ] as [(Int, UInt64, Int, String?, String)] {
            let followers = try XCTUnwrap(value(Records.threadRow("p", followers: faces, count: count)).followers)
            XCTAssertEqual(followers.faces.count, shown)
            XCTAssertEqual(followers.more, more)
            XCTAssertEqual(followers.count, words)
        }
        XCTAssertNil(value(Records.threadRow("p", followers: 0)).followers)
    }

    /// One mark, by the rule of the room list.
    func testWhatWaitsAndItsMark() {
        let row = Records.threadRow("p")
        XCTAssertEqual(value(row, waiting: "my words").waits, "Not sent: my words")
        XCTAssertEqual(value(row, waiting: "my words").mark, .draft)
        XCTAssertEqual(value(row, waiting: "my words", isFailed: true).mark, .notSent)
        XCTAssertEqual(value(Records.threadRow("p", unsent: .failed)).mark, .notSent)
        XCTAssertEqual(value(Records.threadRow("p", unsent: .waiting)).mark, .waiting)
        XCTAssertEqual(value(Records.threadRow("p", unsent: .failed), waiting: "x").mark, .notSent)
        // From the store alone.
        let alone = value(nil, waiting: "my words")
        XCTAssertNil(alone.author)
        XCTAssertNil(alone.preview)
        XCTAssertEqual(alone.spoken, "Not sent: my words")
        XCTAssertEqual(alone.actions.map(\.kind), [.open])
        XCTAssertEqual(alone.actions.map(\.name), ["Not sent: my words"])
        XCTAssertTrue(value(Records.threadRow("p", unsent: .failed)).spoken.contains("Not sent"))
        let both = value(Records.threadRow("p", unsent: .failed), waiting: "x").spoken
        XCTAssertEqual(both.components(separatedBy: "Not sent").count, 2, "it is heard once")
    }

    func testAWaitingTextIsOneShortLine() {
        func line(_ text: String) -> String { WaitingText(thread: "p", text: text, isFailed: false).line }
        XCTAssertEqual(line("  one\n\n two\tthree "), "one two three")
        XCTAssertEqual(line(String(repeating: "a", count: 400)).count, 400)
        XCTAssertEqual(line(String(repeating: "a", count: 401)), String(repeating: "a", count: 400) + "…")
        XCTAssertEqual(line(String(repeating: "a", count: 1 << 20)).count, 401)
    }

    func testTheWordsAreCutWhereTheCoreRefuses() {
        let longest = String(repeating: "я", count: 1000)
        XCTAssertEqual(ThreadListRules.cut(longest), longest)
        XCTAssertEqual(ThreadListRules.cut(longest + "x"), longest)
        // It counts scalars, not letters.
        XCTAssertEqual(ThreadListRules.cut(String(repeating: "👩‍🚀", count: 400)).unicodeScalars.count, 1000)
        XCTAssertEqual(ThreadListRules.cut(""), "")
    }

    func testWhatIsHeardOfTheButton() {
        func said(_ mark: Indicator?, _ unread: [String] = [], hasText: Bool = false) -> Spoken? {
            ThreadListRules.button(Records.header(unreadThreads: unread, mark: mark), hasText: hasText)?
                .spoken(.english)
        }
        func mark(_ count: UInt64, _ variant: BadgeVariant?, dot: Bool = false) -> Indicator {
            Indicator(count: count, variant: variant, dot: dot, highlighted: false, marked: false)
        }
        XCTAssertEqual(said(nil), Spoken(label: "Threads", value: ""))
        XCTAssertEqual(said(mark(3, .mention)), Spoken(label: "Threads", value: "3 unread messages, Mentions you"))
        XCTAssertEqual(said(mark(1, .unread)), Spoken(label: "Threads", value: "1 unread message"))
        XCTAssertEqual(
            said(mark(0, .thread, dot: true)), Spoken(label: "Threads", value: "Unread messages in threads"))
        XCTAssertEqual(said(mark(0, .muted, dot: true)), Spoken(label: "Threads", value: "Unread messages"))
        XCTAssertEqual(said(nil, ["p"]), Spoken(label: "Threads", value: "Unread messages"))
        XCTAssertEqual(said(nil, hasText: true), Spoken(label: "Threads", value: "Draft"))
        XCTAssertEqual(ThreadListRules.button(Records.header(), hasText: true)?.mark, .draft)
        XCTAssertEqual(ThreadListRules.button(Records.header(), hasText: true)?.opens, .all)
    }

    func testTheSentencesInPlaceOfTheSearch() {
        let all: [SearchBlock] = [.encrypted, .asks, .asksHere, .unknown]
        assertResolvable(all.map(ThreadListRules.sentence))
        XCTAssertEqual(Set(all.map { ThreadListRules.sentence($0).key }).count, 4)
        XCTAssertEqual(all.map { ThreadListRules.kept("x", under: $0) }, ["", "", "", "x"])
        XCTAssertEqual(ThreadListRules.kept("x", under: nil), "x")
    }
}

import RustketCore
import XCTest

@testable import RustketKit

final class RoomListViewTests: XCTestCase {
    private func mark(_ count: UInt64, _ variant: BadgeVariant, dot: Bool = false, rooms: UInt64 = 1) -> FoldedMark {
        FoldedMark(count: count, variant: variant, dot: dot, rooms: rooms)
    }

    private func header(_ section: RoomSection, folded: Bool = true) throws -> SectionHeader {
        let view = RoomListView(Records.list(1, section), folded: folded ? [section.id] : [])
        guard case .header(let header)? = view.items.first else { throw Unknown(what: "item") }
        return header
    }

    func testAFoldedSectionShowsTheFacadesMark() throws {
        let row = Records.row("a")
        let count = Records.section("c", row, folded: mark(4, .mention, rooms: 3))
        XCTAssertEqual(try header(count).mark, .count(Badge(count: 4, tone: .mention)))
        let dot = Records.section("d", row, folded: mark(0, .groupMention, dot: true, rooms: 2))
        XCTAssertEqual(try header(dot).mark, .dot(.groupMention, rooms: 2))
        // Rows that look unread do not make a mark that the facade did not give.
        let unread = Records.row(
            "u", indicator: Indicator(count: 2, variant: .unread, dot: false, highlighted: true, marked: true))
        XCTAssertNil(try header(Records.section("n", unread)).mark)
        // Only a folded header shows it.
        XCTAssertNil(try header(count, folded: false).mark)
    }

    func testTheSectionsKeepTheirOrderAndFoldedRoomsAreHidden() {
        let list = Records.list(
            5, Records.section("favorites", Records.row("f1")),
            Records.section("channels", Records.row("c1"), Records.row("c2"), folded: mark(1, .mention)))
        let open = RoomListView(list, folded: [])
        XCTAssertEqual(open.items.map(\.id), ["s:favorites", "r:f1", "s:channels", "r:c1", "r:c2"])
        XCTAssertEqual(open.roomCount, 3)
        XCTAssertEqual(open.revision, 5)
        let folded = RoomListView(list, folded: ["channels", "gone"])
        XCTAssertEqual(folded.items.map(\.id), ["s:favorites", "r:f1", "s:channels"])
        // Still in the list: a page finds its room.
        XCTAssertEqual(folded.row("c2")?.rid, "c2")
        XCTAssertNil(folded.row("c3"))
        XCTAssertEqual(folded.roomCount, 3)
    }

    func testARoomInTwoSectionsGetsTwoKeys() {
        let list = Records.list(
            1, Records.section("unread", Records.row("x")), Records.section("channels", Records.row("x")))
        XCTAssertEqual(
            RoomListView(list, folded: []).items.map(\.id), ["s:unread", "r:x", "s:channels", "r:channels/x"])
    }

    func testAHeaderSaysWhetherItIsFoldedAndWhatItHides() throws {
        func spoken(_ section: RoomSection, folded: Bool = true) throws -> Spoken {
            SectionRules.spoken(try header(section, folded: folded), texts: .english)
        }
        let row = Records.row("a")
        let counted = Records.section("Channels", row, folded: mark(4, .mention))
        XCTAssertEqual(try spoken(counted), Spoken(label: "Channels", value: "Collapsed, Unread: 4, Mentions you"))
        XCTAssertEqual(try spoken(counted, folded: false), Spoken(label: "Channels", value: "Expanded"))
        let plain = Records.section("Channels", row, folded: mark(2, .unread))
        XCTAssertEqual(try spoken(plain).value, "Collapsed, Unread: 2")
        let dot = Records.section("Channels", row, folded: mark(0, .thread, dot: true, rooms: 3))
        XCTAssertEqual(try spoken(dot).value, "Collapsed, Unread: 3, Unread messages in threads")
        XCTAssertEqual(try spoken(Records.section("Channels", row)).value, "Collapsed")
    }

    func testEachUserOfAWorkspaceHasTheirOwnFolds() {
        var folds = FoldMemory()
        folds.signedIn("alice")
        folds.toggle("channels")
        folds.signedIn("alice")
        XCTAssertEqual(folds.folded, ["channels"])
        folds.signedIn("bob")
        XCTAssertEqual(folds.folded, [])
        folds.toggle("direct")
        folds.signedOut()
        XCTAssertEqual(folds.folded, [])
        folds.signedIn("alice")
        XCTAssertEqual(folds.folded, ["channels"])
        folds.toggle("channels")
        XCTAssertEqual(folds.folded, [])
        folds.signedIn("bob")
        XCTAssertEqual(folds.folded, ["direct"])
    }

    func testAFoldMadeBeforeTheUserIsKnownIsTheirs() {
        var folds = FoldMemory()
        folds.toggle("channels")
        folds.signedIn("alice")
        XCTAssertEqual(folds.folded, ["channels"])
        folds.signedOut()
        folds.signedIn("bob")
        XCTAssertEqual(folds.folded, [])
        folds.signedOut()
        folds.toggle("direct")
        folds.signedIn("alice")
        XCTAssertEqual(folds.folded, ["channels", "direct"])
    }

    /// The mark of a draft changes nothing else of the list.
    func testAListWithAMarkIsTheSameList() {
        let sections = [Records.section("s", Records.row("general"), Records.row("random"))]
        let list = RoomListSnapshot(
            revision: 4, filter: "x", loaded: true, sections: sections, unreadTotal: 7, caughtUp: true)
        let marked = list.marked(["general"])
        XCTAssertEqual(marked.sections.row("general")?.hasDraft, true)
        XCTAssertEqual(marked.sections.row("random"), sections.row("random"))
        XCTAssertEqual(
            RoomListSnapshot(
                revision: marked.revision, filter: marked.filter, loaded: marked.loaded, sections: sections,
                unreadTotal: marked.unreadTotal, caughtUp: marked.caughtUp), list)
    }

    /// Nor of its row, whose fields are copied one by one: each has a value here that is not its default.
    func testARowWithAMarkIsTheSameRow() throws {
        func row(hasDraft: Bool) -> RoomRow {
            RoomRow(
                rid: "general", kind: .direct, name: "Leo", roomName: "leo", avatarUrl: "https://a.example.com/leo",
                indicator: Indicator(count: 2, variant: .mention, dot: true, highlighted: true, marked: true),
                favorite: true, muted: true, readOnly: true, encrypted: true, invited: true, hasDraft: hasDraft,
                dmStatus: .away, lastActivityMs: 1,
                preview: RoomPreview(kind: .text, text: L10n.mobile_text(text: "x"), tsMs: 2), read: true,
                lastSeenMs: 3, lastMessageMs: 4, lastMessageOwn: true, unsent: .waiting)
        }
        let list = Records.list(1, Records.section("s", row(hasDraft: false)))
        let marked = try XCTUnwrap(list.marked(["general"]).sections.row("general"))
        XCTAssertEqual(marked, row(hasDraft: true))
        for field in Mirror(reflecting: marked).children {
            let name = field.label ?? ""
            XCTAssertNotEqual(field.value as? Bool, false, "\(name) needs a value in this test")
            let value = Mirror(reflecting: field.value)
            XCTAssertFalse(value.displayStyle == .optional && value.children.isEmpty, "\(name) needs a value, too")
        }
    }
}

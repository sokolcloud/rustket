import RustketCore
import XCTest

@testable import RustketKit

/// A row's fields to what is drawn and what is heard.
final class RowRulesTests: XCTestCase {
    private func indicator(
        _ count: UInt64 = 0, _ variant: BadgeVariant? = nil, dot: Bool = false, bold: Bool = false, marked: Bool = false
    ) -> Indicator {
        Indicator(count: count, variant: variant, dot: dot, highlighted: bold, marked: marked)
    }

    private func look(_ indicator: Indicator) -> RowLook {
        RowRules.look(Records.row("r", indicator: indicator), presence: true)
    }

    func testANumberShowsOnlyWithACountAndTakesItsColourFromTheVariant() {
        XCTAssertNil(look(indicator()).badge)
        XCTAssertEqual(look(indicator(3, .mention)).badge, Badge(count: 3, tone: .mention))
        XCTAssertEqual(look(indicator(1, .groupMention)).badge?.tone, .groupMention)
        XCTAssertEqual(look(indicator(2, .thread)).badge?.tone, .thread)
        XCTAssertEqual(look(indicator(2, .unread)).badge?.tone, .unread)
        XCTAssertEqual(look(indicator(2, .muted)).badge?.tone, .muted)
        XCTAssertEqual(look(indicator(2)).badge?.tone, .unread)
        XCTAssertNil(look(indicator(0, .mention)).badge)
    }

    func testBoldFollowsHighlightedAlone() {
        XCTAssertTrue(look(indicator(bold: true)).bold)
        XCTAssertFalse(look(indicator(marked: true)).bold)
        XCTAssertFalse(look(indicator(4, .mention)).bold)
    }

    func testAChannelUnreadWithoutANumberIsBoldAlone() {
        let look = look(indicator(bold: true, marked: true))
        XCTAssertTrue(look.bold)
        XCTAssertNil(look.badge)
        XCTAssertNil(look.dot)
    }

    func testTheDotShowsOnlyWithoutABadge() {
        XCTAssertEqual(look(indicator(0, .unread, dot: true)).dot, .unread)
        XCTAssertEqual(look(indicator(0, .mention, dot: true)).dot, .mention)
        XCTAssertNil(look(indicator(bold: true, marked: true)).dot)
        let both = look(indicator(1, .unread, dot: true))
        XCTAssertNil(both.dot)
        XCTAssertEqual(both.badge?.count, 1)
    }

    func testAMutedRoomWithAMentionKeepsItsRedNumber() {
        let row = Records.row("r", indicator: indicator(2, .mention, bold: true), marks: [.muted])
        let look = RowRules.look(row, presence: true)
        XCTAssertEqual(look.badge, Badge(count: 2, tone: .mention))
        XCTAssertEqual(look.marks, [.muted])
        XCTAssertTrue(look.bold)
    }

    func testEachMarkComesFromItsOwnField() {
        func marks(_ marks: Set<RowMark>) -> [RowMark] {
            RowRules.look(Records.row("r", marks: marks), presence: true).marks
        }
        XCTAssertEqual(marks([]), [])
        for mark in RowMark.allCases { XCTAssertEqual(marks([mark]), [mark]) }
        // One mark of what was typed: failed, then waiting, then a draft.
        XCTAssertEqual(marks(Set(RowMark.allCases)), [.favorite, .muted, .notSent, .encrypted, .invited])
        XCTAssertEqual(marks([.waiting, .draft]), [.waiting])
    }

    /// The list says "encrypted" also of a room into which readable text goes: its header knows better.
    func testTheKeyOfAnOpenRoomIsItsHeaders() {
        let listed = [RowMark.favorite, .encrypted, .invited]
        XCTAssertEqual(RowRules.marks(listed, header: nil), listed)
        XCTAssertEqual(RowRules.marks(listed, header: Records.header(encrypted: true, marked: true)), listed)
        for header in [
            Records.header(send: .askUnencrypted(why: .noKey, keyLocked: false), encrypted: true),
            Records.header(encrypted: true, sending: .agreed), Records.header(),
        ] {
            XCTAssertEqual(RowRules.marks(listed, header: header), [.favorite, .invited])
        }
        // Encrypted since the list was told, or not in the list at all; in the order of the list.
        XCTAssertEqual(
            RowRules.marks([.invited, .waiting], header: Records.header(encrypted: true, marked: true)),
            [.waiting, .encrypted, .invited])
        XCTAssertEqual(RowRules.marks([], header: Records.header(marked: true)), [.encrypted])
    }

    /// It stands in the field below, and would come at the first letter.
    func testTheDraftIsNoMarkOfAnOpenRoom() {
        for header in [nil, Records.header()] {
            XCTAssertEqual(RowRules.marks([.muted, .draft], header: header), [.muted])
            for mark in [RowMark.notSent, .waiting] { XCTAssertEqual(RowRules.marks([mark], header: header), [mark]) }
        }
    }

    func testEveryKindHasItsSymbol() {
        let kinds: [(RoomKind, KindIcon)] = [
            (.channel, .channel), (.private, .privateGroup), (.direct, .direct), (.groupDirect, .groupDirect),
            (.discussion, .discussion), (.team(private: false), .team), (.team(private: true), .privateTeam),
            (.omnichannel, .omnichannel),
        ]
        for (kind, icon) in kinds {
            XCTAssertEqual(RowRules.look(Records.row("r", kind: kind), presence: true).kind, icon)
        }
        XCTAssertEqual(Set(kinds.map(\.1)), Set(KindIcon.allCases))
    }

    func testPresenceIsTheDirectPartnersAndOnlyWhileItIsKnown() {
        func presence(_ kind: RoomKind, _ status: PresenceStatus?, known: Bool = true) -> PresenceStatus? {
            RowRules.look(Records.row("d", kind: kind, status: status), presence: known).presence
        }
        XCTAssertEqual(presence(.direct, .away), .away)
        XCTAssertEqual(presence(.direct, .offline), .offline)
        XCTAssertNil(presence(.direct, nil))
        XCTAssertNil(presence(.groupDirect, .online))
        XCTAssertNil(presence(.direct, .online, known: false))
    }

    func testKindsMarksAndPresenceHaveNamesOfTheirOwn() {
        let statuses: [PresenceStatus] = [.online, .away, .busy, .offline]
        let texts =
            KindIcon.allCases.map(RowRules.kindText) + RowMark.allCases.map(RowRules.markText)
            + statuses.map(RowRules.presenceText)
        assertResolvable(texts)
        XCTAssertEqual(Set(texts.map(\.key)).count, texts.count)
    }

    /// Beside what the room says otherwise: that it is muted, or how much is unread there.
    func testADraftIsSaidInEveryLanguage() throws {
        let unread = Indicator(count: 3, variant: .muted, dot: false, highlighted: false, marked: false)
        var words: Set<String> = []
        for language in TextLanguage.allCases {
            let texts = Texts(directory: KitFiles.strings, language: language) { XCTFail($0) }
            let draft = texts.resolve(L10n.mobile_room_mark_draft)
            words.insert(draft)
            for marks in [[RowMark.draft], [.muted, .draft]] {
                let row = Records.row("r", indicator: unread, marks: Set(marks))
                let look = RowRules.look(row, presence: true)
                let spoken = RowRules.spoken(row, look, time: nil, texts: texts)
                let parts = spoken.label.components(separatedBy: ", ")
                for mark in marks { XCTAssertTrue(parts.contains(texts.resolve(RowRules.markText(mark)))) }
                XCTAssertEqual(look.badge?.count, 3)
                XCTAssertTrue(spoken.value.contains("3"))
            }
        }
        XCTAssertEqual(words.count, TextLanguage.allCases.count)
    }

    func testBadgesKeepTheirColoursInLightAndDark() {
        let fixed: [(BadgeTone, UInt32)] = [
            (.mention, 0xB43C4C), (.groupMention, 0x955828), (.thread, 0x2C65BA), (.unread, 0x6C737A),
        ]
        for dark in [false, true] {
            for (tone, ground) in fixed {
                XCTAssertEqual(
                    BadgePalette.of(tone, dark: dark), BadgeColors(background: ground, content: 0xFFFFFF))
            }
        }
        XCTAssertNotEqual(BadgePalette.of(.muted, dark: false), BadgePalette.of(.muted, dark: true))
    }

    func testTheDigitsOfABadgeCanBeRead() {
        for tone in BadgeTone.allCases {
            for dark in [false, true] {
                let colors = BadgePalette.of(tone, dark: dark)
                XCTAssertGreaterThan(Contrast.of(colors.content, colors.background), 4.5)
            }
        }
    }

    // What is heard

    private func spoken(_ row: RoomRow, presence: Bool = true, time: String? = nil) -> Spoken {
        RowRules.spoken(row, RowRules.look(row, presence: presence), time: time, texts: .english)
    }

    func testARowIsReadInOneOrder() {
        let row = Records.row(
            "d", name: "Priya", kind: .direct, indicator: indicator(2, .mention, bold: true),
            marks: [.favorite, .muted], status: .busy, preview: "See you")
        XCTAssertEqual(
            spoken(row, time: "11:20"),
            Spoken(
                label: "Busy, Direct message, Priya, Favorite, Notifications off, 11:20, See you",
                value: "2 unread messages, Mentions you"))
        XCTAssertFalse(spoken(row, presence: false).label.contains("Busy"))
    }

    func testAnEmptyPartLeavesNoComma() {
        XCTAssertEqual(
            spoken(Records.row("c", name: "design", preview: "")), Spoken(label: "Channel, design", value: ""))
        XCTAssertEqual(spoken(Records.row("c", name: " ")).label, "Channel")
    }

    /// The number is that of the unread messages: three with one mention are not three mentions.
    func testTheValueSaysTheNumberAndWhatItsColourMeans() {
        func value(_ indicator: Indicator) -> String { spoken(Records.row("c", indicator: indicator)).value }
        XCTAssertEqual(value(indicator(1, .unread, bold: true)), "1 unread message")
        XCTAssertEqual(value(indicator(3, .groupMention)), "3 unread messages, Mentions everyone")
        XCTAssertEqual(value(indicator(3, .muted)), "3 unread messages")
        XCTAssertEqual(value(indicator(bold: true, marked: true)), "Unread messages")
        XCTAssertEqual(value(indicator(0, .unread, dot: true)), "Unread messages")
        XCTAssertEqual(value(indicator(marked: true)), "")
        assertResolvable(BadgeTone.allCases.compactMap(RowRules.badgeKindText))
        XCTAssertEqual(
            BadgeTone.allCases.filter { RowRules.badgeKindText($0) == nil }, [.unread, .muted])
        // A number that no signed one holds.
        XCTAssertTrue(value(indicator(.max, .unread)).hasPrefix("9223372036854775807 "))
    }

    func testNothingOfARoomIsPrinted() {
        let row = Records.row("rid-7Hq", name: "name-7Hq", preview: "preview-7Hq")
        let list = Records.list(1, Records.section("section-7Hq", row))
        let view = RoomListView(list, folded: [])
        let values: [Any] = [
            spoken(row), view, view.items, RoomPlace.shown(row), HomePlace.room(rid: row.rid),
            HomePath(server: "a", places: [.room(rid: row.rid)]),
            Navigator(path: HomePath(server: "a", places: [.room(rid: row.rid)])),
        ]
        for value in values {
            var text = "\(value)" + String(reflecting: value)
            dump(value, to: &text)
            XCTAssertFalse(text.contains("7Hq"), "\(type(of: value))")
        }
    }
}

/// WCAG's contrast of two colours, 0xRRGGBB.
enum Contrast {
    static func of(_ a: UInt32, _ b: UInt32) -> Double {
        let (a, b) = (luminance(a), luminance(b))
        return (max(a, b) + 0.05) / (min(a, b) + 0.05)
    }

    private static func luminance(_ color: UInt32) -> Double {
        func part(_ shift: UInt32) -> Double {
            let value = Double((color >> shift) & 0xFF) / 255
            return value <= 0.04045 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * part(16) + 0.7152 * part(8) + 0.0722 * part(0)
    }
}

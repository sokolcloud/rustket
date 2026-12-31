import RustketCore
import XCTest

@testable import RustketKit

private typealias P = PeopleRecords
private typealias R = RowRecords

final class CardRulesTests: XCTestCase {
    func testTheClockMovesAtTheNextMinute() {
        for (now, next): (Int64, Int64) in [(0, 60_000), (59_999, 60_000), (60_000, 120_000), (-1, 0), (-60_000, 0)] {
            XCTAssertEqual(CardRules.nextMinute(now), next)
        }
        let now = Date(timeIntervalSince1970: 90.5)
        XCTAssertEqual(PersonCard.nextMinute(after: now).timeIntervalSince1970, 120)
    }

    func testTheTimeIsInTheFormOfThePhone() throws {
        let card = PersonCard(core: P.card(offsetMin: 330))
        let now = Date(timeIntervalSince1970: 9 * 3600)
        let british = try XCTUnwrap(card.localTime(now, R.formats("en_GB", zone: .gmt)))
        XCTAssertEqual(Texts.english.resolve(british), "Local time 14:30")
        let american = Texts.english.resolve(try XCTUnwrap(card.localTime(now, R.formats("en_US", zone: .gmt))))
        XCTAssertTrue(american.contains("2:30") && american.contains("PM"), "of twelve hours")
        XCTAssertNil(PersonCard(core: P.card()).localTime(now, R.formats("en_GB", zone: .gmt)))
    }

    func testWhoseCardATapOpens() {
        func mention(_ kind: MentionKind, _ target: String = "leo") -> MentionRef {
            MentionRef(kind: kind, target: target)
        }
        XCTAssertEqual(CardRules.ofMention(mention(.user), me: "maya"), "leo")
        XCTAssertEqual(CardRules.ofMention(mention(.user), me: nil), "leo")
        XCTAssertNil(CardRules.ofMention(mention(.user, "Maya"), me: "maya"), "one's own")
        XCTAssertNil(CardRules.ofMention(mention(.user, ""), me: "maya"))
        for kind in [MentionKind.all, .here, .room] { XCTAssertNil(CardRules.ofMention(mention(kind), me: "maya")) }
        XCTAssertEqual(CardRules.ofAuthor(R.author()), "u-bob")
        XCTAssertNil(CardRules.ofAuthor(Author(userId: "", username: "bob", name: "Bob", avatarUrl: nil, isMe: false)))
    }

    func testAFailureOffersRetryWhereItCanHelp() {
        for error: FfiError in [.Refused(refusal: .unknownUser), .InvalidArgument(reason: "x")] {
            let failure = CardRules.failure(error)
            XCTAssertEqual(failure.text, L10n.mobile_card_unknown_user)
            XCTAssertFalse(failure.offersRetry)
        }
        XCTAssertFalse(CardRules.failure(FfiError.Refused(refusal: .notAllowed)).offersRetry)
        let others: [any Error] = [
            FfiError.Network(reason: "x"), FfiError.NotConnected, FfiError.Refused(refusal: .other), NoFfiError(),
            FfiError.RateLimited(retryAfterMs: 5), FfiError.UnknownRoom,
        ]
        for error in others {
            XCTAssertTrue(CardRules.failure(error).offersRetry)
            XCTAssertEqual(CardRules.failure(error).text, Sentences.inRoom(error))
        }
    }

    func testWhyNoDirectMessageWasOpened() {
        XCTAssertEqual(CardRules.unopened(FfiError.Refused(refusal: .other)), L10n.mobile_find_unknown_user)
        XCTAssertEqual(CardRules.unopened(FfiError.InvalidArgument(reason: "x")), L10n.directory_open_failed)
        XCTAssertEqual(CardRules.unopened(FfiError.UnknownRoom), L10n.mobile_find_unknown_room)
        let refused = FfiError.Refused(refusal: .notAllowed)
        XCTAssertEqual(CardRules.unopened(refused), Sentences.inRoom(refused))
        XCTAssertNil(CardRules.unopened(FfiError.Cancelled))
    }

    func testAnUnknownEndIsOneAlsoOutsideTheFacade() {
        XCTAssertEqual(MemberRules.end(.mute, "Bob", NoFfiError()).line, L10n.mobile_member_may_have_happened)
        XCTAssertEqual(
            MemberRules.end(ofBlock: .block, "Bob", error: NoFfiError()).line, L10n.mobile_block_unknown(user: "Bob"))
        let report = ReportRules.end(.message("m"), NoFfiError(), sendable: true)
        XCTAssertEqual(report.line.text, L10n.mobile_report_maybe_sent)
    }

    // A row

    private func runs(_ target: MentionRef, spoiler: Bool = false) -> [RichRun] {
        let text = R.rich(R.block(.paragraph, R.span("words", spoiler: spoiler, mention: target)))
        let face = RowValue(R.row(text), in: R.context(me: "maya")).face(startsGroup: true)
        return face.parts.flatMap { part -> [RichRun] in
            if case .text(let text) = part { text.blocks.flatMap(\.runs) } else { [] }
        }
    }

    func testAMentionCarriesWhoseCardItOpens() {
        XCTAssertTrue(runs(MentionRef(kind: .user, target: "leo")).map(\.person) == ["leo"])
        XCTAssertTrue(runs(MentionRef(kind: .user, target: "maya")).map(\.person) == [nil], "one's own")
        XCTAssertTrue(runs(MentionRef(kind: .all, target: "all")).map(\.person) == [nil])
        XCTAssertTrue(runs(MentionRef(kind: .user, target: "leo"), spoiler: true).map(\.person) == [nil], "covered")
    }

    func testAMentionIsALinkThatOnlyItsRowKnows() throws {
        for name in ["leo", "l.e-o_1", "лео", "a/b?c#d%41 e", "@", "👍🏽"] {
            let run = RichRun("@x", person: name)
            XCTAssertTrue(run.tap.flatMap(PersonLink.person) == name)
        }
        XCTAssertNil(RichRun("x").tap)
        let link = try XCTUnwrap(URL(string: "https://example.org/rustket-person:leo"))
        XCTAssertTrue(RichRun("x", link: link, person: "leo").tap == link)
        XCTAssertNil(PersonLink.person(link))
        // A message that names one has no link there.
        let row = R.row(R.rich(R.block(.paragraph, R.span("x", link: "rustket-person:leo"))))
        let runs = RowValue(row, in: R.context()).face(startsGroup: true).parts.flatMap { part -> [RichRun] in
            if case .text(let text) = part { text.blocks.flatMap(\.runs) } else { [] }
        }
        XCTAssertFalse(runs.isEmpty)
        XCTAssertTrue(runs.allSatisfy { $0.tap == nil })
    }

    /// Also of a row that is in one group with the one above, and whose picture is not drawn.
    func testEachMessageOffersItsAuthorsCardByEar() {
        let value = RowValue(R.row(), in: R.context())
        for starts in [true, false] {
            let actions = value.face(startsGroup: starts).spoken.actions.filter {
                if case .author = $0.kind { true } else { false }
            }
            XCTAssertEqual(actions.map(\.kind), [.author("u-bob")])
            XCTAssertEqual(value.face(startsGroup: starts).spoken.actions.last, actions.last, "behind the links")
            XCTAssertEqual(actions.map(\.name), ["Bob: \(Texts.english.resolve(L10n.room_panel_user_info))"])
        }
    }

    // The report's names

    func testAReportNamesTheUserNameAndNotWhatStandsBesideIt() {
        let row = R.row(author: R.author("Somebody else", username: "bob"))
        XCTAssertEqual(ReportAbout.author(of: row, "m"), .author("m", name: "bob"))
        let nameless = R.row(author: R.author("Bob", username: " "))
        XCTAssertEqual(ReportAbout.author(of: nameless, "m"), .author("m", name: "Bob"))
        XCTAssertEqual(ReportRules.title(.author(of: nil, "m")), L10n.moderation_act_report_user)
        XCTAssertEqual(
            ReportRules.title(.person(P.card(username: "bob", name: "x"))),
            L10n.moderation_report_user_title(user: "bob"))
        XCTAssertEqual(ReportRules.title(.message("m")), L10n.room_timeline_report_title)
        XCTAssertEqual(ReportRules.body(.message("m")), L10n.room_timeline_report_body)
        XCTAssertEqual(ReportRules.body(.person("u", name: "bob")), L10n.moderation_report_user_body)
        XCTAssertEqual(ReportRules.most, 2000)
    }

    /// The rest of the field may be more than there is room for, or one character of many scalars.
    func testAFieldIsNeverPartedWithinACharacter() {
        let family = "👨‍👩‍👧"
        for most in 1..<family.unicodeScalars.count {
            let (text, cursor) = ReportRules.fitted("", family, most: most)
            XCTAssertEqual(text, "")
            XCTAssertEqual(cursor, 0)
        }
        XCTAssertEqual(ReportRules.fitted("", "a" + family, most: 3).text, "a")
        XCTAssertEqual(ReportRules.fitted("abcdef", "abcdefg", most: 3).text, "abc")
    }

    /// Two that stand side by side open two cards.
    func testMentionsSideBySideStayApart() {
        let spans = ["leo", "eva"].map { R.span("@" + $0, mention: MentionRef(kind: .user, target: $0)) }
        let row = R.row(R.rich(R.block(.paragraph, spans[0], spans[1])))
        let runs = RowValue(row, in: R.context(me: "maya")).face(startsGroup: true).parts.flatMap { part in
            if case .text(let text) = part { text.blocks.flatMap(\.runs) } else { [RichRun]() }
        }
        XCTAssertTrue(runs.map(\.person) == ["leo", "eva"])
        XCTAssertTrue(runs.map(\.text) == ["@leo", "@eva"])
    }

    func testALineOfTheSystemOffersNoCardByEar() {
        let value = RowValue(R.row(.system(text: L10n.room_render_sys_rm)), in: R.context())
        for starts in [true, false] {
            XCTAssertFalse(
                value.face(startsGroup: starts).spoken.actions.contains {
                    if case .author = $0.kind { true } else { false }
                })
        }
    }
}

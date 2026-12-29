import RustketCore
import XCTest

@testable import RustketKit

private typealias R = RowRecords

/// The menu of a message, the reactions and the link: the same as `MessageActionsTest` holds on Android, by its names.
@MainActor
final class MenuTests: WritingAppTestCase {
    private let words = Records.message("m", body: R.plain("words"))
    private let own = RowChoices(quote: true, copy: true, more: true)

    nonisolated static func users(_ name: String = "leo", key: String = ":x:", mine: Bool = false) -> ReactionUsers {
        let person = Reactor(username: name, name: name, avatarUrl: "")
        return ReactionUsers(
            key: key, emoji: name, imageUrl: nil, count: 3, mine: mine, users: [person, person], moreUsers: 1)
    }

    /// Open, with its rows drawn.
    private func drawn(_ rows: MessageRow...) async throws -> (model: RoomModel, room: FakeRoom) {
        let (model, room) = try await open(rows[0])
        model.draw(in: Records.setting())
        if rows.count > 1 { try room.publish(Records.timeline(rows, version: 50)) }
        try await waitUntil("drawn") { model.view.lines.filter(\.isMessage).count == rows.count }
        return (model, room)
    }

    private func told() async throws -> String {
        try await waitUntil("told") { app.messages.current != nil }
        return Texts.english.resolve(try said())
    }

    // The menu

    /// Every action that the core knows, in its order; what cannot be done yet is not there.
    func testTheMenuIsWhatTheFacadeListsInItsOrderWithCopyTextWhereTheDesktopHasIt() async {
        let all: [MessageAction] = [
            .react, .replyInThread, .quote, .reactions, .copyLink, .forward, .edit, .pin, .unpin, .star, .unstar,
            .markUnread, .startDiscussion, .follow, .unfollow, .delete, .report, .reportUser,
        ]
        let menu = MenuRules.menu(all, own: own)
        XCTAssertEqual(
            menu.groups,
            [
                [.quote, .reactions], [.copyText, .selectText, .copyLink],
                [.pin, .unpin, .star, .unstar, .markUnread], [.delete],
            ])
        XCTAssertEqual(menu.quick.map(\.emoji), QuickRules.emoji)
        XCTAssertEqual(menu.groups.last?.last, .delete)
        XCTAssertEqual(MenuEntry.allCases.filter(\.isDestructive), [.delete])
        XCTAssertEqual(
            menu.groups.joined().map { Texts.english.resolve($0.name) }.prefix(5),
            ["Quote", "Who reacted", "Copy text", "Select text…", "Copy link"])
        // Wherever the core lists it.
        XCTAssertEqual(MenuRules.menu([.delete, .pin], own: .none).groups, [[.pin], [.delete]])
        XCTAssertEqual(MenuRules.menu([.delete, .pin], own: .none).quick, [])
    }

    func testTheRowsOwnEntriesStandByThemselves() async {
        let copies: [MenuEntry] = [.copyText, .selectText]
        XCTAssertEqual(MenuRules.menu([], own: own).groups, [[.quote], copies])
        XCTAssertEqual(MenuRules.menu([.quote], own: own).groups, [[.quote], copies])
        // What is covered or cannot be written here is not quoted, whatever the core lists.
        XCTAssertEqual(
            MenuRules.menu([.quote, .copyLink], own: RowChoices(quote: false, copy: false, more: true)).groups,
            [[.copyLink]])
        XCTAssertTrue(MenuRules.menu([.forward], own: .none).isEmpty)
    }

    func testARowTheFacadeListsNothingForOffersOnlyWhatTheRowAlreadyOffers() async throws {
        let rows: [(MessageRow, Bool)] = [
            (R.row(), true), (R.row(.encrypted(reason: .noKey)), true), (R.row(ephemeral: true), false),
            (R.row(delivery: .sending), false), (R.row(delivery: Self.failure), false), (R.row(.removed), false),
            (R.row(.system(text: L10n.mobile_text(text: "x"))), false),
        ]
        for (index, (row, may)) in rows.enumerated() {
            XCTAssertEqual(MenuRules.mayAct(row), may, "row \(index)")
            let spoken = RowValue(row, in: R.context()).face(startsGroup: true).spoken
            XCTAssertEqual(spoken.actions.filter { $0.kind == .more }.map(\.name), may ? ["More"] : [], "row \(index)")
        }
        let hidden = RowValue(R.row(collapsed: .ignoredAuthor), in: R.context())
        XCTAssertFalse(hidden.face(startsGroup: true).spoken.actions.contains { $0.kind == .more })
        XCTAssertTrue(hidden.face(startsGroup: true, showsAnyway: true).spoken.actions.contains { $0.kind == .more })

        let (model, room) = try await drawn(failed("m"))
        let menu = model.menu(for: "m")
        XCTAssertTrue(menu.isWhole)
        XCTAssertEqual(menu.menu.groups, [[.copyText, .selectText]])
        XCTAssertFalse(room.calls.contains("actions m"))
    }

    func testTheMenuOpensAtOnceAndFillsWithTheAnswer() async throws {
        let (model, room) = try await drawn(words)
        let gate = Gate()
        room.onActions { _ in
            await gate.pass()
            return [.react, .quote, .pin, .delete]
        }
        let opening = model.menu(for: "m")
        XCTAssertEqual(opening.menu.groups, [[.quote], [.copyText, .selectText]])
        XCTAssertFalse(opening.isWhole)
        var got: [MessageMenu] = []
        opening.whole { got.append($0) }
        gate.open()
        try await waitUntil("filled") { opening.isWhole }
        XCTAssertEqual(opening.menu.groups, [[.quote], [.copyText, .selectText], [.pin], [.delete]])
        XCTAssertEqual(opening.menu.quick.count, 6)
        opening.whole { got.append($0) }
        XCTAssertEqual(got, [opening.menu, opening.menu])
    }

    /// The first answer comes last, and to nobody.
    func testALateAnswerFillsOnlyTheMenuItWasAskedFor() async throws {
        let (model, room) = try await drawn(words, Records.message("n", at: 1, body: R.plain("more")))
        let gates = ["m": Gate(), "n": Gate()]
        room.onActions { id in
            await gates[id]?.pass()
            return id == "m" ? [.pin] : [.star]
        }
        let first = model.menu(for: "m")
        let second = model.menu(for: "n")
        XCTAssertTrue(first.isWhole, "nothing comes for it any more")
        gates["n"]?.open()
        try await waitUntil("the second") { second.isWhole }
        gates["m"]?.open()
        try await quietWindow(0.05)
        XCTAssertEqual(first.menu.groups, [[.quote], [.copyText, .selectText]])
        XCTAssertEqual(second.menu.groups, [[.quote], [.copyText, .selectText], [.star]])
        // The same message twice.
        let again = [Gate(), Gate()]
        let count = Count()
        room.onActions { _ in
            let number = count.next()
            await again[number].pass()
            return number == 0 ? [.pin] : [.unpin]
        }
        let old = model.menu(for: "m")
        try await waitUntil("asked") { count.value == 1 }
        let new = model.menu(for: "m")
        try await waitUntil("asked again") { count.value == 2 }
        again[1].open()
        try await waitUntil("the newer") { new.isWhole }
        again[0].open()
        try await quietWindow(0.05)
        XCTAssertEqual(new.menu.groups.last, [.unpin])
        XCTAssertEqual(old.menu.groups.count, 2)
    }

    func testAMenuThatIsRefusedKeepsTheRowsOwnEntriesAndSaysNothing() async throws {
        let (model, room) = try await drawn(words)
        room.onActions { _ in throw FfiError.Refused(refusal: .messageGone) }
        let opening = model.menu(for: "m")
        try await waitUntil("answered") { opening.isWhole }
        XCTAssertEqual(opening.menu.groups, [[.quote], [.copyText, .selectText]])
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(log.lines, ["menu not filled: refused"])
    }

    func testTheMenuEndsWithItsRoom() async throws {
        let (model, room) = try await drawn(words)
        let gate = Gate()
        room.onActions { _ in
            await gate.pass()
            return [.pin]
        }
        let opening = model.menu(for: "m")
        leave()
        XCTAssertTrue(opening.isWhole)
        gate.open()
        try await quietWindow(0.05)
        XCTAssertEqual(opening.menu.groups.count, 2)
    }

    // Reactions

    private func reacted(_ stubs: ReactionStub..., version: UInt64 = 60) -> TimelineSnapshot {
        let row = Records.message("m", revision: version, body: R.plain("words"), reactions: stubs)
        return Records.timeline([row], version: version)
    }

    private func chips(_ model: RoomModel) -> RowReactions? {
        model.drawnFace("m")?.parts.lazy.compactMap { part -> RowReactions? in
            if case .reactions(let reactions) = part { return reactions } else { return nil }
        }.first
    }

    func testAChipSetsOrRemovesByItsKeyShowsBusyAndTakesNoSecondTap() async throws {
        let (model, room) = try await drawn(words)
        let gate = Gate()
        room.onChange { _ in await gate.pass() }
        try room.publish(
            reacted(
                R.reaction("👍", mine: true, key: ":+1:"), R.reaction(":parrot:", key: ":parrot:", imageUrl: "x")))
        try await waitUntil("drawn") { chips(model)?.chips.count == 2 }
        let all = try XCTUnwrap(chips(model))
        XCTAssertTrue(all.canReact)
        for chip in all.chips + all.chips { model.tap(chip, of: "m") }
        let state = model.state(of: "m")
        XCTAssertEqual(all.chips.map(state.isUnderWay), [true, true])
        try await waitUntil("asked") { ["unreact :+1: m", "react :parrot: m"].allSatisfy(room.calls.contains) }
        gate.open()
        try await waitUntil("done") { state.changes.isEmpty }
        XCTAssertEqual(room.calls.filter { $0.contains("react ") }.count, 2)
        XCTAssertEqual(all.chips.map(state.isUnderWay), [false, false])
        XCTAssertNil(model.who)
    }

    func testAChipShowsWhoWhereNobodyCanReact() async throws {
        let (model, room) = try await drawn(words)
        let row = Records.message("m", revision: 7, body: R.plain("words"), reactions: [R.reaction("👍")])
        let closed = Records.changed(
            Records.timeline([row], version: 60), header: Records.header(canReact: false))
        try room.publish(closed)
        let context = RowContext(
            Records.header(canReact: false), formats: R.formats(), texts: .english, me: nil, now: Records.noon)
        model.draw(in: Records.setting(context))
        try await waitUntil("drawn") { chips(model)?.canReact == false }
        model.tap(try XCTUnwrap(chips(model)?.chips.first), of: "m")
        XCTAssertEqual(model.who?.message, "m")
        XCTAssertEqual(model.state(of: "m").changes, [])
    }

    func testARefusedReactionSaysWhyAndLeavesTheChip() async throws {
        let (model, room) = try await drawn(words)
        room.onChange { _ in throw FfiError.Refused(refusal: .notAllowed) }
        try room.publish(reacted(R.reaction("👍", key: ":+1:")))
        try await waitUntil("drawn") { chips(model) != nil }
        let before = chips(model)
        model.tap(try XCTUnwrap(before?.chips.first), of: "m")
        let why = Texts.english.resolve(Sentences.text(FfiError.Refused(refusal: .notAllowed)))
        let told = try await told()
        XCTAssertEqual(told, "Add reaction: \(why)")
        XCTAssertEqual(chips(model), before)
    }

    func testTheQuickRowMarksWhatWasGivenAndItsTapRemovesIt() async throws {
        let stubs = [
            R.reaction("👍\u{FE0F}", mine: true, key: ":+1:"), R.reaction("😀", key: ":grinning:"),
            R.reaction("👏", mine: true, key: ":clap:", imageUrl: "of the server"),
        ]
        let quick = QuickRules.row(stubs)
        XCTAssertEqual(quick.map(\.emoji), ["👏", "👍", "😍", "😀", "🤔", "😃"])
        XCTAssertEqual(quick.map(\.isGiven), [false, true, false, false, false, false])
        XCTAssertEqual(quick[1].change, .react(key: ":+1:", emoji: "👍", on: false))
        XCTAssertEqual(quick[3].change, .react(key: "😀", emoji: "😀", on: true))
        XCTAssertEqual(QuickRules.bare("❤️"), "❤")

        let (model, room) = try await drawn(words)
        try room.publish(reacted(stubs[0]))
        try await waitUntil("drawn") { chips(model) != nil }
        room.onActions { _ in [.react] }
        let opening = model.menu(for: "m")
        try await waitUntil("filled") { opening.isWhole }
        XCTAssertEqual(opening.menu.quick.filter(\.isGiven).map(\.emoji), ["👍"])
        model.pick("👍", for: "m")
        model.pick("🎉", for: "m")
        try await waitUntil("asked") { ["unreact :+1: m", "react 🎉 m"].allSatisfy(room.calls.contains) }
    }

    /// The repository, where the tests run from its sources.
    private static func file(_ path: String) throws -> String {
        // <repo>/mobile/ios/RustketKitTests/Changes/MenuTests.swift
        var root = URL(fileURLWithPath: #filePath)
        for _ in 0..<5 { root.deleteLastPathComponent() }
        let file = root.appendingPathComponent(path)
        guard FileManager.default.fileExists(atPath: file.path) else { throw XCTSkip("not beside its sources") }
        return try String(contentsOf: file, encoding: .utf8)
    }

    func testThePickersEmojiAreKnownToTheServersTable() async throws {
        let table = try Self.file("crates/rustket-core/data/emoji.tsv")
        var known: Set<String> = []
        for line in table.split(separator: "\n") {
            let fields = line.split(separator: "\t").map(String.init)
            if fields.count > 2, fields[0] == "E" { known.insert(QuickRules.bare(fields[2])) }
        }
        let ours = PickerRules.groups.flatMap(\.emoji) + QuickRules.emoji
        XCTAssertEqual(ours.filter { !known.contains(QuickRules.bare($0)) }, [])
    }

    /// Until `mobile/rules/message-actions.json` holds both.
    func testThePickerAndTheQuickRowAreThoseOfAndroid() async throws {
        let source = try Self.file("mobile/android/app/src/main/kotlin/io/github/sokolcloud/rustket/app/Actions.kt")
        func quoted(_ text: Substring) -> [String] { text.matches(of: #/"([^"]*)"/#).map { String($0.output.1) } }
        let quick = try XCTUnwrap(source.firstMatch(of: #/val DEFAULT = listOf\(([^)]*)\)/#)?.output.1)
        XCTAssertEqual(quoted(quick), QuickRules.emoji)
        let start = try XCTUnwrap(source.range(of: "val GROUPS")).upperBound
        let end = try XCTUnwrap(source.range(of: "\n}", range: start..<source.endIndex)).lowerBound
        let ours = PickerRules.groups.flatMap { [$0.title.key] + $0.emoji }
        XCTAssertEqual(quoted(source[start..<end]), ours)
        XCTAssertEqual(PickerRules.groups.count, 7)
    }

    // Who reacted

    func testWhoReactedIsTheFacadesCopyInItsOrder() async throws {
        let (model, room) = try await drawn(words)
        let gate = Gate()
        room.onWho { _ in
            await gate.pass()
            return WhoReacted(
                reactions: [Self.users("b", key: ":b:", mine: true), Self.users("a", key: ":a:")], moreReactions: 2)
        }
        model.showWho("m")
        let who = try XCTUnwrap(model.who)
        XCTAssertEqual(who.phase, .loading)
        gate.open()
        try await waitUntil("there") { who.phase != .loading }
        guard case .ready(let groups, let more) = who.phase else { return XCTFail("not there") }
        XCTAssertEqual(groups.map(\.chip.emoji), ["b", "a"])
        XCTAssertEqual(groups.map(\.chip.isMine), [true, false])
        XCTAssertEqual(groups[0].chip.change, .react(key: ":b:", emoji: "b", on: false))
        XCTAssertEqual(groups.map(\.count), [3, 3])
        // One that the server lists twice is there twice.
        XCTAssertEqual(groups[0].people.map(\.name), ["b", "b"])
        XCTAssertEqual([groups[0].morePeople, more], [1, 2])
        model.closeWho()
        XCTAssertNil(model.who)
    }

    /// The timeline that shows the change comes before its answer.
    func testWhoReactedIsAskedAnewAfterAChangeWithoutARing() async throws {
        let (model, room) = try await drawn(words)
        room.onWho { _ in WhoReacted(reactions: [Self.users("a")], moreReactions: 0) }
        model.showWho("m")
        let who = try XCTUnwrap(model.who)
        try await waitUntil("there") { who.phase != .loading }
        let old = who.phase
        let gate = Gate()
        room.onWho { _ in
            await gate.pass()
            return WhoReacted(reactions: [Self.users("b")], moreReactions: 0)
        }
        try room.publish(reacted(R.reaction("👍")))
        try await waitUntil("asked anew") { room.count("who m") == 2 }
        XCTAssertEqual(who.phase, old)
        gate.open()
        try await waitUntil("the new ones") { who.phase != old }
        // The same row again, and an answer that is refused: what is there stays.
        try room.publish(reacted(R.reaction("👍"), version: 60))
        room.onWho { _ in throw FfiError.Timeout }
        let new = who.phase
        try room.publish(reacted(R.reaction("👍"), version: 61))
        try await waitUntil("refused") { log.lines == ["reactions not known: timeout"] }
        XCTAssertEqual(room.count("who m"), 3)
        XCTAssertEqual(who.phase, new)
        // Its message is deleted.
        try room.publish(Records.timeline([Records.message("m", revision: 99, body: .removed)], version: 62))
        try await waitUntil("closed") { model.who == nil }
    }

    func testWhoReactedCanBeAskedAgainAfterAFailure() async throws {
        let (model, room) = try await drawn(words)
        room.onWho { _ in throw FfiError.Refused(refusal: .messageGone) }
        model.showWho("m")
        let who = try XCTUnwrap(model.who)
        try await waitUntil("refused") { who.phase == .failed(L10n.mobile_refusal_message_gone) }
        room.onWho { _ in WhoReacted(reactions: [], moreReactions: 0) }
        who.retry()
        XCTAssertEqual(who.phase, .loading)
        try await waitUntil("there") { who.phase == .ready([], more: 0) }
        who.retry()
        XCTAssertEqual(room.count("who m"), 2)
    }

    /// An answer that comes after the room was left changes nothing, and holds neither the room nor the model.
    func testNothingOfTheMenuLivesAfterTheRoom() async throws {
        let gate = Gate()
        weak var who: ReactedModel?
        weak var opening: MenuOpening?
        weak var calls: FakeRoom?
        do {
            let tracker = CallTracker()
            let observer = RoomFeed()
            let account = FakeAccount("x")
            let model = RoomModel(
                rid: "general", account: account, tracker: tracker, onGone: {}, log: { _ in })
            try await waitUntil("open") { model.phase == .open }
            let room = try XCTUnwrap(account.opened.last)
            room.onWho { _ in
                await gate.pass()
                return WhoReacted(reactions: [], moreReactions: 0)
            }
            room.onActions { _ in
                await gate.pass()
                return [.pin]
            }
            try room.publish(Records.timeline([words]))
            model.draw(in: Records.setting())
            try await waitUntil("drawn") { model.view.lines.contains(where: \.isMessage) }
            model.showWho("m")
            (who, opening, calls) = (model.who, model.menu(for: "m"), room)
            room.onLink { _ in
                await gate.pass()
                return ""
            }
            model.copyLink("m") { _ in }
            try await waitUntil("asked") { ["who m", "actions m", "link m"].allSatisfy(room.calls.contains) }
            XCTAssertEqual(tracker.running, 3)
            model.close()
            observer.close()
        }
        XCTAssertNil(who)
        XCTAssertNil(opening)
        gate.open()
        try await waitUntil("let go") { calls == nil }
    }

    // The link

    func testTheLinkIsTheFacadesAndARefusalSaysWhy() async throws {
        let (model, room) = try await drawn(words)
        room.onLink { _ in "https://a.example/channel/general?msg=m" }
        var put: [String] = []
        model.copyLink("m") { put.append($0) }
        let copied = try await told()
        XCTAssertEqual(copied, "Link copied")
        XCTAssertEqual(put, ["https://a.example/channel/general?msg=m"])
        room.onLink { _ in throw FfiError.Refused(refusal: .notAllowed) }
        model.copyLink("m") { put.append($0) }
        let why = Texts.english.resolve(Sentences.text(FfiError.Refused(refusal: .notAllowed)))
        let refused = try await told()
        XCTAssertEqual(refused, "Copy link: \(why)")
        room.onLink { _ in throw NoFfiError() }
        model.copyLink("m") { put.append($0) }
        let failed = try await told()
        XCTAssertEqual(failed, "Copy link failed")
        XCTAssertEqual(put.count, 1)
        XCTAssertEqual(log.lines, ["link not made: refused", "link not made: NoFfiError"])
    }

    func testALinkThatComesAfterTheRoomWasLeftGoesNowhere() async throws {
        let (model, room) = try await drawn(words)
        let gate = Gate()
        room.onLink { _ in
            await gate.pass()
            return "x"
        }
        var put = 0
        model.copyLink("m") { _ in put += 1 }
        try await waitUntil("asked") { room.calls.contains("link m") }
        leave()
        gate.open()
        try await quietWindow(0.05)
        XCTAssertEqual(put, 0)
        XCTAssertNil(app.messages.current)
    }
}

private final class Count: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    var value: Int { lock.withLock { count } }

    /// From 0.
    func next() -> Int {
        lock.withLock {
            count += 1
            return count - 1
        }
    }
}

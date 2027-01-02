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
        XCTAssertEqual(
            MenuRules.menu(all, own: own, line: .field).groups[2],
            [.edit, .pin, .unpin, .star, .unstar, .markUnread, .follow, .unfollow])
        for line in [ComposerLine.unknown, .question(.roomOff), .closed(L10n.mobile_room_no_encrypted_writing)] {
            XCTAssertFalse(MenuRules.menu(all, own: own, line: line).groups.joined().contains(.edit))
        }
        // The rest is there whatever the line is.
        let menu = MenuRules.menu(all, own: own)
        XCTAssertEqual(
            menu.groups,
            [
                [.replyThread, .quote, .reactions], [.copyText, .selectText, .copyLink],
                [.pin, .unpin, .star, .unstar, .markUnread, .follow, .unfollow], [.delete, .report, .reportUser],
            ])
        XCTAssertEqual(menu.quick.map(\.emoji), QuickRules.emoji)
        XCTAssertEqual(MenuEntry.allCases.filter(\.isDestructive), [.delete])
        XCTAssertEqual(
            menu.groups.joined().map { Texts.english.resolve($0.name) }.prefix(6),
            ["Reply in thread", "Quote", "Who reacted", "Copy text", "Select text…", "Copy link"])
        // A thread has none of its own, and its first message is quoted there.
        XCTAssertEqual(MenuRules.menu(all, own: own, isInThread: true).groups.first, [.quote, .reactions])
        XCTAssertEqual(
            MenuRules.menu([.replyInThread], own: own, isInThread: true).groups.first, [.quote])
        // Where the core lists it.
        XCTAssertEqual(MenuRules.menu([.delete, .pin], own: .none).groups, [[.delete], [.pin]])
        XCTAssertEqual(MenuRules.menu([.delete, .pin], own: .none).quick, [])
    }

    /// Behind the way to the thread, whose place is the first.
    func testAQuoteThatTheCoreDoesNotListStandsBehindTheReplyInAThread() async {
        XCTAssertEqual(
            MenuRules.menu([.replyInThread, .reactions], own: own).groups.first, [.replyThread, .quote, .reactions])
        XCTAssertEqual(MenuRules.menu([.reactions], own: own).groups.first, [.quote, .reactions])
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
        let menu = model.openMenu("m")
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
        let opening = model.openMenu("m")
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
        let first = model.openMenu("m")
        let second = model.openMenu("n")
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
        let old = model.openMenu("m")
        try await waitUntil("asked") { count.value == 1 }
        let new = model.openMenu("m")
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
        let opening = model.openMenu("m")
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
        let opening = model.openMenu("m")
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
        for chip in all.chips + all.chips {
            model.tap(chip, of: "m")
            clock.advance(by: RoomModel.doubleTap)
        }
        let state = model.state(of: "m")
        XCTAssertEqual(all.chips.map(state.isUnderWay), [true, true])
        try await waitUntil("asked") { ["unreact :+1: m", "react :parrot: m"].allSatisfy(room.calls.contains) }
        gate.open()
        try await waitUntil("done") { state.changes.isEmpty }
        XCTAssertEqual(room.calls.filter { $0.contains("react ") }.count, 2)
        XCTAssertEqual(all.chips.map(state.isUnderWay), [false, false])
        XCTAssertNil(model.who)
    }

    /// The server is quick: the change is done, and its row is another one, before the second tap.
    func testForAMomentAfterATapNoReactionTakesAnother() async throws {
        let (model, room) = try await drawn(words)
        let stubs = [R.reaction("👍", key: ":+1:"), R.reaction("🎉", key: ":tada:")]
        let rows = ["m", "n"].map { Records.message($0, revision: 7, body: R.plain("words"), reactions: stubs) }
        try room.publish(Records.timeline(rows, more: true, version: 60, from: 1000))
        try await waitUntil("drawn") { model.view.lines.filter(\.isMessage).count == 2 && chips(model) != nil }
        room.onWho { _ in WhoReacted(reactions: [Self.users("a", key: ":a:")], moreReactions: 0) }
        func asked() -> [String] { room.calls.filter { $0.contains("react ") } }
        func done() async throws {
            try await waitUntil("done") {
                ["m", "n"].allSatisfy { model.state(of: $0).changes.isEmpty }
            }
        }
        let all = try XCTUnwrap(chips(model)).chips
        // What asks nothing holds back nothing.
        model.tap(all[0], of: "nosuch")
        XCTAssertNotNil(app.messages.current)
        if let message = app.messages.current { app.messages.close(message.id) }
        model.tap(all[0], of: "m")
        try await done()
        XCTAssertEqual(asked(), ["react :+1: m"])
        clock.advance(by: RoomModel.doubleTap - .milliseconds(1))
        for (chip, id) in [(all[0], "m"), (all[1], "m"), (all[0], "n")] { model.tap(chip, of: id) }
        model.showWho("m")
        let who = try XCTUnwrap(model.who)
        try await waitUntil("who") { who.phase != .loading }
        guard case .ready(let groups, _) = who.phase else { return XCTFail("not there") }
        model.tap(groups[0].chip, of: "m")
        try await done()
        try await quietWindow(0.05)
        XCTAssertEqual(asked(), ["react :+1: m"])
        XCTAssertNil(app.messages.current)
        // A choice in the menu or among all emoji is no tap on a chip.
        for one in model.picks(["😀"], for: "m") { model.react(one, to: "m") }
        try await done()
        XCTAssertEqual(asked(), ["react :+1: m", "react 😀 m"])
        clock.advance(by: .milliseconds(1))
        model.tap(all[1], of: "n")
        try await done()
        XCTAssertEqual(asked().last, "react :tada: n")
        clock.advance(by: .milliseconds(499))
        model.tap(groups[0].chip, of: "m")
        XCTAssertEqual(model.state(of: "m").changes, [])
        clock.advance(by: .milliseconds(1))
        model.tap(groups[0].chip, of: "m")
        try await done()
        XCTAssertEqual(asked().count, 4)
    }

    /// ":+1:" and ":thumbsup:" are two reactions with one picture.
    func testTwoReactionsWithOneEmojiAreTwo() async throws {
        let (model, room) = try await drawn(words)
        try room.publish(reacted(R.reaction("👍", key: ":+1:"), R.reaction("👍", key: ":thumbsup:")))
        try await waitUntil("drawn") { chips(model) != nil }
        let all = try XCTUnwrap(chips(model)).chips
        XCTAssertEqual(Set(all.map(\.id)).count, 2)
        XCTAssertEqual(all.map(\.emoji), ["👍", "👍"])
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

    /// Its head shows the picture of the chip.
    func testAnOwnEmojiHasItsPictureAmongWhoReacted() async throws {
        for (url, address) in [("/e/tea", "/e/tea"), ("", nil), (nil, nil)] as [(String?, String?)] {
            let users = ReactionUsers(
                key: ":tea:", emoji: ":tea:", imageUrl: url, count: 1, mine: false, users: [], moreUsers: 1)
            let chip = ReactedGroup(users).chip
            XCTAssertEqual(chip.picture?.address, address)
            XCTAssertEqual(chip.emoji, ":tea:")
        }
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
        let opening = model.openMenu("m")
        try await waitUntil("filled") { opening.isWhole }
        XCTAssertEqual(opening.menu.quick.filter(\.isGiven).map(\.emoji), ["👍"])
        for one in model.picks(["👍", "🎉"], for: "m") { model.react(one, to: "m") }
        try await waitUntil("asked") { ["unreact :+1: m", "react 🎉 m"].allSatisfy(room.calls.contains) }
    }

    /// The same is given on another device while the menu stands there.
    func testATapDoesWhatItsMarkShowed() async throws {
        let (model, room) = try await drawn(words)
        room.onActions { _ in [.react] }
        let opening = model.openMenu("m")
        try await waitUntil("filled") { opening.isWhole }
        let shown = opening.menu.quick[1]
        XCTAssertFalse(shown.isGiven)
        try room.publish(reacted(R.reaction("👍", mine: true, key: ":+1:")))
        try await waitUntil("drawn") { chips(model) != nil }
        model.react(shown, to: "m")
        try await waitUntil("asked") { room.calls.contains { $0.contains("react ") } }
        XCTAssertEqual(room.calls.filter { $0.contains("react ") }, ["react 👍 m"])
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
        model.closeOver()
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

    /// The answer to the older question comes last, a list or a refusal.
    func testAnOlderAnswerOfWhoReactedChangesNothing() async throws {
        let (model, room) = try await drawn(words)
        for refuses in [false, true] {
            let gates = [Gate(), Gate()]
            let count = Count()
            room.onWho { _ in
                let number = count.next()
                await gates[number].pass()
                // The newer one too, or a refusal would find a list that it leaves.
                if refuses { throw number == 0 ? FfiError.Timeout : FfiError.Refused(refusal: .notAllowed) }
                return WhoReacted(reactions: [Self.users("\(number)")], moreReactions: 0)
            }
            model.showWho("m")
            let who = try XCTUnwrap(model.who)
            try await waitUntil("asked") { count.value == 1 }
            try room.publish(reacted(R.reaction("👍"), version: refuses ? 71 : 70))
            try await waitUntil("asked anew") { count.value == 2 }
            gates[1].open()
            try await waitUntil("the newer") { who.phase != .loading }
            let newer = who.phase
            gates[0].open()
            try await quietWindow(0.05)
            XCTAssertEqual(who.phase, newer, "refuses: \(refuses)")
        }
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

    /// The timeline has begun anew without the message meanwhile. The core says that it is gone.
    func testWhoReactedOfAMessageThatIsNotLoadedDoesNotCallItGone() async throws {
        let (model, room) = try await drawn(words)
        room.onWho { _ in throw FfiError.NotConnected }
        model.showWho("m", atMs: 1000)
        let who = try XCTUnwrap(model.who)
        try await waitUntil("refused") { who.phase != .loading }
        room.onWho { _ in throw FfiError.Refused(refusal: .messageGone) }
        try room.publish(
            Records.timeline([Records.message("z", at: 9000)], epoch: 2, more: true, version: 60, from: 9000))
        try await waitUntil("begun anew") { model.newest?.epoch == 2 }
        XCTAssertTrue(model.who === who)
        who.retry()
        try await waitUntil("refused again") { who.phase != .loading }
        guard case .failed(let why) = who.phase else { return XCTFail("not refused") }
        XCTAssertEqual(Texts.english.resolve(why), "Who reacted failed")
        model.closeOver()
        // Nor is it opened for such a one.
        model.showWho("m", atMs: 1000)
        XCTAssertNil(model.over)
        let said = try await told()
        XCTAssertEqual(said, "Who reacted failed")
    }

    // What is told by ear of what comes late

    func testThatWhoReactedHasComeIsToldOnce() async throws {
        let (model, room) = try await drawn(words)
        func open(_ seen: Bool = true) throws -> (ReactedModel, Heard) {
            let heard = Heard()
            model.showWho("m")
            let who = try XCTUnwrap(model.who)
            if seen { who.seen(heard.tell) }
            return (who, heard)
        }
        for (users, words) in [
            ([Self.users("a", mine: true), Self.users("b")], "a: 3, including you"), ([], "No reactions"),
        ] {
            let gate = Gate()
            room.onWho { _ in
                await gate.pass()
                return WhoReacted(reactions: users, moreReactions: 0)
            }
            let (who, heard) = try open()
            // UIKit tells more than once that a page is there.
            who.seen(heard.tell)
            XCTAssertEqual(heard.words, [])
            gate.open()
            try await waitUntil("there") { who.phase != .loading }
            XCTAssertEqual(heard.words, [words])
            // Another answer is no news.
            room.onWho { _ in WhoReacted(reactions: [Self.users("c")], moreReactions: 0) }
            let old = who.phase
            who.take(revision: 1234)
            try await waitUntil("the new ones") { who.phase != old }
            XCTAssertEqual(heard.words, [words])
        }
        // One that is there before the sheet is read with it.
        let (who, heard) = try open(false)
        try await waitUntil("there") { who.phase != .loading }
        who.seen(heard.tell)
        XCTAssertEqual(heard.words, [])
    }

    func testAFailureOfWhoReactedIsToldOnceAndNeverOfOneThatIsClosed() async throws {
        let (model, room) = try await drawn(words)
        room.onWho { _ in throw FfiError.Refused(refusal: .notAllowed) }
        let why = Texts.english.resolve(Sentences.text(FfiError.Refused(refusal: .notAllowed)))
        let heard = Heard()
        model.showWho("m")
        let who = try XCTUnwrap(model.who)
        try await waitUntil("refused") { who.phase != .loading }
        for _ in 0..<2 { who.seen(heard.tell) }
        XCTAssertEqual(heard.words, [why], "it was ahead of the sheet")
        who.retry()
        try await waitUntil("refused again") { who.phase != .loading }
        XCTAssertEqual(heard.words, [why, why])
        for refuses in [false, true] {
            let gate = Gate()
            room.onWho { _ in
                await gate.pass()
                if refuses { throw FfiError.Timeout }
                return WhoReacted(reactions: [Self.users("a")], moreReactions: 0)
            }
            model.showWho("m")
            let closed = Heard()
            try XCTUnwrap(model.who).seen(closed.tell)
            model.closeOver()
            gate.open()
            try await quietWindow(0.05)
            XCTAssertEqual(closed.words, [])
        }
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
                chat: Chat(rid: "general"), account: account, tracker: tracker, onGone: {}, log: { _ in })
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
            (who, opening, calls) = (model.who, model.openMenu("m"), room)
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
        // The core calls also that gone which is only not loaded.
        room.onLink { _ in throw FfiError.Refused(refusal: .messageGone) }
        model.copyLink("m") { put.append($0) }
        let gone = try await told()
        XCTAssertEqual(gone, "Copy link: \(Texts.english.resolve(L10n.mobile_refusal_message_gone))")
        room.set(Records.timeline([Records.message("z", at: 1000)], epoch: 2, more: true, version: 60, from: 1000))
        model.copyLink("m") { put.append($0) }
        let notLoaded = try await told()
        XCTAssertEqual(notLoaded, "Copy link failed")
        room.onLink { _ in throw NoFfiError() }
        model.copyLink("m") { put.append($0) }
        let failed = try await told()
        XCTAssertEqual(failed, "Copy link failed")
        XCTAssertEqual(put.count, 1)
        let refusals = Array(repeating: "link not made: refused", count: 3)
        XCTAssertEqual(log.lines, refusals + ["link not made: NoFfiError"])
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

    /// Wherever the person is, but not once they have signed out.
    func testThatThereIsNoLinkIsToldAfterTheRoomWasLeft() async throws {
        for signsOut in [false, true] {
            let (model, room) = try await drawn(words)
            let gate = Gate()
            room.onLink { _ in
                await gate.pass()
                throw FfiError.Timeout
            }
            model.copyLink("m") { _ in XCTFail("a link") }
            try await waitUntil("asked") { room.calls.contains("link m") }
            leave()
            if signsOut { await app.account("a")?.signOut() }
            gate.open()
            if signsOut {
                try await waitUntil("refused") { log.lines.count == 2 }
                XCTAssertNil(app.messages.current)
            } else {
                let said = try await told()
                let why = Texts.english.resolve(Sentences.inRoom(FfiError.Timeout))
                XCTAssertEqual(said, "Lounge (Server a): Copy link: \(why)")
            }
        }
    }
}

/// What is told by ear.
@MainActor
private final class Heard {
    private(set) var words: [String] = []
    func tell(_ text: LocalizedText) { words.append(Texts.english.resolve(text)) }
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

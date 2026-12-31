import RustketCore
import XCTest

@testable import RustketKit

private typealias P = PeopleRecords

/// What is done to a person from their card: once for each tap, and told wherever the person is then.
@MainActor
final class MemberActionsTests: PeopleTestCase {
    func testEachOfferedActionIsShownAndNoOther() async throws {
        let card = try await shown(P.card(member: P.everything, blocking: .block))
        let offered: [MemberAction] = [.setOwner, .removeModerator, .setLeader, .mute, .remove, .ignore, .block]
        XCTAssertEqual(card.offers.map(\.action), offered)
        card.choose(.unmute)
        card.choose(.removeOwner)
        XCTAssertNil(card.underWay)
        XCTAssertNil(card.question)
        XCTAssertEqual(asked.deeds, [])
        XCTAssertEqual(room.people.deeds, [])
    }

    func testOnlyMakingAnOwnerMutingRemovingAndBlockingAskFirst() async throws {
        let all = P.member(
            owner: .set, moderator: .set, leader: .set, mute: .either, remove: true, ignore: .ignore)
        for action: MemberAction in [
            .setOwner, .setModerator, .setLeader, .mute, .unmute, .remove, .ignore, .block,
        ] {
            let card = try await shown(P.card(member: all, blocking: .block, ignores: true))
            let before = room.people.deeds.count + asked.deeds.count
            card.choose(action)
            guard [.setOwner, .mute, .remove, .block].contains(action) else {
                XCTAssertNil(card.question)
                XCTAssertTrue(card.underWay == action)
                try await waitUntil("done") { card.takesTap }
                continue
            }
            let question = try XCTUnwrap(card.question)
            let words = Texts.english.resolve(question.text)
            XCTAssertTrue(words.contains("Bob"))
            XCTAssertEqual(words.contains("Lounge"), action != .block)
            card.answer(question.number, yes: false)
            XCTAssertNil(card.question)
            // Its button, tapped as the question went.
            card.answer(question.number, yes: true)
            XCTAssertNil(card.underWay)
            XCTAssertEqual(room.people.deeds.count + asked.deeds.count, before)
        }
        XCTAssertNil(app.messages.current)
    }

    func testOneActionAtATimeAndEachTapIsSentOnce() async throws {
        let gate = Gate()
        room.people.onMember { _ in await gate.pass() }
        let card = try await shown(P.card(member: P.everything, canReport: true))
        card.choose(.removeModerator)
        card.choose(.removeModerator)
        card.choose(.setLeader)
        card.choose(.mute)
        app.report(from: card)
        XCTAssertNil(card.question)
        XCTAssertNil(people.report)
        try await waitUntil("asked") { room.people.deeds.count == 1 }
        let reading = Gate()
        asked.onCard { _ in
            await reading.pass()
            return P.card()
        }
        gate.open()
        try await waitUntil("read again") { asked.cards == 2 }
        // Its end is known, and what can be done now is not yet.
        XCTAssertNil(card.underWay)
        XCTAssertNotNil(card.person)
        card.choose(.removeModerator)
        XCTAssertNil(card.underWay)
        reading.open()
        try await waitUntil("anew") { !card.isReading }
        XCTAssertTrue(card.offers.isEmpty)
        XCTAssertEqual(room.people.deeds, [.member("u-bob", "bob", .removeModerator)])
    }

    func testEachEndIsSaidInTheCardWhichIsReadAgain() async throws {
        let card = try await shown(P.card(member: P.everything))
        var heard: [TextLabel] = []
        card.seen { heard += $0 }
        card.choose(.ignore)
        try await waitUntil("done") { card.takesTap }
        XCTAssertEqual(card.said?.text, L10n.room_panel_done_ignored(user: "Bob"))
        XCTAssertEqual(card.said?.isError, false)
        XCTAssertTrue(heard.last == .localized(text: L10n.room_panel_done_ignored(user: "Bob")))
        XCTAssertEqual(asked.cards, 2)
        room.people.onMember { _ in throw FfiError.Timeout }
        card.choose(.setLeader)
        XCTAssertNil(card.said, "of the one before")
        try await waitUntil("not known") { card.takesTap && card.said != nil }
        XCTAssertEqual(card.said?.text, L10n.mobile_member_may_have_happened)
        XCTAssertEqual(card.said?.isError, true)
        XCTAssertEqual(asked.cards, 3)
        room.people.onMember { _ in throw FfiError.NotConnected }
        card.choose(.setLeader)
        try await waitUntil("not connected") { card.takesTap && card.said != nil }
        XCTAssertEqual(card.said?.text, L10n.mobile_admin_not_connected)
        XCTAssertEqual(asked.cards, 3, "nothing has changed")
        XCTAssertEqual(room.people.deeds.count, 3)
        XCTAssertNil(app.messages.current)
        failures = 2
    }

    func testAMemberRemovedOrARoomGoneLosesTheActions() async throws {
        for error: FfiError? in [nil, .Refused(refusal: .notInRoom), .UnknownRoom] {
            room.people.onMember { _ in if let error { throw error } }
            let card = try await shown(P.card(member: P.everything, blocking: .block))
            try confirm(.remove, card)
            try await waitUntil("ended") { card.takesTap }
            XCTAssertEqual(card.offers.map(\.action), [.block], "blocking goes by the account")
        }
        failures = 2
    }

    func testACardWhoseSecondReadingFailsShowsTheFailure() async throws {
        let card = try await shown(P.card(member: P.everything))
        asked.onCard { _ in throw FfiError.NotConnected }
        card.choose(.ignore)
        try await waitUntil("failed") { card.failure != nil }
        XCTAssertNil(card.person)
        XCTAssertTrue(card.offers.isEmpty)
        XCTAssertEqual(card.said?.text, L10n.room_panel_done_ignored(user: "Bob"))
        failures = 1
    }

    /// `asked`: the question before somebody is muted.
    private func assertNamed(_ asked: LocalizedText, remove: LocalizedText) async throws {
        let card = try await shown(P.card(member: P.everything))
        XCTAssertEqual(card.offers.first { $0.action == .remove }?.label, remove)
        card.choose(.mute)
        XCTAssertEqual(card.question?.text, asked)
    }

    func testTheCardGoesByTheRoomsKindAndName() async throws {
        try await assertNamed(
            L10n.room_panel_confirm_mute(room: "Lounge", user: "Bob"), remove: L10n.room_panel_remove_from_room)
        try room.publish(
            Records.timeline([Records.message("m", at: 1000)], name: " ", version: 90, kind: .team(private: true)))
        try await waitUntil("a team without a name") { model.newest?.version == 90 }
        try await assertNamed(
            L10n.room_panel_confirm_mute(room: L10n.mobile_member_this_room, user: "Bob"),
            remove: L10n.room_panel_remove_from_team)
    }

    // The card has gone

    /// `end`: what is told; nil: nothing.
    private func close(
        _ action: MemberAction, _ error: FfiError?, by way: @MainActor () -> Void
    ) async throws {
        let gate = Gate()
        room.people.onMember { _ in
            await gate.pass()
            if let error { throw error }
        }
        let card = try await shown(P.card(member: P.everything))
        let cards = asked.cards
        card.choose(action)
        way()
        XCTAssertNil(people.over)
        gate.open()
        try await waitUntil("answered") { people.calls.count == 0 }
        try await settled()
        XCTAssertEqual(asked.cards, cards, "nobody sees the card")
        XCTAssertNil(card.said)
    }

    func testClosingTheCardDoesNotStopTheCallAndOnlyAFailureIsTold() async throws {
        let ways = [("its button", { self.people.dismiss(self.card?.number ?? 0) })] + leaves
        for (index, (what, way)) in ways.enumerated() {
            let handle = try XCTUnwrap(room)
            try await close(.ignore, nil, by: way)
            XCTAssertNil(app.messages.current, what)
            if index > 0 { try await back() }
            let second = try XCTUnwrap(room)
            try await close(.ignore, .NotConnected, by: way)
            failures += 1
            let sentence = try await told(what)
            assert(sentence, is: L10n.mobile_admin_not_connected, onTop: index == 0, what)
            let deeds = handle === second ? handle.people.deeds : handle.people.deeds + second.people.deeds
            XCTAssertEqual(deeds.count, 2, what)
            try await back()
        }
    }

    func testTheBackgroundEndsNoAction() async throws {
        let gate = Gate()
        room.people.onMember { _ in await gate.pass() }
        let card = try await shown(P.card(member: P.everything))
        card.choose(.ignore)
        await app.scene(.background)?.value
        gate.open()
        try await waitUntil("done") { card.said != nil }
        app.scene(.active)
        XCTAssertEqual(room.people.deeds.count, 1)
    }

    /// A sign-out that is refused tells what has ended meanwhile, one that is done tells nobody.
    func testASignOutWhileAnActionRuns() async throws {
        for isRefused in [true, false] {
            let (gate, leaving) = (Gate(), Gate())
            room.people.onMember { _ in
                await gate.pass()
                throw FfiError.NotConnected
            }
            let card = try await shown(P.card(member: P.everything))
            card.choose(.ignore)
            a.onLogout { [a = a!] in
                await leaving.pass()
                if isRefused { throw FfiError.NotConnected }
                a.set(Records.state(9, phase: .signedOut(reason: nil)))
            }
            let task = Task { await app.accounts[0].signOut() }
            try await waitUntil("asked") { people.over == nil }
            app.openCard(ofAuthor: "u-bob", in: model)
            XCTAssertNil(people.over, "nothing is opened while it is asked for")
            gate.open()
            try await waitUntil("ended") { people.calls.count == 0 }
            try await settled()
            XCTAssertNil(app.messages.current)
            leaving.open()
            _ = await task.value
            try await settled()
            if isRefused {
                let message = try XCTUnwrap(app.messages.current)
                XCTAssertEqual(message.text, L10n.mobile_admin_not_connected)
                app.messages.close(message.id)
                // Then why the sign-out was not confirmed.
                try await waitUntil("the second one") { app.messages.current != nil }
                app.messages.current.map { app.messages.close($0.id) }
            } else {
                XCTAssertNil(app.messages.current)
            }
        }
        failures = log.lines.count
    }

    // Blocking

    func testABlockInTheDirectMessageGoesByItsRoom() async throws {
        let card = try await shown(P.card(direct: "general", block: .block))
        asked.shows(P.card(direct: "general", block: .unblock))
        try confirm(.block, card)
        try await waitUntil("done") { card.takesTap }
        XCTAssertEqual(room.people.deeds, [.member("u-bob", "bob", .block)])
        XCTAssertEqual(asked.deeds, [])
        XCTAssertEqual(card.said?.text, L10n.moderation_done_blocked(user: "Bob"))
        XCTAssertEqual(card.offers.map(\.action), [.unblock])
        card.choose(.unblock)
        try await waitUntil("undone") { room.people.deeds.count == 2 && card.takesTap }
    }

    func testABlockFromARoomIsSentOnceAndSaysWhatItDid() async throws {
        for (ignore, isTold): (BlockIgnore, Bool) in [(.ignored, false), (.refused, true), (.notAsked, false)] {
            let gate = Gate()
            asked.onBlock { _ in
                await gate.pass()
                return BlockOutcome(ignore: ignore, failed: nil)
            }
            let end = MemberRules.end(ofBlock: .block, "Bob", BlockOutcome(ignore: ignore, failed: nil))
            for isOpen in [true, false] {
                let before = asked.deeds.count
                let card = try await shown(P.card(blocking: .block, ignores: true))
                try confirm(.block, card)
                card.choose(.block)
                if !isOpen { people.dismiss(card.number) }
                gate.open()
                try await waitUntil("answered") { people.calls.count == 0 }
                try await settled()
                XCTAssertEqual(Array(asked.deeds.dropFirst(before)), [.block("u-bob", "bob", "general", true)])
                if isOpen {
                    try await waitUntil("said") { card.said != nil }
                    XCTAssertEqual(card.said?.text, end.line)
                } else if isTold {
                    let sentence = try await told()
                    XCTAssertEqual(sentence, end.line)
                }
                XCTAssertNil(app.messages.current)
            }
        }
        XCTAssertEqual(room.people.deeds, [])
    }

    func testABlockThatEndedHalfWayIsAskedAgainByTheNextTapOnly() async throws {
        asked.onBlock { _ in BlockOutcome(ignore: .ignored, failed: ErrorInfo(kind: .notConnected, reason: nil)) }
        let card = try await shown(P.card(blocking: .block, ignores: true))
        // The messages are ignored: the rest is offered.
        asked.shows(P.card(blocking: .block, ignores: false))
        try confirm(.block, card)
        try await waitUntil("half") { card.takesTap }
        XCTAssertEqual(card.said?.text.key, L10n.mobile_block_half(user: "", why: L10n.moderation_block).key)
        XCTAssertEqual(card.said?.isError, true)
        try await settled()
        XCTAssertEqual(asked.deeds.count, 1)
        asked.onBlock { _ in BlockOutcome(ignore: .notAsked, failed: nil) }
        asked.shows(P.card(blocking: .unblock))
        try confirm(.block, card)
        try await waitUntil("whole") { card.takesTap }
        XCTAssertEqual(asked.deeds.count, 2)
        XCTAssertEqual(card.said?.text, L10n.moderation_done_blocked(user: "Bob"))
        failures = 1
    }

    func testWhatTheCardShowsWinsOverALostAnswer() async throws {
        asked.onBlock { _ in throw FfiError.Timeout }
        for isDone in [true, false] {
            let card = try await shown(P.card(blocking: .block))
            var heard: [TextLabel] = []
            card.seen { heard += $0 }
            let gate = Gate()
            asked.onCard { _ in
                await gate.pass()
                return P.card(blocking: isDone ? .unblock : .block)
            }
            try confirm(.block, card)
            try await waitUntil("not known") { card.said != nil }
            XCTAssertEqual(card.said?.text, L10n.mobile_block_unknown(user: "Bob"))
            XCTAssertEqual(heard.count, 1, "not yet by ear")
            gate.open()
            try await waitUntil("known") { !card.isReading }
            let end = isDone ? L10n.moderation_done_blocked(user: "Bob") : L10n.mobile_block_unknown(user: "Bob")
            XCTAssertEqual(card.said?.text, end)
            XCTAssertEqual(card.said?.isError, !isDone)
            XCTAssertTrue(Array(heard.dropFirst()) == [.localized(text: end)])
        }
        failures = 2
    }

    /// The card says it only after "Retry".
    func testWhatTheCardShowsWinsAlsoAfterARetry() async throws {
        asked.onBlock { _ in throw FfiError.Timeout }
        let card = try await shown(P.card(blocking: .block))
        var heard: [TextLabel] = []
        card.seen { heard += $0 }
        asked.onCard { _ in throw FfiError.NotConnected }
        try confirm(.block, card)
        try await waitUntil("not read") { card.failure != nil }
        XCTAssertTrue(heard.dropFirst().first == .localized(text: L10n.mobile_block_unknown(user: "Bob")))
        asked.shows(P.card(blocking: .unblock))
        card.retry()
        try await waitUntil("read") { card.takesTap }
        XCTAssertEqual(card.said?.text, L10n.moderation_done_blocked(user: "Bob"))
        failures = 2
    }

    /// A card that says that nobody knows of a block, and is being read again until the gate opens. `error`: of that
    /// reading.
    private func doubtful(
        _ gate: Gate, _ error: FfiError? = nil, heard: @escaping CardModel.Say = { _ in }
    ) async throws -> CardModel {
        asked.onBlock { _ in throw FfiError.Timeout }
        let card = try await shown(P.card(blocking: .block))
        card.seen(heard)
        asked.onCard { _ in
            await gate.pass()
            if let error { throw error }
            return P.card(blocking: .block)
        }
        try confirm(.block, card)
        try await waitUntil("not known") { card.said != nil }
        failures += 1
        return card
    }

    private var unknown: LocalizedText { L10n.mobile_block_unknown(user: "Bob") }

    /// Until the card has been read it was only to be seen.
    func testADoubtThatNobodyHasHeardIsToldWhenTheCardGoes() async throws {
        let ways = [("its button", { self.people.dismiss(self.card?.number ?? 0) })] + leaves
        for (index, (what, way)) in ways.enumerated() {
            let gate = Gate()
            var heard: [TextLabel] = []
            _ = try await doubtful(gate) { heard += $0 }
            XCTAssertEqual(heard.count, 1, "the name")
            way()
            let sentence = try await told(what)
            assert(sentence, is: unknown, onTop: index == 0, what)
            gate.open()
            try await waitUntil("\(what): answered") { people.calls.count == 0 }
            try await settled()
            XCTAssertNil(app.messages.current, what)
            XCTAssertEqual(heard.count, 1, what)
            try await back()
        }
    }

    func testADoubtThatWasHeardIsNotToldAgain() async throws {
        for error: FfiError? in [nil, .NotConnected] {
            let gate = Gate()
            var heard: [TextLabel] = []
            let card = try await doubtful(gate, error) { heard += $0 }
            gate.open()
            try await waitUntil("answered") { !card.isReading }
            if error != nil { failures += 1 }
            XCTAssertTrue(heard.contains(.localized(text: unknown)))
            people.dismiss(card.number)
            try await settled()
            XCTAssertNil(app.messages.current)
        }
    }

    /// As the end of an action that comes meanwhile.
    func testADoubtOfACardThatASignOutHasClosed() async throws {
        for isRefused in [true, false] {
            let (gate, leaving) = (Gate(), Gate())
            _ = try await doubtful(gate)
            a.onLogout { [a = a!] in
                await leaving.pass()
                if isRefused { throw FfiError.NotConnected }
                a.set(Records.state(9, phase: .signedOut(reason: nil)))
            }
            let task = Task { await app.accounts[0].signOut() }
            try await waitUntil("gone") { people.over == nil }
            gate.open()
            try await waitUntil("answered") { people.calls.count == 0 }
            try await settled()
            XCTAssertNil(app.messages.current)
            leaving.open()
            _ = await task.value
            try await settled()
            guard isRefused else {
                XCTAssertNil(app.messages.current)
                continue
            }
            let message = try XCTUnwrap(app.messages.current)
            XCTAssertEqual(message.text, unknown)
            app.messages.close(message.id)
            // Then why the sign-out was not confirmed.
            try await waitUntil("the second one") { app.messages.current != nil }
            app.messages.current.map { app.messages.close($0.id) }
        }
        failures = log.lines.count
    }

    func testADoubtGoesWithTheSession() async throws {
        let gate = Gate()
        _ = try await doubtful(gate)
        let state = Records.state(9, phase: .signedOut(reason: nil))
        a.set(state)
        try a.observer?.onState(state: state)
        try await waitUntil("signed out") { people.over == nil }
        gate.open()
        try await waitUntil("answered") { people.calls.count == 0 }
        try await settled()
        XCTAssertNil(app.messages.current)
        failures = log.lines.count
    }

    /// The block ends only after its card has gone with the page.
    func testALateDoubtNamesTheRoom() async throws {
        let gate = Gate()
        asked.onBlock { _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        try confirm(.block, try await shown(P.card(blocking: .block)))
        leave()
        gate.open()
        let sentence = try await told()
        assert(sentence, is: unknown, onTop: false, "late")
        failures = 1
    }

    func testADoubtIsNotToldByTheAppsEnd() async throws {
        let gate = Gate()
        _ = try await doubtful(gate)
        try await assertTheEndWaits(gate)
    }
}

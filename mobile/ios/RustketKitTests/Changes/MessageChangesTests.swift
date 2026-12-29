import Observation
import RustketCore
import XCTest

@testable import RustketKit

/// What the person changes of a message, in a whole app over fakes: once for each choice, and its end is told once,
/// wherever the person is.
@MainActor
final class MessageChangesTests: WritingAppTestCase {
    private typealias Case = (change: MessageChange, call: String)

    private static let all: [Case] = [
        (.react(key: ":x:", emoji: "👍", on: true), "react :x: m"),
        (.react(key: ":x:", emoji: "👍", on: false), "unreact :x: m"),
        (.pin(true), "pin m"), (.pin(false), "unpin m"),
        (.star(true), "star m"), (.star(false), "unstar m"),
        (.delete, "delete m"), (.markUnread, "unread m"),
    ]

    private enum Where: CaseIterable { case onTop, covered, left, signedOut }

    private let row = Records.message("m", body: RowRecords.plain("words"))

    private var changes: MessageChanges { app.account("a")!.changes }

    private func texts() -> [String] {
        var all: [String] = []
        while let message = app.messages.current {
            all.append(Texts.english.resolve(message.text))
            app.messages.close(message.id)
        }
        return all
    }

    private func held(_ room: FakeRoom, _ error: (any Error)? = nil) -> Gate {
        let gate = Gate()
        room.onChange { _ in
            await gate.pass()
            if let error { throw error }
        }
        return gate
    }

    private func home() async throws {
        if app.places != [] { leave() }
        try await waitUntil("home") { app.places.isEmpty }
    }

    /// "Mark unread" is no change that a page may ask for by itself.
    private func ask(_ change: MessageChange, in model: RoomModel) -> Bool {
        change == .markUnread ? model.markUnread("m") : model.change("m", change)
    }

    // The ends

    /// Each end of each kind with the room on top, under another page, left, and its account signed out.
    func testEachEndOfEachKindWhereverThePersonIs() async throws {
        let unsure = "The server did not confirm this. It may have been done all the same."
        let unsureUnread = Texts.english.resolve(L10n.mobile_action_maybe_unread)
        let ends: [(error: (any Error)?, why: (MessageChange) -> String?)] = [
            (nil, { _ in nil }),
            (FfiError.Refused(refusal: .notAllowed), { _ in Texts.english.resolve(Self.notAllowed) }),
            (FfiError.Timeout, { _ in unsure }), (NoFfiError(), { _ in unsure }),
            (
                FfiError.Refused(refusal: .messageGone),
                { $0 == .delete ? nil : Texts.english.resolve(L10n.mobile_refusal_message_gone) }
            ),
        ]
        for place in Where.allCases {
            for (index, one) in Self.all.enumerated() {
                for (number, end) in ends.enumerated() {
                    let what = "\(place), change \(index), end \(number)"
                    if app.account("a")?.state.phase != .signedIn { try await again() }
                    try await home()
                    let (model, room) = try await open(row)
                    let gate = held(room, end.error)
                    XCTAssertTrue(ask(one.change, in: model), what)
                    try await waitUntil(what) { room.calls.contains(one.call) }
                    try await move(to: place)
                    gate.open()
                    try await waitUntil(what) { changes.count == 0 }
                    if place == .left || place == .signedOut {
                        try await waitUntil(what) { room.count("detach") == 1 }
                    }
                    if place == .signedOut { try await quietWindow(0.01) }
                    var wanted = end.why(one.change).map { "\(Self.english(one.change)): \($0)" }
                    if one.change == .markUnread, number > 0 {
                        wanted = number == 1 || number == 4 ? "Could not mark as unread" : unsureUnread
                    }
                    if place == .signedOut { wanted = nil }
                    if place != .onTop { wanted = wanted.map { "Lounge (Server a): \($0)" } }
                    XCTAssertEqual(texts(), wanted.map { [$0] } ?? [], what)
                    XCTAssertEqual(room.count(one.call), 1, what)
                }
            }
        }
    }

    private static let notAllowed = Sentences.text(FfiError.Refused(refusal: .notAllowed))

    private static func english(_ change: MessageChange) -> String { Texts.english.resolve(change.name) }

    private func move(to place: Where) async throws {
        switch place {
        case .onTop: break
        case .covered:
            app.navigator.path = HomePath(server: "a", places: [.room(rid: "general"), .room(rid: "random")])
        case .left: leave()
        case .signedOut: await app.account("a")?.signOut()
        }
    }

    private func again() async throws {
        try await closeInTime(app)
        try await start()
    }

    func testTheNamesAreThoseOfTheMenu() async {
        let names: [(MessageChange, LocalizedText)] = [
            (.pin(true), MenuEntry.pin.name), (.pin(false), MenuEntry.unpin.name), (.star(true), MenuEntry.star.name),
            (.star(false), MenuEntry.unstar.name), (.delete, MenuEntry.delete.name),
            (.markUnread, MenuEntry.markUnread.name),
        ]
        for (index, (change, name)) in names.enumerated() { XCTAssertEqual(change.name, name, "change \(index)") }
        XCTAssertEqual(Self.english(.react(key: "a", emoji: nil, on: true)), "Add reaction")
        XCTAssertEqual(Self.english(.react(key: "a", emoji: nil, on: false)), "Remove reaction")
    }

    func testWhatIsDoneIsKnownToWhoeverSaysItByEar() async throws {
        let (model, _) = try await open(row)
        model.change("m", .pin(true))
        try await waitUntil("done") { app.account("a")?.lastDone?.number == 1 }
        let done = ChangeDone(number: 1, rid: "general", message: "m", change: .pin(true))
        XCTAssertEqual(app.account("a")?.lastDone, done)
        model.change("m", .pin(true))
        try await waitUntil("once more") { app.account("a")?.lastDone?.number == 2 }
    }

    /// Whoever looks only after both have ended finds both.
    func testTwoEndsInOneTurnAreBothThere() async throws {
        let (model, room) = try await open(row, Records.message("n", at: 1))
        let gate = held(room)
        model.change("m", .pin(true))
        model.change("n", .star(true))
        try await waitUntil("asked") { room.calls.contains("star n") && room.calls.contains("pin m") }
        gate.open()
        try await waitUntil("done") { changes.count == 0 }
        let all = try XCTUnwrap(app.account("a")).lastDones
        XCTAssertEqual(all.map(\.number), [1, 2])
        XCTAssertEqual(Set(all.map(\.message)), ["m", "n"])
        XCTAssertEqual(all.first { $0.message == "n" }?.change, .star(true))
        for _ in 0..<10 {
            model.change("m", .pin(true))
            try await waitUntil("done") { changes.count == 0 }
        }
        XCTAssertEqual(app.account("a")?.lastDones.map(\.number), Array(5...12))
    }

    /// The core calls also that gone which is only not loaded: the timeline has begun anew while it was asked.
    func testGoneIsBelievedOnlyOfWhatIsNotAboveTheLoadedMessages() async throws {
        let row = Records.message("m", at: 1000, body: RowRecords.plain("words"))
        for isDeleted in [true, false] {
            for (index, change) in [MessageChange.delete, .pin(true)].enumerated() {
                let what = "change \(index), deleted: \(isDeleted)"
                let (model, room) = try await open(row)
                let gate = held(room, FfiError.Refused(refusal: .messageGone))
                XCTAssertTrue(model.change("m", change), what)
                let from: Int64 = isDeleted ? 500 : 9000
                let begun = model.newest?.version ?? 0
                try room.publish(
                    Records.timeline(
                        [Records.message("z", at: 9000)], epoch: 2, more: true, version: begun + 1, from: from))
                let before = app.account("a")?.lastDone?.number
                gate.open()
                try await waitUntil(what) { changes.count == 0 }
                let isDone = isDeleted && change == .delete
                XCTAssertEqual(app.account("a")?.lastDone?.number != before, isDone, what)
                let gone = Texts.english.resolve(L10n.mobile_refusal_message_gone)
                let name = Self.english(change)
                XCTAssertEqual(texts(), isDone ? [] : [isDeleted ? "\(name): \(gone)" : "\(name) failed"], what)
                try await home()
            }
        }
    }

    /// Nobody hears of a session's end as of a change that failed.
    func testTheEndOfTheSessionIsNoFailure() async throws {
        let (model, room) = try await open(row)
        for error in [FfiError.NotSignedIn, .AccountStopped, .Cancelled] {
            room.onChange { _ in throw error }
            model.change("m", .pin(true))
            try await waitUntil("answered") { changes.count == 0 }
        }
        XCTAssertEqual(texts(), [])
        XCTAssertNil(app.account("a")?.lastDone)
    }

    func testWhyWhereTheRoomSaysMoreThanTheError() async {
        let encrypted = SendAvailability.encryptionRequired(block: .locked)
        XCTAssertEqual(
            ChangeFailure.why(FfiError.EncryptionRequired, send: encrypted),
            SendFailure.text(FfiError.EncryptionRequired, send: encrypted))
        XCTAssertNotEqual(
            ChangeFailure.why(FfiError.EncryptionRequired, send: encrypted),
            Sentences.inRoom(FfiError.EncryptionRequired))
        XCTAssertEqual(ChangeFailure.why(FfiError.UnknownRoom, send: nil), L10n.mobile_room_closed_gone)
        XCTAssertNotEqual(Sentences.inRoom(FfiError.UnknownRoom), L10n.mobile_room_closed_gone)
    }

    /// Android: a refusal in a room that is closed for writing says why it is.
    func testARoomThatTakesNothingSaysWhy() async throws {
        let (model, room) = try await open(row)
        room.onChange { _ in throw FfiError.Refused(refusal: .roomNotWritable) }
        room.set(Records.timeline([row], send: .readOnly))
        model.change("m", .pin(true))
        try await waitUntil("told") { app.messages.current != nil }
        let why = Texts.english.resolve(L10n.room_composer_block_read_only)
        XCTAssertEqual(texts(), ["\(Self.english(.pin(true))): \(why)"])
    }

    /// The table until the core says it itself.
    func testOnlyWhatNeverLeftIsCertain() async {
        let certain: [any Error] = [
            FfiError.NotConnected, FfiError.NotSignedIn, FfiError.UnknownRoom, FfiError.EncryptionRequired,
            FfiError.Refused(refusal: .notAllowed), FfiError.InvalidArgument(reason: ""),
            FfiError.RateLimited(retryAfterMs: 1),
        ]
        let unsure: [any Error] = [
            FfiError.Network(reason: ""), FfiError.Timeout, FfiError.Server(reason: ""),
            FfiError.Cancelled, FfiError.AccountStopped, NoFfiError(),
        ]
        XCTAssertEqual(certain.map(ChangeFailure.mayHaveHappened), certain.map { _ in false })
        XCTAssertEqual(unsure.map(ChangeFailure.mayHaveHappened), unsure.map { _ in true })
    }

    // One of a kind

    func testTheSameChangeTwiceIsAskedForOnce() async throws {
        let (model, room) = try await open(row)
        for (index, one) in Self.all.enumerated() where one.change != .markUnread {
            let gate = held(room)
            let before = room.count(one.call)
            XCTAssertTrue(model.change("m", one.change), "change \(index)")
            XCTAssertFalse(model.change("m", one.change), "change \(index)")
            gate.open()
            try await waitUntil("done, change \(index)") { changes.count == 0 }
            XCTAssertEqual(room.count(one.call), before + 1, "change \(index)")
        }
        XCTAssertEqual(texts(), [])
        // The other way round is of the same kind, and a quick emoji is the chip's reaction.
        let gate = held(room)
        XCTAssertTrue(model.change("m", .pin(true)))
        XCTAssertFalse(model.change("m", .pin(false)))
        XCTAssertTrue(model.change("m", .react(key: ":+1:", emoji: "👍\u{FE0F}", on: false)))
        XCTAssertFalse(model.change("m", .react(key: "👍", emoji: "👍", on: true)))
        XCTAssertFalse(model.change("m", .react(key: ":+1:", emoji: nil, on: true)))
        gate.open()
        try await waitUntil("done") { changes.count == 0 }
    }

    func testDifferentOnesGoSideBySide() async throws {
        let (model, room) = try await open(row, Records.message("n", at: 1))
        let gate = held(room)
        XCTAssertTrue(model.change("m", .react(key: ":a:", emoji: nil, on: true)))
        XCTAssertTrue(model.change("m", .react(key: ":b:", emoji: nil, on: true)))
        XCTAssertTrue(model.change("m", .pin(true)))
        XCTAssertTrue(model.change("n", .pin(true)))
        try await waitUntil("all of them") {
            ["react :a: m", "react :b: m", "pin m", "pin n"].allSatisfy(room.calls.contains)
        }
        XCTAssertEqual(model.state(of: "m").changes.count, 3)
        XCTAssertEqual(model.state(of: "n").changes, [.pin(true)])
        gate.open()
        try await waitUntil("done") { changes.count == 0 }
        XCTAssertEqual(model.state(of: "m").changes, [])
    }

    // The row

    /// The ring comes after half a second, and goes with the last of those that have one.
    func testTheRingComesAfterHalfASecond() async throws {
        let (model, room) = try await open(row)
        let gate = held(room)
        let state = model.state(of: "m")
        model.change("m", .pin(true))
        XCTAssertTrue(state.isUnderWay(.pin))
        try await waitUntil("the clock") { clock.waits.contains(MessageChanges.patience) }
        clock.advance(by: MessageChanges.patience - .milliseconds(1))
        try await quietWindow(0.05)
        XCTAssertFalse(state.isSlow)
        model.change("m", .star(true))
        try await waitUntil("both") {
            [.milliseconds(1), MessageChanges.patience].allSatisfy(clock.waits.contains)
        }
        clock.advance(by: .milliseconds(1))
        try await waitUntil("the ring") { state.isSlow }
        gate.open()
        try await waitUntil("done") { changes.count == 0 }
        XCTAssertFalse(state.isSlow)
        XCTAssertEqual(state.changes, [])
    }

    /// The change of another message is as old as it is, and has its own half second.
    func testTheRingIsOfOneMessage() async throws {
        let (model, room) = try await open(row, Records.message("n", at: 1))
        let gate = held(room)
        let (one, other) = (model.state(of: "m"), model.state(of: "n"))
        model.change("m", .pin(true))
        try await waitUntil("the clock") { clock.waits.contains(MessageChanges.patience) }
        clock.advance(by: .milliseconds(300))
        model.change("n", .pin(true))
        try await waitUntil("both") {
            [.milliseconds(200), MessageChanges.patience].allSatisfy(clock.waits.contains)
        }
        clock.advance(by: .milliseconds(200))
        try await waitUntil("the ring") { one.isSlow }
        XCTAssertFalse(other.isSlow)
        gate.open()
        try await waitUntil("done") { changes.count == 0 }
    }

    /// A row hears of its own message alone, and one that is drawn anew meanwhile has the same.
    func testARowLearnsOfItsOwnMessageAlone() async throws {
        let (model, room) = try await open(row, Records.message("n", at: 1))
        let gate = held(room)
        let (one, other) = (model.state(of: "m"), model.state(of: "n"))
        let heard = Heard()
        for (state, name) in [(one, "m"), (other, "n")] {
            withObservationTracking {
                _ = (state.changes, state.isSlow)
            } onChange: {
                heard.add(name)
            }
        }
        model.change("m", .pin(true))
        XCTAssertEqual(heard.names, ["m"])
        XCTAssertTrue(model.state(of: "m") === one)
        gate.open()
        try await waitUntil("done") { changes.count == 0 }
        XCTAssertEqual(heard.names, ["m"])
    }

    // Mark unread

    /// The page goes before the task that asks has run, and the core refuses whatever comes after `detach`.
    func testMarkUnreadIsAskedBeforeTheRoomIsLeftAndItsFailureIsStillSaid() async throws {
        let (_, room) = try await open(row)
        let gate = held(room, FfiError.Refused(refusal: .notAllowed))
        app.markUnread("m", in: Chat(rid: "general"))
        XCTAssertEqual(app.places, [], "it waits for nothing")
        XCTAssertFalse(room.calls.contains("unread m"), "the task cannot have run yet")
        XCTAssertFalse(room.calls.contains("detach"))
        try await waitUntil("asked") { room.calls.contains("unread m") }
        XCTAssertEqual(room.count("detach"), 0)
        gate.open()
        try await waitUntil("detached") { room.count("detach") == 1 }
        XCTAssertEqual(room.calls.filter { ["unread m", "detach"].contains($0) }, ["unread m", "detach"])
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(texts(), ["Lounge (Server a): Could not mark as unread"])
    }

    /// The room was opened again before the answer, which marks it read: the second time is another one.
    func testMarkedUnreadTwiceIsAskedForTwice() async throws {
        let (_, first) = try await open(row)
        let gate = held(first)
        app.markUnread("m", in: Chat(rid: "general"))
        try await waitUntil("asked") { first.calls.contains("unread m") }
        let (_, second) = try await open(row)
        app.markUnread("m", in: Chat(rid: "general"))
        try await waitUntil("asked again") { second.calls.contains("unread m") }
        XCTAssertEqual(app.places, [])
        gate.open()
        try await waitUntil("done") { changes.count == 0 }
        XCTAssertEqual([first.count("unread m"), second.count("unread m")], [1, 1])
        XCTAssertEqual(texts(), [])
    }

    func testMarkUnreadIsAskedForOnlyByThePageThatGoesAndIsOpen() async throws {
        let (model, room) = try await open(row)
        XCTAssertFalse(model.change("m", .markUnread))
        leave()
        XCTAssertFalse(model.markUnread("m"), "its page is gone")
        try await quietWindow(0.05)
        XCTAssertFalse(room.calls.contains("unread m"))
        // Its messages have not come.
        let gate = Gate()
        a.onOpen { _ in
            await gate.pass()
            throw FfiError.NotConnected
        }
        app.open(.room(rid: "general"))
        app.markUnread("m", in: Chat(rid: "general"))
        XCTAssertEqual(app.places.count, 1, "it goes for nothing")
        gate.open()
    }

    func testOnlyTheRoomOnTopIsMarkedUnread() async throws {
        let (_, room) = try await open(row)
        app.markUnread("m", in: Chat(rid: "random"))
        app.navigator.path = HomePath(server: "a", places: [.room(rid: "general"), .room(rid: "random")])
        app.markUnread("m", in: Chat(rid: "general"))
        try await quietWindow(0.05)
        XCTAssertFalse(room.calls.contains("unread m"))
        XCTAssertEqual(app.places.count, 2)
    }

    /// Every other one too: it is begun, and the page goes in the same step.
    func testAChangeOutlivesTheRoomThatIsLeftAtOnce() async throws {
        for (index, one) in Self.all.enumerated() {
            let (model, room) = try await open(row)
            XCTAssertTrue(ask(one.change, in: model), "change \(index)")
            leave()
            try await waitUntil("detached, change \(index)") { room.count("detach") == 1 }
            XCTAssertEqual(room.calls.filter { [one.call, "detach"].contains($0) }, [one.call, "detach"], "\(index)")
            XCTAssertEqual(texts(), [], "change \(index)")
        }
    }

    func testTheBackgroundEndsNothing() async throws {
        let (model, room) = try await open(row)
        let gate = held(room, FfiError.Refused(refusal: .notAllowed))
        model.change("m", .pin(true))
        app.scene(.background)
        gate.open()
        try await waitUntil("told") { app.messages.current != nil }
        XCTAssertEqual(texts().count, 1)
        app.scene(.active)
    }

    // The end of the account

    func testNothingIsLeftOfASessionThatEnds() async throws {
        let (model, room) = try await open(row)
        let gate = held(room, FfiError.Timeout)
        let state = model.state(of: "m")
        model.change("m", .pin(true))
        model.change("m", .delete)
        try await waitUntil("asked") { room.calls.contains("delete m") }
        a.set(Records.state(9, id: "a", phase: .signedOut(reason: nil)))
        try a.publish()
        try await waitUntil("ended") { changes.count == 0 }
        XCTAssertEqual(state.changes, [])
        gate.open()
        try await waitUntil("answered") { room.count("detach") == 1 }
        try await quietWindow(0.05)
        XCTAssertEqual(texts(), [])
        XCTAssertNil(app.account("a")?.lastDone)
    }

    /// The person is signed in still, and hears what has ended while the sign-out was asked for.
    func testASignOutThatIsRefusedLosesNoEnd() async throws {
        let (model, room) = try await open(row)
        let (first, second, out) = (Gate(), Gate(), Gate())
        room.onChange { call in
            await (call == "pin m" ? first : second).pass()
            if call == "pin m" { throw FfiError.Refused(refusal: .notAllowed) }
        }
        a.onLogout {
            await out.pass()
            throw FfiError.Internal(reason: "")
        }
        model.change("m", .pin(true))
        model.change("m", .star(true))
        try await waitUntil("asked") { room.calls.contains("star m") && room.calls.contains("pin m") }
        let leaving = Task { await app.account("a")?.signOut() }
        try await waitUntil("signing out") { a.calls.contains("logout") }
        first.open()
        try await waitUntil("refused") { changes.count == 1 }
        XCTAssertEqual(texts(), [], "it may be over")
        out.open()
        await leaving.value
        second.open()
        try await waitUntil("done") { app.account("a")?.lastDone?.change == .star(true) }
        let why = Texts.english.resolve(Self.notAllowed)
        XCTAssertEqual(texts().filter { $0.contains(why) }.count, 1)
    }

    func testNothingLivesAfterClose() async throws {
        let log = log
        let tracker = CallTracker()
        weak var room: FakeRoom?
        weak var changes: MessageChanges?
        weak var state: MessageState?
        let gate = Gate()
        var told = 0
        do {
            let here = FakeRoom("general", observer: RoomFeed().relay)
            here.onChange { _ in await gate.pass() }
            let made = MessageChanges(tracker: tracker, clock: clock.model, log: { log.write($0) })
            made.told = { _ in told += 1 }
            (room, changes) = (here, made)
            state = made.state("general", "m")
            made.begin(.pin(true), of: "m", in: here, named: "general")
            state = made.state("general", "m")
            try await waitUntil("asked") { here.calls.contains("pin m") }
            XCTAssertEqual(tracker.running, 1)
            made.close()
            XCTAssertFalse(made.begin(.pin(true), of: "m", in: here, named: "general"))
        }
        XCTAssertNotNil(room, "its call has not returned")
        XCTAssertNil(changes)
        gate.open()
        try await waitUntil("let go") { room == nil && state == nil }
        XCTAssertEqual(told, 0)
        XCTAssertEqual(tracker.running, 0)
    }

    /// Nobody holds the state of a row that is gone, however many were drawn.
    func testTheRowsThatAreGoneAreForgotten() async throws {
        let changes = MessageChanges(tracker: CallTracker(), clock: clock.model, log: { _ in })
        defer { changes.close() }
        weak var first: MessageState?
        do { first = changes.state("general", "0") }
        XCTAssertNil(first)
        for number in 0..<2000 { _ = changes.state("general", "\(number)") }
        XCTAssertLessThan(changes.held, 300)
    }

    // What gets out

    func testNothingOfAChangeIsPrinted() async throws {
        let secret = "secretword"
        let row = Records.message(
            secret + "id", body: RowRecords.plain(secret), reactions: [RowRecords.reaction(secret)])
        let (model, room) = try await open(row)
        model.draw(in: Records.setting())
        try await waitUntil("drawn") { model.view.lines.contains(where: \.isMessage) }
        let gate = held(room, FfiError.Server(reason: secret))
        room.onActions { _ in throw FfiError.Server(reason: secret) }
        room.onLink { _ in secret + "link" }
        let change = MessageChange.react(key: secret, emoji: secret, on: true)
        model.change(row.id, change)
        let menu = model.openMenu(row.id)
        model.showWho(row.id)
        var links: [String] = []
        model.copyLink(row.id) { links.append($0) }
        try await waitUntil("the link") { links.count == 1 }
        let who = try XCTUnwrap(model.who)
        try await waitUntil("who") { who.phase != .loading }
        let told = ChangeTold(
            chat: Chat(rid: secret), room: secret, message: secret, change: change,
            end: .failed(isCertain: true, L10n.mobile_text(text: secret)))
        let group = ReactedGroup(MenuTests.users(secret))
        var values: [Any] = [
            model.state(of: row.id), changes, change, menu, menu.menu, who, who.phase, told, told.end, group,
            group.people, group.chip, QuickReaction(emoji: secret, givenKey: secret),
            ReactedModel.Phase.ready([group], more: 0),
        ]
        values.append(ChangeDone(number: 1, rid: secret, message: secret, change: change))
        gate.open()
        try await waitUntil("told") { changes.count == 0 }
        var printed = log.lines.joined(separator: "\n")
        for value in values {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertFalse(printed.contains(secret), "something of it was printed")
        XCTAssertFalse(log.lines.isEmpty)
    }
}

private final class Heard: @unchecked Sendable {
    private let lock = NSLock()
    private var all: [String] = []
    var names: [String] { lock.withLock { all } }
    func add(_ name: String) { lock.withLock { all.append(name) } }
}

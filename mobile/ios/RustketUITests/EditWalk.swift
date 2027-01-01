import XCTest

/// Pass 29: the edit of a message. Each test starts by itself on a server of its own, and its end compares what that was
/// asked to change, each edit by its length and digest, and what it was sent.
final class EditWalk: WalkCase {
    private typealias Asked = Walk.Asked
    private static let room = Walk.Place.kitchen
    /// The room's last message, the person's own.
    private static let last = "Then we start at noon."
    private static let maybe = "mobile.composer.edit_maybe_saved"
    private var room: Walk.Place { Self.room }

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    // Beside a draft

    /// The draft and its quote are away while the edit has the field, and back afterwards.
    @MainActor
    func testBesideADraft() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let (own, draft) = (room.id("own-last"), "I bring the bread.")
        try await walk.quote(room.line("priya"))
        try await walk.openField()
        try await walk.write(draft)
        try await walk.edit(room.line("own-last"), holds: Self.last)
        try await walk.needEdit(Self.last, start: Self.last)
        try await walk.shootWriting("edit-01-bar", holds: Self.last)
        try await walk.write(" Bring a bowl.")
        try await walk.tapSave()
        try await walk.needDraftBack(draft, quotes: 1)
        let text = "\(Self.last) Bring a bowl."
        try await walk.needEdited(own, text)
        XCTAssertNotNil(walk.keyboard, "the keyboard goes with \"Save\"")
        try await walk.expectChanges(server, [Asked(.update, own, text: text)])
        try await walk.expectServer(server, room.rid, [])
        try await walk.shootWriting("edit-02-draft-back", holds: draft)
        try await walk.needSent(try await walk.send(draft))
        XCTAssertEqual(walk.bars, 0, "a bar is left")
        try await walk.expectServer(
            server, room.rid, [(Walk.quoting([room.id("priya")], in: room.name, of: server, draft), true)])
        try await walk.expectChanges(server, [Asked(.update, own, text: text)])
        try await walk.expectNoSentence("an edit that worked")
    }

    /// In the middle of the messages with the keyboard open no line moves for the menu, the bar and the keyboard that goes
    /// and comes back, nor for the end of the edit; the room is never taken for hidden.
    @MainActor
    func testInTheMiddle() async throws {
        let room = Walk.Place.workshop
        let (walk, server) = try await Walk.inTalk(self, room)
        for number in 1...14 {
            try await walk.mock.message(server, in: room.rid, from: number % 2 == 0 ? "leo" : "sam", "Shelf \(number)")
        }
        let (line, id) = (room.line("starred"), room.id("starred"))
        let before = "The good brushes are in the blue box."
        try await walk.bring(line, to: 60...260)
        try await walk.openField()
        for isSaved in [false, true] {
            let mark = try await walk.needPageRest()
            try await walk.edit(line, holds: before)
            // The end of a menu is told about a second after it.
            try await Task.sleep(nanoseconds: 1_500_000_000)
            let seen = try walk.seen(since: mark)
            walk.expectStill(seen, after: "an edit began")
            try walk.expectNeverHidden(seen, "an edit began")
            if isSaved { try await walk.write(" Two.") }
            let end = try await walk.needPageRest()
            if isSaved {
                try await walk.tapSave()
            } else {
                try await walk.touch(walk.button("edit.cancel"), "edit.cancel")
            }
            try await walk.needDraftBack("")
            if isSaved { try await walk.needEdited(id, "\(before) Two.") }
            try await walk.needPageRest()
            // The mark may need a line of its own in the row.
            walk.expectStill(
                try walk.seen(since: end), after: isSaved ? "an edit was saved" : "an edit was given up",
                changed: isSaved ? [line] : [])
        }
        try await walk.expectChanges(server, [Asked(.update, id, text: "\(before) Two.")])
        try await walk.expectServer(server, room.rid, [])
    }

    /// Nothing is left of the text: whether the message is to be deleted, which is no edit then.
    @MainActor
    func testBlank() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let own = room.id("own-last")
        try await walk.edit(room.line("own-last"), holds: Self.last)
        try await walk.emptyField()
        try await walk.tapSave()
        try await walk.needAlert("room_composer.delete.title")
        try await walk.needYes("room_composer.delete.confirm")
        try await walk.shoot("blank-01-question")
        try await walk.answer("room_composer.cancel")
        try await walk.needNoAlert()
        try await walk.needEdit("")
        try await walk.expectChanges(server, [])
        XCTAssertTrue(walk.element("row.\(own)").exists, "\"Cancel\" deletes")

        // A line that is only broken is blank as well.
        try await walk.needWritable()
        try await walk.write("\n")
        try await walk.tapSave()
        try await walk.needAlert("room_composer.delete.title")
        try await walk.agree(to: "room_composer.delete.confirm")
        try await walk.need("the deleted message stays") { !walk.element("row.\(own)").exists }
        try await walk.needDraftBack("")
        try await walk.shootWriting("blank-02-gone", holds: "", audited: true)
        try await walk.expectChanges(server, [Asked(.delete, own)])
        try await walk.expectServer(server, room.rid, [])
        try await walk.expectNoSentence("a deletion that worked")
    }

    // Under way, and its ends

    /// What is typed while the answer waits is a new change of the edit, which goes on from the saved text.
    @MainActor
    func testTypedMeanwhile() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let own = room.id("own-last")
        try await walk.edit(room.line("own-last"), holds: Self.last)
        try await walk.write(" Bring a bowl.")
        try await walk.mock.answer(server, on: .edit, how: .hold)
        try await walk.tapSave()
        try await walk.needSaving()
        try await walk.write(" And a spoon.")
        let (one, both) = ("\(Self.last) Bring a bowl.", "\(Self.last) Bring a bowl. And a spoon.")
        // The app gives a request up after 60 seconds: one look, without the audit.
        try await walk.shootWriting("held-01-saving", holds: both, audited: true, still: false)
        try await walk.needSaving()
        try await walk.expectChanges(server, [Asked(.update, own, text: one)])
        try await walk.mock.answer(server, on: .edit, how: .ok)
        try await walk.need("the button still waits") { (walk.save.value as? String ?? "").isEmpty }
        try await walk.needEdited(own, one)
        try await walk.needEdit(both)
        XCTAssertFalse(walk.element("composer.line").exists, "a sentence after a save that worked")
        try await walk.shootWriting("held-02-goes-on", holds: both)
        try await walk.tapSave()
        try await walk.needDraftBack("")
        try await walk.needEdited(own, both)
        try await walk.expectChanges(server, [Asked(.update, own, text: one), Asked(.update, own, text: both)])
        try await walk.expectServer(server, room.rid, [])
        try await walk.expectNoSentence("two saves that worked")
    }

    /// Each end that is not "saved" has its sentence over the field, the text stays, and the next tap saves it once.
    @MainActor
    func testFailures() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let own = room.id("own-last")
        var (text, asked) = (Self.last, [Asked]())
        for (how, word) in [
            (Mock.How.refused, "One."), (.error, "Two."), (.cut, "Three."), (.limit, "Four."), (.lost, "Five."),
        ] {
            try await walk.edit(room.line("own-last"), holds: text)
            try await walk.write(" \(word)")
            text += " \(word)"
            try await walk.mock.answer(server, on: .edit, how: how)
            try await walk.tapSave()
            let sentence: String
            switch how {
            case .refused: sentence = try walk.words("admin.not_allowed")
            case .limit: sentence = try walk.beginning("mobile.error.rate_limited_seconds")
            default: sentence = try walk.words(Self.maybe)
            }
            try await walk.needFailedSave(sentence, keeps: text, how.rawValue)
            asked.append(Asked(.update, own, text: text, done: how == .lost))
            try await walk.expectChanges(server, asked)
            try await walk.mock.answer(server, on: .edit, how: .ok)
            // The row has it by itself, and the edit stays all the same: it may be somebody else's change.
            if how == .lost { try await walk.needEdited(own, text) }
            // The others are the same page with another sentence.
            let isAudited = how != .refused && how != .lost
            try await walk.shootWriting("failed-\(how.rawValue)", holds: text, audited: isAudited)
            try await walk.tapSave()
            try await walk.needDraftBack("")
            try await walk.needEdited(own, text)
            // The server has it already.
            if how != .lost { asked.append(Asked(.update, own, text: text)) }
            try await walk.expectChanges(server, asked)
        }
        try await walk.expectServer(server, room.rid, [])
    }

    /// The server is not there: nothing leaves. Back again it is asked for what was missed first, and until that has come
    /// an edit could take the place of a text that nobody here has seen.
    @MainActor
    func testWithoutNetwork() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let own = room.id("own-last")
        try await walk.edit(room.line("own-last"), holds: Self.last)
        try await walk.write(" Bring a bowl.")
        let text = "\(Self.last) Bring a bowl."
        try await walk.mock.port(server, open: false)
        try await walk.needCountdown(atLeast: 1)
        try await walk.tapSave()
        try await walk.needFailedSave(try walk.words("mobile.invite.not_connected"), keeps: text, "no connection")
        try await walk.shootWriting("network-01-lost", holds: text)

        try await walk.mock.answer(server, on: .sync, how: .hold)
        try await walk.mock.port(server, open: true)
        try await walk.needLiveRoom()
        let missed = try await walk.mock.message(server, in: room.rid, from: "leo", "Is there salt?")
        try await walk.tapSave()
        try await walk.needFailedSave(
            try walk.words("mobile.composer.edit_catching_up"), keeps: text, "while it catches up")
        try await walk.expectChanges(server, [])
        try await walk.mock.answer(server, on: .sync, how: .ok)
        try await walk.need("what was missed does not come") { walk.element("row.\(missed)").exists }
        try await walk.tapSave()
        try await walk.needDraftBack("")
        try await walk.needEdited(own, text)
        try await walk.expectChanges(server, [Asked(.update, own, text: text)])
        try await walk.expectServer(server, room.rid, [])
    }

    /// The message gets another text on another device while the edit is open: that is said before it is replaced.
    @MainActor
    func testChangedElsewhere() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let (own, other) = (room.id("own-last"), "Then we start at one.")
        try await walk.edit(room.line("own-last"), holds: Self.last)
        try await walk.write(" Bring a bowl.")
        let text = "\(Self.last) Bring a bowl."
        try await walk.mock.edit(server, own, in: room.rid, other)
        try await walk.needEdited(own, other)
        try await walk.needEdit(text)
        try await walk.tapSave()
        try await walk.needFailedSave(try walk.words("mobile.composer.edit_changed"), keeps: text, "changed elsewhere")
        try await walk.expectChanges(server, [])
        try await walk.shootWriting("elsewhere-01-said", holds: text)
        try await walk.tapSave()
        try await walk.needDraftBack("")
        try await walk.needEdited(own, text)
        try await walk.expectChanges(server, [Asked(.update, own, text: text)])
        try await walk.expectServer(server, room.rid, [])
    }

    // Given up

    /// The cross ends an unchanged edit at once and asks about a changed one. The draft has its quote again.
    @MainActor
    func testCancel() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let draft = "I bring the bread."
        try await walk.quote(room.line("priya"))
        try await walk.openField()
        try await walk.write(draft)
        try await walk.edit(room.line("own-last"), holds: Self.last)
        try await walk.touch(walk.button("edit.cancel"), "edit.cancel")
        try await walk.needDraftBack(draft, quotes: 1)
        XCTAssertFalse(walk.app.alerts.firstMatch.exists, "a question about an edit without a change")

        try await walk.edit(room.line("own-last"), holds: Self.last)
        try await walk.write(" Bring a bowl.")
        let text = "\(Self.last) Bring a bowl."
        try await walk.touch(walk.button("edit.cancel"), "edit.cancel")
        try await walk.needDiscardQuestion()
        try await walk.needYes("mobile.composer.discard_edit")
        try await walk.shoot("cancel-01-question")
        try await walk.answer("mobile.composer.keep_editing")
        try await walk.needNoAlert()
        try await walk.needPageRest()
        try await walk.needEdit(text)
        try await walk.touch(walk.button("edit.cancel"), "edit.cancel")
        try await walk.needDiscardQuestion()
        try await walk.agree(to: "mobile.composer.discard_edit")
        try await walk.needDraftBack(draft, quotes: 1)
        try await walk.shootWriting("cancel-02-draft", holds: draft, audited: true)
        try await walk.expectChanges(server, [])
        try await walk.expectServer(server, room.rid, [])
        try await walk.expectNoSentence("an edit that was given up")
    }

    /// "Quote" and "Edit" of another message need the field: a changed edit is asked about first.
    @MainActor
    func testAnotherMeanwhile() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let draft = "I bring the bread."
        try await walk.openField()
        try await walk.write(draft)
        try await walk.edit(room.line("own-last"), holds: Self.last)
        try await walk.write(" Bring a bowl.")
        let text = "\(Self.last) Bring a bowl."
        // Of the same one again: the keyboard comes back, and nothing else.
        try await walk.closeKeyboardByButton()
        try await walk.edit(room.line("own-last"), holds: text)
        for choice in [Walk.Choice.quote, .edit] {
            let line = choice == .quote ? room.line("priya") : room.line("parent")
            try await walk.reach(line)
            try await walk.change(line, choice)
            try await walk.needDiscardQuestion()
            try await walk.answer("mobile.composer.keep_editing")
            try await walk.needNoAlert()
            try await walk.needPageRest()
            try await walk.needEdit(text, start: Self.last)
        }
        try await walk.reach(room.line("parent"))
        try await walk.change(room.line("parent"), .edit)
        try await walk.needDiscardQuestion()
        try await walk.agree(to: "mobile.composer.discard_edit")
        try await walk.needEdit("Who buys the bread?", start: "Who buys the bread?")
        try await walk.needWritable()
        try await walk.shootWriting("another-01-edit", holds: "Who buys the bread?", audited: true)

        // This one has no change: nothing is asked.
        try await walk.reach(room.line("priya"))
        try await walk.change(room.line("priya"), .quote)
        try await walk.needDraftBack(draft, quotes: 1)
        try await walk.reach(room.line("own-last"))
        try await walk.edit(room.line("own-last"), holds: Self.last)
        try await walk.write(" Bring a bowl.")
        try await walk.reach(room.line("leo"))
        try await walk.change(room.line("leo"), .quote)
        try await walk.needDiscardQuestion()
        try await walk.agree(to: "mobile.composer.discard_edit")
        try await walk.needDraftBack(draft, quotes: 2)
        try await walk.shootWriting("another-02-quotes", holds: draft)
        try await walk.expectChanges(server, [])
        try await walk.expectServer(server, room.rid, [])
    }

    // Left

    /// A changed edit outlives its page and the process, with the mark of a draft; an unchanged one ends with the page.
    @MainActor
    func testLeft() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        let state = Walk.freshState()
        let server = try await walk.enterReading("changes", state: state)
        let own = room.id("own-last")
        try await walk.enter(room)
        try await walk.edit(room.line("own-last"), holds: Self.last)
        try await walk.goBack()
        try await walk.needDraft(in: room.rid, false)
        try await walk.enter(room)
        try await walk.needDraftBack("")

        // A word is typed while the edit is saved: what is left with the room goes on from the saved text, which only a
        // new process has to take from the disk.
        try await walk.edit(room.line("own-last"), holds: Self.last)
        try await walk.write(" Bring a bowl.")
        let saved = "\(Self.last) Bring a bowl."
        try await walk.mock.answer(server, on: .edit, how: .hold)
        try await walk.tapSave()
        try await walk.needSaving()
        try await walk.write(" Two.")
        let text = "\(saved) Two."
        try await walk.mock.answer(server, on: .edit, how: .ok)
        try await walk.needEdited(own, saved)
        try await walk.need("the button still waits") { (walk.save.value as? String ?? "").isEmpty }
        try await walk.goBack()
        try await walk.needDraft(in: room.rid, true)
        try await walk.shoot("left-01-mark", audited: true)
        try await walk.enter(room)
        try await walk.needEdit(text, start: Self.last)
        try await walk.expectNoKeyboard(after: "a room with an edit was opened")
        try await walk.goBack()

        try await walk.endInBackground(server)
        walk.launch(state: state)
        try await walk.needRoomsTitle()
        try await walk.needLiveRooms()
        try await walk.needDraft(in: room.rid, true)
        try await walk.enter(room)
        try await walk.needEdit(text, start: saved)
        try await walk.expectNoKeyboard(after: "a room with an edit was opened")
        XCTAssertFalse(walk.element("composer.line").exists, "a sentence over an edit that is as it was")
        try await walk.shootWriting("left-02-again", holds: text)
        try await walk.openField()
        try await walk.write(" And a spoon.")
        try await walk.saveOnceCaughtUp()
        try await walk.needDraftBack("")
        try await walk.needEdited(own, "\(text) And a spoon.")
        try await walk.goBack()
        try await walk.needDraft(in: room.rid, false)
        try await walk.expectChanges(
            server, [Asked(.update, own, text: saved), Asked(.update, own, text: "\(text) And a spoon.")])
        try await walk.expectServer(server, room.rid, [])
    }

    // Taps that are meant for something else

    /// The second finger comes down on what "Save" has become: "Send" for the draft.
    @MainActor
    func testTwoQuickTaps() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let (own, draft) = (room.id("own-last"), "I bring the bread.")
        try await walk.openField()
        try await walk.write(draft)
        try await walk.edit(room.line("own-last"), holds: Self.last)
        try await walk.write(" Bring a bowl.")
        let text = "\(Self.last) Bring a bowl."
        try await walk.need("\"Save\" stays off") { walk.save.isEnabled }
        let fingers = walk.fingers.count
        walk.save.doubleTap()
        try await walk.needDraftBack(draft)
        XCTAssertEqual(walk.fingers.count, fingers + 2, "the fingers of two quick taps")
        try await walk.expectChanges(server, [Asked(.update, own, text: text)])
        try await walk.expectServer(server, room.rid, [])
        XCTAssertTrue(walk.typed == draft, "the draft goes with the second tap")
    }

    /// The edit is saved, and its "Save" becomes "Send" of the draft just when a finger comes down: nothing is sent. The
    /// button rests for 0.8 seconds: a finger that came down later than `soon` proves nothing, and there is another edit
    /// for another try.
    @MainActor
    func testTapMeantForSave() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let (own, draft, soon, tries) = (room.id("own-last"), "I bring the bread.", 0.6, 5)
        try await walk.openField()
        try await walk.write(draft)
        var (text, asked, times) = (Self.last, [Asked](), [Double?]())
        var sent: [(text: String, stored: Bool)] = []
        var place = walk.save.coordinate(withNormalizedOffset: .zero)
        for number in 1...tries {
            try await walk.edit(room.line("own-last"), holds: text)
            try await walk.write(" More.")
            text += " More."
            asked.append(Asked(.update, own, text: text))
            let button = walk.save.frame
            place = walk.app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
                .withOffset(CGVector(dx: button.midX, dy: button.midY))
            // The taps come at a pace of their own: each try has the end of the save at another point of it.
            let pause = 1.5 + 0.4 * Double(number - 1)
            let late = try await tapUntilSaved(walk, server, place, pause: pause, draft: draft)
            try walk.note("button", "try \(number)", "the first finger after it changed \(Int(late * 1000)) ms later")
            if late <= soon { break }
            times.append(late)
            guard number < tries else { throw Walk.noFinger("finger after the change", soon: soon, late: times) }
            // One that came later may have been meant for "Send": then the draft is gone, and is written again.
            if try await walk.wait(3, { walk.typed.isEmpty }) {
                sent.append((draft, true))
                try await walk.expectServer(server, room.rid, sent)
                try await walk.needDraftBack("")
                try await walk.write(draft)
            }
            try await walk.needDraftBack(draft)
        }
        try await walk.needDraftBack(draft)
        // What the tap does would come by now.
        try await walk.expectChanges(server, asked)
        try await walk.expectServer(server, room.rid, sent)
        XCTAssertTrue(walk.typed == draft, "a tap meant for \"Save\" sends the draft")
        place.tap()
        try await walk.need("the same place does not send later") { walk.typed.isEmpty }
        try await walk.expectServer(server, room.rid, sent + [(draft, true)])
    }

    /// Saves under a held answer, lets it go after `pause` seconds, and taps until one finger came down after the draft was
    /// back in the field. Gives how many seconds after it.
    @MainActor
    private func tapUntilSaved(
        _ walk: Walk, _ server: Mock.Server, _ place: XCUICoordinate, pause: TimeInterval, draft: String
    ) async throws -> Double {
        try await walk.mock.answer(server, on: .edit, how: .hold)
        try await walk.tapSave()
        try await walk.needSaving()
        let mark = try await walk.needPageRest()
        let mock = walk.mock
        let going = Task.detached {
            try await Task.sleep(for: .seconds(pause))
            try await mock.answer(server, on: .edit, how: .ok)
        }
        let end = Date().addingTimeInterval(30)
        while true {
            guard Date() < end else { throw Walk.Stuck(what: "the edit does not end under the taps") }
            place.tap()
            let finger = try await walk.lastFinger()
            let came = walk.frames?.since(mark).first { $0.writing?.length == draft.utf16.count }?.time
            guard let finger, let came, finger >= came else { continue }
            try await going.value
            return finger - came
        }
    }

    /// The edit's cross makes way for the one of the draft's quote: a second finger on it leaves the quote there. The cross
    /// rests for 0.8 seconds after a tap, and the app draws no animations, as below.
    @MainActor
    func testTwoTapsOnTheCross() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading("changes")
        try await walk.enter(room)
        let (soon, tries) = (0.6, 5)
        var times: [Double?] = []
        for number in 1...tries {
            try await walk.quote(room.line("priya"))
            try await walk.edit(room.line("own-last"), holds: Self.last)
            try await walk.needPageRest()
            let cross = walk.button("edit.cancel").frame.center
            let place = walk.app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
                .withOffset(CGVector(dx: cross.x, dy: cross.y))
            place.tap()
            let first = try await walk.lastFinger()
            place.tap()
            let second = try await walk.lastFinger()
            try await walk.need("the edit does not end") { !walk.isEditing }
            try await walk.needPageRest()
            let late = first.flatMap { first in second.map { $0 - first } }
            try walk.note(
                "button", "try \(number)",
                "the second finger on the cross \(late.map { "\(Int($0 * 1000)) ms later" } ?? "is not known")")
            if let late, late > 0, late <= soon { break }
            times.append(late)
            // One that came later may have been meant for the quote's.
            guard number < tries else { throw Walk.noFinger("second finger", soon: soon, late: times) }
            if walk.bars > 0 { try await walk.removeQuote(1) }
        }
        let went = try await walk.wait(2) { walk.bars == 0 }
        XCTAssertFalse(went, "a second tap on the edit's cross takes the quote of the draft away")
        try await walk.needDraftBack("", quotes: 1)
        try await walk.expectChanges(server, [])
        try await walk.expectServer(server, room.rid, [])
    }

    /// A finger that comes down where "Send" stood just when "Edit" was chosen saves nothing. The field is empty before: a
    /// finger that came too early would send a draft, and rightly so. The button rests as above. The app draws no
    /// animations here: a test waits for their end before its next tap, and that is a second.
    @MainActor
    func testTapMeantForSend() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading("changes")
        try await walk.enter(room)
        try await walk.openField()
        let button = walk.save.frame
        let place = walk.app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: button.midX, dy: button.midY))
        let (own, soon, tries) = (room.id("own-last"), 0.6, 5)
        var times: [Double?] = []
        for number in 1...tries {
            try await walk.openMenu(room.line("own-last"))
            let (entry, mark) = (try walk.entry(.edit), walk.frames?.mark ?? 0)
            entry.tap()
            place.tap()
            let finger = try await walk.lastFinger()
            try await walk.need("the edit does not begin") {
                walk.frames?.since(mark).contains { $0.writing?.length == Self.last.utf16.count } == true
            }
            let came = walk.frames?.since(mark).first { $0.writing?.length == Self.last.utf16.count }?.time
            let late = finger.flatMap { finger in came.map { finger - $0 } }
            try walk.note(
                "button", "try \(number)",
                "the finger after it changed \(late.map { "\(Int($0 * 1000)) ms later" } ?? "is not known")")
            if let late, (0...soon).contains(late) { break }
            times.append(late)
            guard number < tries else { throw Walk.noFinger("finger after the change", soon: soon, late: times) }
            // One that came later may have been meant for "Save".
            try await walk.needPageRest()
            if walk.isEditing {
                try await walk.touch(walk.button("edit.cancel"), "edit.cancel")
            }
            try await walk.needDraftBack("")
        }
        let went = try await walk.wait(3) { !walk.isEditing }
        XCTAssertFalse(went, "a tap meant for \"Send\" saves")
        try await walk.needEdit(Self.last)
        try await walk.needWritable()
        try await walk.expectChanges(server, [])
        try await walk.write(" More.")
        try await walk.need("\"Save\" stays off") { walk.save.isEnabled }
        place.tap()
        try await walk.needDraftBack("")
        try await walk.expectChanges(server, [Asked(.update, own, text: "\(Self.last) More.")])
        try await walk.expectServer(server, room.rid, [])
    }
}

extension Walk {
    /// So much of the message lies where nothing covers it that a finger finds it.
    func reach(_ line: String, least: CGFloat = 30) async throws {
        for older in [true, false] {
            for _ in 0..<30 {
                let now = try frame
                if let free = now.free, let shown = now.line(line),
                    min(free.upperBound, shown.bottom) - max(free.lowerBound, shown.top) >= least
                {
                    return
                }
                scroll(older: older)
                try await needRest()
            }
        }
        throw Stuck(what: "\(line) cannot be reached")
    }

    /// Right after a start the messages are the saved ones until the server's have come, and a save says so and sends
    /// nothing: then it is made again, with a line in `audit.txt`.
    func saveOnceCaughtUp() async throws {
        let sentence = try words("mobile.composer.edit_catching_up")
        for _ in 1...3 {
            try await tapSave()
            try await need("neither saved nor a sentence") { !isEditing || element("composer.line").exists }
            guard isEditing else { return }
            guard element("composer.line").label == sentence else { break }
            try note("composer.send", "saved again", "the newest messages were still being loaded")
        }
        try await need("the edit cannot be saved", timeout: 0) { false }
    }
}

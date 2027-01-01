import XCTest

/// Pass 30: the edit of a message at the largest text, in the language with the longest words, in the dark, and on a turned
/// phone: its bar, also of a long message, a save under way, the sentences over the field and the questions.
final class EditGalleryWalk: WalkCase {
    private let room = Walk.Place.kitchen
    private static let last = "Then we start at noon."
    private static let long = """
        Полки уже здесь, лампы тоже, а стулья привезут позже, потому что машина была слишком маленькой.
        Начинаем в девять.
        Ключ лежит под ковриком.
        """
    private static let more = " Возьмите ложки."

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    override func tearDown() { Walk.end() }

    /// Upright and turned.
    @MainActor
    private func both(_ walk: Walk, _ steps: @MainActor (String) async throws -> Void) async throws {
        try await steps("")
        try await walk.turn()
        try await walk.needPageRest()
        try await steps("-turned")
        try await walk.turn(to: .portrait)
        try await walk.needPageRest()
    }

    @MainActor
    private func begin(_ walk: Walk, _ line: String, holds text: String) async throws {
        try await walk.reach(line, least: 44)
        try await walk.edit(line, holds: text)
    }

    /// With the keyboard and without.
    @MainActor
    func testBar() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        try await begin(walk, room.line("own-last"), holds: Self.last)
        try await walk.shootWriting("bar-01-open", holds: Self.last)
        try walk.expectFieldOnScreen("bar-01-open")
        try await walk.closeKeyboardByButton()
        try await both(walk) { turned in
            try await walk.shootWriting("bar-02\(turned)", holds: Self.last)
            if turned.isEmpty { try walk.expectWholeBar("bar-02") }
        }
        try await walk.touch(walk.button("edit.cancel"), "edit.cancel")
        try await walk.needDraftBack("")
        try await walk.expectChanges(server, [])
    }

    @MainActor
    func testLongMessage() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let id = try await walk.mock.message(server, in: room.rid, from: Mock.userName, Self.long)
        try await walk.need("the message does not come") { (try? walk.frame.line("m:\(id)")) != nil }
        try await walk.needPageRest()
        try await begin(walk, "m:\(id)", holds: Self.long)
        try await walk.shootWriting("long-01-open", holds: Self.long)
        try walk.expectFieldOnScreen("long-01-open")
        try await walk.closeKeyboardByButton()
        try await both(walk) { turned in try await walk.shootWriting("long-02\(turned)", holds: Self.long) }
        try await walk.expectChanges(server, [])
    }

    /// Changed elsewhere, under way, and an answer that was lost.
    @MainActor
    func testSaving() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        let (own, text, other) = (room.id("own-last"), Self.last + Self.more, "Then we start at one.")
        try await begin(walk, room.line("own-last"), holds: Self.last)
        try await walk.write(Self.more)
        try await walk.closeKeyboardByButton()
        try await walk.reach(room.line("own-last"), least: 44)
        try await walk.mock.edit(server, own, in: room.rid, other)
        try await walk.needEdited(own, other)
        try await walk.needPageRest()
        try await walk.tapSave()
        let changed = try walk.words("mobile.composer.edit_changed")
        try await walk.needFailedSave(changed, keeps: text, "changed elsewhere")
        try await both(walk) { turned in try await walk.shootWriting("saving-01-elsewhere\(turned)", holds: text) }
        try await walk.expectChanges(server, [])

        // The app does not hear of the first save, so the second one is asked for as well.
        try await walk.mock.echo(server, .never)
        try await both(walk) { turned in
            try await walk.mock.answer(server, on: .edit, how: .hold)
            let sent = Date()
            try await walk.tapSave()
            try await walk.needSaving()
            try await walk.shootWriting("saving-02-ring\(turned)", holds: text, audited: true, still: false)
            // Given up by the app it ends like one whose answer is lost.
            _ = try await walk.isUnderWay("saving-02-ring\(turned)", since: sent) { try walk.isSaving }
            try await walk.mock.answer(server, on: .edit, how: .lost)
            try await walk.needFailedSave(
                try walk.words("mobile.composer.edit_maybe_saved"), keeps: text, "lost\(turned)")
            try await walk.shootWriting("saving-03-unsure\(turned)", holds: text)
        }
        try await walk.expectChanges(
            server, [.init(.update, own, text: text), .init(.update, own, text: text, done: false)])
        try await walk.expectServer(server, room.rid, [])
    }

    /// Whether the message is to be deleted, and whether the changes are thrown away.
    @MainActor
    func testQuestions() async throws {
        let (walk, server) = try await Walk.inTalk(self, room)
        try await begin(walk, room.line("own-last"), holds: Self.last)
        // A tap into the field would leave the cursor within the text.
        try await walk.emptyField()
        try await walk.closeKeyboardByButton()
        try await walk.tapSave()
        try await walk.needAlert("room_composer.delete.title")
        try await walk.needYes("room_composer.delete.confirm")
        try await both(walk) { turned in try await walk.shoot("delete\(turned)") }
        try await walk.answerInSight("room_composer.cancel")
        XCTAssertTrue(walk.isEditing, "the edit goes with \"Cancel\"")

        try await walk.openField()
        try await walk.write(Self.more)
        try await walk.closeKeyboardByButton()
        try await walk.touch(walk.button("edit.cancel"), "edit.cancel")
        try await walk.needDiscardQuestion()
        try await walk.needYes("mobile.composer.discard_edit")
        try await both(walk) { turned in try await walk.shoot("discard\(turned)") }
        try await walk.answerInSight("mobile.composer.keep_editing")
        XCTAssertTrue(walk.isEditing, "the edit goes with the answer to keep it")
        try await walk.expectChanges(server, [])
    }
}

extension Walk {
    /// All of the edit's bar is in sight.
    func expectWholeBar(_ name: String, file: StaticString = #filePath, line: UInt = #line) throws {
        let (place, page) = (element("edit.words").frame, try XCTUnwrap(frame.writing))
        XCTAssertTrue(
            place.minY >= page.composer[0] - 1 && place.maxY <= field.frame.minY + 1,
            "\(name): the bar at \(place), the composer at \(page.composer)", file: file, line: line)
    }
}

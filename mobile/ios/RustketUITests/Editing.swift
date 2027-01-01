import XCTest

/// The steps around the edit of a message: its bar, the button "Save", the sentences over the field and the questions. No
/// failure holds a word of a message.
extension Walk {
    var isEditing: Bool { element("edit.words").exists }

    var save: XCUIElement { button("composer.send") }

    /// "Edit" in the menu of a message, until one can type: `text` stands in the field, with the keyboard open.
    func edit(_ line: String, holds text: String) async throws {
        try await change(line, .edit)
        try await needEdit(text)
        try await needWritable()
    }

    /// The keyboard has come for an edit, and the page rests over it.
    func needWritable() async throws {
        try await need("the keyboard does not come for an edit") {
            keyboard != nil && frames?.last?.writing?.isFirstResponder != false
        }
        typedInto = "composer.field"
        try await needPageRest()
    }

    /// The field, its bar and its button belong to an edit. `start`: how the message began, as the bar has it.
    func needEdit(
        _ text: String, start: String? = nil, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        try await need(element("edit.words"), "edit.words")
        try await need("the field does not hold the text of the edit") { typed == text }
        let title = try words("room_composer.editing")
        let said = element("edit.words").label
        XCTAssertTrue(said.hasPrefix(title), "the bar does not say what it is", file: file, line: line)
        if let start { XCTAssertTrue(said.contains(start), "the bar tells another message", file: file, line: line) }
        XCTAssertEqual(field.label, title, "the field's name", file: file, line: line)
        XCTAssertEqual(save.label, try words("room_composer.save"), "the button's name", file: file, line: line)
        XCTAssertTrue(button("edit.cancel").exists, "no way to end the edit", file: file, line: line)
        XCTAssertEqual(bars, 0, "quotes beside an edit", file: file, line: line)
    }

    /// The field is the draft's again: `text`, and so many quotes over it.
    func needDraftBack(
        _ text: String, quotes: Int = 0, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        try await need("the edit does not end") { !isEditing }
        try await need("the field does not hold the draft") { typed == text }
        try await needBars(quotes)
        XCTAssertEqual(save.label, try words("room_composer.send"), "the button's name", file: file, line: line)
        XCTAssertFalse(element("composer.line").exists, "a sentence of the edit is left", file: file, line: line)
    }

    /// The tap on "Save", once the button takes one: it rests after each change of its meaning and each failure.
    func tapSave() async throws {
        try await need("\"Save\" stays off") { save.exists && save.isEnabled }
        try await touch(save, "composer.send")
    }

    /// The button waits, and says so.
    func needSaving() async throws {
        let saving = try words("mobile.settings.saving")
        try await need("nothing says that the edit is on its way") { save.value as? String == saving }
        XCTAssertFalse(save.isEnabled, "\"Save\" works while it is under way")
    }

    var isSaving: Bool {
        get throws { save.value as? String == (try words("mobile.settings.saving")) && !save.isEnabled }
    }

    /// The row has the text, and says that it was edited.
    func needEdited(_ id: String, _ text: String) async throws {
        let mark = try words("room_render.edited")
        try await need("\(id) does not show the new text with its mark") {
            let row = element("row.\(id)")
            return row.exists && row.label.contains(text) && row.label.contains(mark)
        }
    }

    /// Over the field, the text stays; the edit goes on.
    func needFailedSave(
        _ sentence: String, keeps text: String, _ what: String, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        try await need("\(what): another sentence than \"\(sentence)\"") {
            element("composer.line").exists && element("composer.line").label.hasPrefix(sentence)
        }
        XCTAssertTrue(typed == text, "\(what): the text does not stay", file: file, line: line)
        XCTAssertTrue(isEditing, "\(what): the edit has ended", file: file, line: line)
        XCTAssertFalse(element("message.text").exists, "\(what): it is said twice", file: file, line: line)
    }

    /// The question before a changed edit is thrown away.
    func needDiscardQuestion() async throws { try await needAlert("admin.unsaved_title") }

    /// `answer` at the largest text, where the question's answers are a list that goes on under its edge. XCTest takes the
    /// question for something in the way of an answer that is not whole in it, and dismisses it: so a finger goes to
    /// what is in sight of the answer.
    func answerInSight(_ key: String) async throws {
        let (question, answer) = (app.alerts.firstMatch, app.alerts.buttons[try words(key)].firstMatch)
        try await need(answer, "button \(key)")
        func place(_ point: CGPoint) -> XCUICoordinate {
            let corner = question.frame.origin
            return question.coordinate(withNormalizedOffset: .zero)
                .withOffset(CGVector(dx: point.x - corner.x, dy: point.y - corner.y))
        }
        for _ in 0..<10 {
            let sight = question.frame.intersection(app.windows.firstMatch.frame)
            let seen = answer.frame.intersection(sight.insetBy(dx: 0, dy: 8))
            if !seen.isNull, seen.height >= 44 {
                place(seen.center).tap()
                return try await needNoAlert()
            }
            place(CGPoint(x: sight.midX, y: sight.maxY - 24))
                .press(forDuration: 0.05, thenDragTo: place(CGPoint(x: sight.midX, y: sight.maxY - 104)))
        }
        throw Stuck(what: "the answer \(key) does not come in sight")
    }
}

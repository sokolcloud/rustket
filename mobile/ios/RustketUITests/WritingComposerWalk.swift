import XCTest

/// What stands in the composer of the page of `RUSTKET_UI_WRITING`, with the real keyboard. Light or dark and the text's
/// size are the simulator's, set from outside; `RUSTKET_LOOK` names them in the pictures.
@MainActor
final class WritingComposerWalk: WritingWalkCase {
    private var look: String { ProcessInfo.processInfo.environment["RUSTKET_LOOK"] ?? "look" }

    private func turn(_ to: UIDeviceOrientation) async throws {
        XCUIDevice.shared.orientation = to
        try await until("the phone is not turned") { (app.frame.width > app.frame.height) == to.isLandscape }
        try await rest()
    }

    private func element(_ id: String) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: id).firstMatch
    }

    /// Error and typing, waiting, no field, nothing: the newest message stays on the composer.
    private func lines(_ name: String) async throws {
        for state in ["error", "waits", "kept", "none"] {
            let mark = frames.mark
            app.buttons["writing.line"].tap()
            // On a turned phone the largest text leaves room for field and buttons alone above the keyboard.
            let hasRoom = !(name.contains("largest") && name.hasSuffix("landscape-open")) || state == "kept"
            let isThere = state != "none" && hasRoom
            try await until("\(name) \(state): the line") { element("composer.line").exists == isThere }
            try await rest()
            let page = try writing()
            shoot("\(name)-\(state)")
            let hole =
                frames.since(mark).filter { $0.lines?.isEmpty == false }.compactMap { $0.writing?.hole }.max() ?? 0
            say("\(name) \(state): composer \(page.composer), keyboard \(page.keyboard), empty \(hole)")
            XCTAssertLessThanOrEqual(hole, 1, "\(name) \(state): an empty place")
            XCTAssertEqual(send.exists, state != "kept", "\(name) \(state)")
            XCTAssertEqual(field.exists, state != "kept", "\(name) \(state)")
            XCTAssertEqual(element("composer.kept").exists, state == "kept", "\(name) \(state)")
            if state != "kept" { XCTAssertEqual(send.isEnabled, state != "waits", "\(name) \(state)") }
        }
    }

    func testLines() async throws {
        for host in ["uikit", "swiftui"] {
            for isWide in [false, true] {
                let name = "\(look)-\(host)-\(isWide ? "landscape" : "portrait")"
                try await open(host)
                if isWide { try await turn(.landscapeLeft) }
                shoot("\(name)-closed-empty")
                try await openKeyboard()
                shoot("\(name)-open-empty")
                field.typeText("Some words of mine")
                // Without a field the keyboard goes, and it does not come back by itself.
                try await lines("\(name)-open")
                XCTAssertFalse(try writing().isFirstResponder)
                app.buttons["writing.middle"].tap()
                try await rest()
                XCTAssertTrue(element("button.newest").isHittable)
                shoot("\(name)-newest")
                element("button.newest").tap()
                try await until("the button stays") { !element("button.newest").exists }
                try await lines("\(name)-closed")
                if isWide { try await turn(.portrait) }
            }
        }
    }

    /// The list goes and another one comes: the field knows nothing of it.
    func testTheListGoesAndComes() async throws {
        for host in ["uikit", "swiftui"] {
            try await open(host)
            for isOpen in [false, true] {
                if isOpen {
                    try await openKeyboard()
                    field.typeText("Some words")
                }
                try await rest()
                let before = try writing()
                let words = text
                let mark = frames.mark
                app.buttons["writing.list"].tap()
                try await until("the list stays") { !app.collectionViews["timeline"].exists }
                shoot("\(look)-\(host)-no-list-\(isOpen ? "open" : "closed")")
                app.buttons["writing.list"].tap()
                try await until("no list") { app.collectionViews["timeline"].exists }
                try await rest()
                let after = try writing()
                let seen = frames.since(mark).compactMap(\.writing)
                say("\(host), keyboard \(isOpen): composer in \(Set(seen.map(\.composer)).count) place(s)")
                XCTAssertEqual(Set(seen.map(\.composer)), [before.composer], "the composer moves")
                XCTAssertEqual(after.selected, before.selected)
                XCTAssertEqual(after.isFirstResponder, isOpen)
                XCTAssertTrue(seen.allSatisfy { $0.isFirstResponder == isOpen }, "the keyboard goes")
                XCTAssertTrue(text == words)
                if isOpen { field.typeText(" more") }
            }
        }
    }
}

import RustketCore
import XCTest

@testable import RustketKit

private typealias P = PeopleRecords

/// The sheet of a report: sent once, and its text goes nowhere else.
@MainActor
final class ReportModelTests: PeopleTestCase {
    private func opened(_ text: String = "secret words") throws -> ReportModel {
        app.report(message: "m", in: model)
        let report = try XCTUnwrap(people.report)
        report.edit(text)
        return report
    }

    func testAMessagesReportGoesByTheRoomOnceAndClosesTheSheet() async throws {
        let gate = Gate()
        room.people.onReport { await gate.pass() }
        let report = try opened("")
        XCTAssertEqual(report.title, L10n.room_timeline_report_title)
        XCTAssertFalse(report.maySend)
        report.send()
        report.edit(" \n ")
        XCTAssertFalse(report.maySend)
        report.edit("secret words")
        XCTAssertTrue(report.maySend)
        report.send()
        report.send()
        XCTAssertTrue(report.isSending)
        XCTAssertFalse(report.maySend)
        report.edit("other words")
        XCTAssertTrue(report.text == "secret words", "the field takes nothing now")
        people.dismiss(report.number)
        XCTAssertNotNil(people.report, "nor can it be closed")
        app.openCard(ofAuthor: "u-bob", in: model)
        XCTAssertNil(people.card)
        gate.open()
        let sentence = try await told()
        XCTAssertEqual(sentence, L10n.room_timeline_reported)
        XCTAssertNil(people.over)
        XCTAssertTrue(report.text.isEmpty)
        XCTAssertEqual(room.people.deeds, [.reportMessage("m")])
        XCTAssertTrue(room.people.texts == ["secret words"])
        XCTAssertEqual(asked.deeds, [])
        try await settled()
        XCTAssertNil(app.messages.current, "told once")
    }

    func testTheAuthorOfAMessageAndThePersonOfACard() async throws {
        app.report(authorOf: "m", in: model)
        var report = try XCTUnwrap(people.report)
        XCTAssertEqual(report.body, L10n.moderation_report_user_body)
        XCTAssertEqual(report.title, L10n.moderation_report_user_title(user: "leo"), "the author's name")
        report.edit("words")
        report.send()
        var sentence = try await told()
        XCTAssertEqual(sentence, L10n.moderation_user_reported)
        XCTAssertEqual(room.people.deeds, [.reportAuthor("m")])
        let card = try await shown(P.card(canReport: true))
        app.report(from: card)
        report = try XCTUnwrap(people.report)
        XCTAssertNil(people.card, "in its place")
        XCTAssertEqual(report.title, L10n.moderation_report_user_title(user: "bob"))
        report.edit("words")
        report.send()
        sentence = try await told()
        XCTAssertEqual(sentence, L10n.moderation_user_reported)
        XCTAssertEqual(asked.deeds, [.reportUser("u-bob")])
        let other = try await shown(P.card())
        app.report(from: other)
        XCTAssertNil(people.report, "not offered")
        app.report(from: card)
        XCTAssertNil(people.report, "of a card that has gone")
    }

    func testAnEndThatIsNoneKeepsTheSheetAndTheText() async throws {
        let ends: [(any Error, LocalizedText, Bool)] = [
            (FfiError.NotConnected, L10n.mobile_report_not_connected, false),
            (FfiError.InvalidArgument(reason: "x"), L10n.mobile_report_in_flight, false),
            (FfiError.Timeout, L10n.mobile_report_maybe_sent, true),
            (NoFfiError(), L10n.mobile_report_maybe_sent, true),
        ]
        let report = try opened()
        var heard: [LocalizedText] = []
        report.seen { heard.append($0) }
        for (index, (error, sentence, isUnsure)) in ends.enumerated() {
            room.people.onReport { throw error }
            report.send()
            XCTAssertNil(report.said)
            try await waitUntil("ended") { !report.isSending }
            XCTAssertEqual(report.said, ReportLine(text: sentence, isUnsure: isUnsure))
            XCTAssertTrue(report.text == "secret words")
            XCTAssertTrue(people.report === report)
            try await settled()
            XCTAssertEqual(room.people.deeds.count, index + 1, "nothing is sent by itself")
        }
        XCTAssertEqual(heard, ends.map(\.1))
        XCTAssertNil(app.messages.current)
        people.dismiss(report.number)
        XCTAssertNil(people.over)
        XCTAssertTrue(report.text.isEmpty)
        failures = ends.count
    }

    /// Its page goes, and its end is told once: the text is not kept, and nothing says so.
    func testASheetThatGoesWhileItsReportIsOnItsWay() async throws {
        for (what, way) in leaves {
            for error: FfiError? in [nil, .NotConnected, .Timeout] {
                let gate = Gate()
                let handle = try XCTUnwrap(room)
                handle.people.onReport {
                    await gate.pass()
                    if let error { throw error }
                }
                let report = try opened()
                report.send()
                way()
                XCTAssertNil(people.over, what)
                XCTAssertTrue(report.text.isEmpty, what)
                gate.open()
                let sentence = try await told(what)
                let end = ReportRules.end(.message("m"), error, sendable: true)
                assert(sentence, is: end.later, onTop: false, what)
                XCTAssertTrue(handle.people.texts == ["secret words"], what)
                try await settled()
                XCTAssertNil(app.messages.current, what)
                if error != nil { failures += 1 }
                try await back()
            }
        }
    }

    func testTheSheetAndItsTextGoWithTheSession() async throws {
        let gate = Gate()
        room.people.onReport {
            await gate.pass()
            throw FfiError.NotSignedIn
        }
        let report = try opened()
        report.send()
        let state = Records.state(9, phase: .signedOut(reason: nil))
        a.set(state)
        try a.observer?.onState(state: state)
        try await waitUntil("signed out") { people.over == nil }
        XCTAssertTrue(report.text.isEmpty)
        gate.open()
        try await waitUntil("answered") { people.calls.count == 0 }
        try await settled()
        XCTAssertNil(app.messages.current)
        failures = log.lines.count
    }

    func testTheFieldTakesNoMoreThanTheMost() async throws {
        let report = try opened("")
        XCTAssertNil(report.edit(String(repeating: "x", count: 1899)))
        XCTAssertNil(report.left)
        XCTAssertNil(report.edit(String(repeating: "x", count: 1950)))
        XCTAssertEqual(report.left, 50)
        XCTAssertEqual(report.edit(String(repeating: "x", count: 2100)), 2000)
        XCTAssertEqual(report.left, 0)
        XCTAssertEqual(report.text.unicodeScalars.count, 2000)
        XCTAssertTrue(report.maySend)
    }

    /// The model has the word only once it is done: until then the button and the sheet go by the field's own report.
    func testAWordThatIsBeingComposedCounts() async throws {
        let report = try opened("")
        XCTAssertTrue(report.mayGo && !report.maySend)
        report.isComposing = true
        XCTAssertTrue(!report.mayGo && report.maySend)
        report.send()
        XCTAssertFalse(report.isSending, "a text without a word")
        report.isComposing = false
        XCTAssertTrue(report.mayGo && !report.maySend)
        report.edit(" ")
        XCTAssertFalse(report.mayGo || report.maySend)
        report.edit("words")
        XCTAssertTrue(!report.mayGo && report.maySend)
        report.isComposing = true
        people.dismiss(report.number)
        XCTAssertTrue(people.over == nil && !report.isComposing, "\"Cancel\" takes it away all the same")
    }

    func testNothingOfAReportIsPrintedOrKept() async throws {
        let report = try opened()
        var printed = ""
        let values: [Any] = [
            report, people, people.over as Any, app as Any, app.accounts[0], ReportAbout.person("u", name: "Bob"),
        ]
        for value in values {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertFalse(printed.contains("secret words") || printed.contains("Bob"))
        XCTAssertTrue(model.writing.composer.text.isEmpty)
    }

    func testNoWayFromBeforeTakesAReportThatIsWritten() async throws {
        try await assertNoWayTakesIt {
            _ = try opened()
            return try XCTUnwrap(people.over)
        }
    }

    /// Only the page on top takes it along, not a room under that one.
    func testARoomUnderneathThatGoesTakesNoReport() async throws {
        for isHidden in [false, true] {
            app.navigator.path = HomePath(server: "a", places: [.room(rid: "general"), .room(rid: "random")])
            let random = try XCTUnwrap(app.room("random"))
            try await waitUntil("open") { random.phase == .open }
            app.report(message: "m", in: random)
            let report = try XCTUnwrap(people.report)
            report.edit("secret words")
            if isHidden {
                let next = list(50, "random")
                a.set(next)
                try a.observer?.onRoomList(list: next)
            } else {
                app.leaveGoneRoom("general", of: "a", hasEnded: true)
            }
            try await waitUntil("gone") { app.places == [.room(rid: "random")] }
            XCTAssertTrue(app.room("random") === random)
            XCTAssertTrue(people.report === report)
            XCTAssertTrue(report.text == "secret words")
            app.leaveGoneRoom("random", of: "a", hasEnded: true)
            XCTAssertNil(people.over, "its own room")
            XCTAssertTrue(report.text.isEmpty)
            if !isHidden { try await back() }
        }
    }

    func testTheReportOfAPersonNamesTheRoomOfTheCard() async throws {
        let gate = Gate()
        asked.onReport { await gate.pass() }
        app.report(from: try await shown(P.card(canReport: true)))
        people.report?.edit("secret words")
        people.report?.send()
        leave()
        gate.open()
        let sentence = try await told()
        assert(sentence, is: L10n.moderation_user_reported, onTop: false, "later")
    }

    /// It is sent while the sign-out is asked for, which is then refused.
    func testTheEndOfAReportUnderASignOutThatIsRefused() async throws {
        let (gate, leaving) = (Gate(), Gate())
        room.people.onReport { await gate.pass() }
        try opened().send()
        a.onLogout {
            await leaving.pass()
            throw FfiError.NotConnected
        }
        let task = Task { await app.accounts[0].signOut() }
        try await waitUntil("gone") { people.over == nil }
        gate.open()
        try await waitUntil("ended") { people.calls.count == 0 }
        try await settled()
        XCTAssertNil(app.messages.current)
        leaving.open()
        _ = await task.value
        let message = try XCTUnwrap(app.messages.current)
        XCTAssertEqual(message.text, L10n.room_timeline_reported)
        app.messages.close(message.id)
        // Then why the sign-out was not confirmed.
        try await waitUntil("the second one") { app.messages.current != nil }
        failures = log.lines.count
    }

    func testTheAppsEndWaitsForAnActionAndAReport() async throws {
        let gate = Gate()
        room.people.onMember { _ in await gate.pass() }
        room.people.onReport { await gate.pass() }
        try await shown(P.card(member: P.everything)).choose(.ignore)
        try opened().send()
        try await waitUntil("asked") { room.people.deeds.count == 2 }
        try await assertTheEndWaits(gate)
    }
}

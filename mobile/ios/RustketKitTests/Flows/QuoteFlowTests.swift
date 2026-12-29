import RustketCore
import XCTest

@testable import RustketKit

/// Messages that quote others, against the core and the mock server. A page has 50 messages: "demo-long" shows
/// h351 to h400 when it opens. Every fortieth from h020 on is a system line, which nobody quotes.
@MainActor
final class QuoteFlowTests: WritingFlowTestCase {
    private static let long = "demo-long"

    private func h(_ number: Int) -> String { "demo-long-h\(number)" }

    private var disk: HeldFiles { phone.texts }

    private var quotes: [String] { composer.quotes.map(\.id) }

    /// The text and the quotes stand there, and nothing is under way.
    private func stands(_ text: String, _ ids: [String], line: UInt = #line) {
        field.update()
        XCTAssertTrue(field.shown == text, "the field", line: line)
        XCTAssertEqual(quotes, ids, line: line)
    }

    /// The server's own word of the message: its one copy, and what it quotes.
    private func stored(_ text: String, _ ids: [String], in rid: String = long, line: UInt = #line) async throws {
        let all = try await mock.history(rid).filter { $0.msg.hasSuffix(text) }
        XCTAssertEqual(all.count, 1, line: line)
        XCTAssertEqual(all.first?.quoted, ids, line: line)
    }

    /// The room has heard of it, a moment after the core has told it.
    private func deleted(_ id: String) async throws {
        try await waitUntil("deleted", timeout: 30) {
            room.newest.map { !$0.rows.contains { $0.id == id && $0.body != .removed } } ?? false
        }
    }

    private func nothingSent(line: UInt = #line) async throws {
        let sent = try await mock.sent().count
        XCTAssertEqual(sent, 0, line: line)
    }

    /// A new process with this draft in the long room, which it opens.
    private func startAgain(with ids: [String], _ text: String = "", opens: Bool = true) async throws {
        let (id, user) = (account.id, try XCTUnwrap(account.state.me?.userId))
        try await needSaved()
        disk.die()
        (room, field) = (nil, nil)
        try await background()
        account = nil
        try await phone.stop()
        let texts = KeptTexts(
            user: user,
            drafts: [Chat(rid: Self.long): .init(text: text, quotes: ids.map { .init(id: $0, at: nil) }, at: 1)])
        try texts.encoded()?.write(to: phone.dirs.texts.appendingPathComponent("\(id).json"))
        try await phone.start()
        account = try XCTUnwrap(phone.app.accounts.first)
        try await live()
        if opens {
            try await openRoom(Self.long)
            try await waitUntil("the draft", timeout: 30) { quotes == ids }
        }
    }

    /// "Send" was tapped for a quote of h299, and the server holds the page.
    private func loading(_ text: String) async throws {
        try await start()
        try await startAgain(with: [h(299)])
        try await mock.answer(.history, .hold)
        write(text)
        XCTAssertEqual(composer.state, .loading)
        XCTAssertEqual(composer.note, L10n.mobile_composer_quote_loading)
        stands(text, [h(299)])
    }

    /// The page comes after all, and nothing goes out by it.
    private func pageComes() async throws {
        try await mock.answer(.history, .ok)
        try await quietWindow(1)
        try await nothingSent()
    }

    // 25

    func testTheServerHasTheQuotesInTheirOrder() async throws {
        try await enterRoom(Self.long)
        XCTAssertEqual(room.quote(h(390)), .added)
        XCTAssertNotNil(composer.quotes.first?.words?.excerpt)
        write("Noted")
        let one = try await row("Noted", .sent)
        try await stored("Noted", [h(390)])
        try await ready()
        XCTAssertEqual(room.quote(h(395)), .added)
        XCTAssertEqual(room.quote(h(381)), .added)
        // One of the person's own quotes others itself.
        XCTAssertEqual(room.quote(one), .added)
        write("And these")
        try await row("And these", .sent)
        try await stored("And these", [h(395), h(381), one])
        XCTAssertEqual(quotes, [])
    }

    // 26

    func testAMessageThatIsDeletedBeforeTheSend() async throws {
        try await enterRoom(Self.long)
        for number in [390, 391] { XCTAssertEqual(room.quote(h(number)), .added) }
        try await mock.delete(h(390), in: Self.long)
        try await deleted(h(390))
        let before = try await mock.requests().filter { $0.path.contains("istory") }.count
        write("Too late")
        try await waitUntil("said", timeout: 30) { composer.error != nil }
        XCTAssertEqual(composer.error, L10n.mobile_composer_quote_unavailable)
        XCTAssertEqual(composer.gone, [h(390)])
        stands("Too late", [h(390), h(391)])
        let after = try await mock.requests().filter { $0.path.contains("istory") }.count
        XCTAssertEqual(after, before, "no page can bring it")
        try await nothingSent()
        composer.removeQuote(h(390))
        XCTAssertNil(composer.error)
        try await ready()
        field.send()
        try await row("Too late", .sent)
        try await stored("Too late", [h(391)])
        phone.expectedLog = ["message not taken: invalidArgument"]
    }

    // 27

    func testAfterANewStartItsPageIsLoadedFirst() async throws {
        try await start()
        try await startAgain(with: [h(299)], "Long ago")
        XCTAssertNil(composer.quotes.first?.words)
        field.send()
        XCTAssertEqual(composer.state, .loading)
        try await row("Long ago", .sent)
        try await stored("Long ago", [h(299)])
        stands("", [])
        XCTAssertEqual(time.started, time.ended.count)
    }

    func testAServerThatWantsPatienceIsWaitedFor() async throws {
        try await start()
        try await startAgain(with: [h(200)])
        try await mock.answer(.history, .limit)
        write("Longer ago")
        try await row("Longer ago", .sent)
        try await stored("Longer ago", [h(200)])
        phone.expectedLog = ["older messages not loaded: rateLimited"]
    }

    func testAPageThatFails() async throws {
        try await start()
        try await startAgain(with: [h(299)])
        try await mock.answer(.history, .error)
        write("Once more")
        try await waitUntil("said", timeout: 30) { composer.error != nil }
        XCTAssertEqual(composer.error, L10n.mobile_composer_quote_not_loaded)
        stands("Once more", [h(299)])
        try await nothingSent()
        try await mock.answer(.history, .ok)
        try await ready()
        field.send()
        try await row("Once more", .sent)
        try await stored("Once more", [h(299)])
        phone.expectedLog = ["older messages not loaded: server"]
    }

    func testCancelWhileThePageIsOnItsWay() async throws {
        try await loading("Never mind that")
        composer.stopLoading()
        XCTAssertNotEqual(composer.state, .loading)
        XCTAssertNil(composer.note)
        try await pageComes()
        stands("Never mind that", [h(299)])
        try await ready()
        field.send()
        try await row("Never mind that", .sent)
        try await stored("Never mind that", [h(299)])
    }

    func testALetterWhileThePageIsOnItsWay() async throws {
        try await loading("Not done")
        type(" yet")
        XCTAssertNotEqual(composer.state, .loading)
        try await pageComes()
        stands("Not done yet", [h(299)])
    }

    func testBackWhileThePageIsOnItsWay() async throws {
        try await loading("Off already")
        leave()
        try await said(L10n.mobile_room_left_not_sent(room: try XCTUnwrap(rooms.shown.row(Self.long)?.name)))
        try await waitRow("marked", Self.long) { $0.hasDraft }
        try await pageComes()
        try await openRoom(Self.long)
        stands("Off already", [h(299)])
    }

    func testTheRoomIsEncryptedWhileThePageIsOnItsWay() async throws {
        try await loading("Between us")
        try await mock.state(Self.long, .encrypted, true)
        try await waitUntil("it ends", timeout: 30) { composer.state != .loading }
        try await pageComes()
        XCTAssertTrue(composer.text == "Between us")
        XCTAssertEqual(quotes, [h(299)])
        try await waitUntil("no file", timeout: 30) { disk.names.isEmpty }
    }

    /// What is found then is a draft: nothing may have gone out.
    func testTheProcessEndsWhileThePageIsOnItsWay() async throws {
        try await loading("Cut off here")
        try await waitUntil("on the disk", timeout: 30) { disk.holds("Cut off here") }
        let id = account.id
        disk.die()
        (room, field) = (nil, nil)
        let kept = try KeptTexts(decoding: Data(contentsOf: phone.dirs.texts.appendingPathComponent("\(id).json")))
        XCTAssertTrue(kept.messages.isEmpty)
        try await background()
        account = nil
        try await phone.stop()
        // Not before: a process that has ended does not get its page and send.
        try await mock.answer(.history, .ok)
        try await phone.start()
        account = try XCTUnwrap(phone.app.accounts.first)
        try await live()
        try await openRoom(Self.long)
        try await waitUntil("the draft", timeout: 30) { composer.text == "Cut off here" }
        stands("Cut off here", [h(299)])
        XCTAssertNil(composer.note)
        try await nothingSent()
    }

    /// Nobody is told that a quote is gone because the room is not loaded yet.
    func testSendBeforeTheFirstPage() async throws {
        try await start()
        try await startAgain(with: [h(390)], opens: false)
        try await mock.answer(.history, .hold)
        phone.app.open(.room(rid: Self.long))
        room = try XCTUnwrap(phone.app.room(Self.long))
        room.draw(in: Records.setting())
        field = FakeField(composer)
        try await waitUntil("the room", timeout: 30) {
            room.phase == .open && quotes == [h(390)] && composer.state == .ready
        }
        write("Quick one")
        // One that an earlier process has saved is there already.
        if now?.rows.contains(where: { $0.id == h(390) }) != true {
            XCTAssertEqual(composer.state, .loading)
            try await quietWindow(0.5)
            try await nothingSent()
        }
        try await mock.answer(.history, .ok)
        try await row("Quick one", .sent)
        try await stored("Quick one", [h(390)])
    }

    // 28

    func testTheTwentyFirst() async throws {
        try await enterRoom(Self.long)
        for number in 0..<20 { XCTAssertEqual(room.quote(h(400 - number)), .added) }
        XCTAssertEqual(room.quote(h(370)), .full)
        try await said(L10n.mobile_composer_quote_limit(count: 20))
        write("All of them")
        try await row("All of them", .sent)
        try await stored("All of them", (0..<20).map { h(400 - $0) })
    }

    // 29

    func testAMessageThatIsDeletedUnderTheMenu() async throws {
        try await enterRoom(Self.long)
        room.reading.menu(isOpen: true)
        // The menu keeps it.
        let at = try XCTUnwrap(now?.rows.first { $0.id == h(390) }?.tsMs)
        try await mock.delete(h(390), in: Self.long)
        try await deleted(h(390))
        XCTAssertNil(room.quote(h(390), atMs: at))
        try await said(L10n.mobile_refusal_message_gone)
        XCTAssertNil(room.copy(h(390), atMs: at))
        try await said(L10n.mobile_refusal_message_gone)
        room.reading.menu(isOpen: false)
        XCTAssertEqual(quotes, [])
        XCTAssertNotNil(room.copy(h(391)))
    }

    // 30

    func testARetrySendsTheSameQuotes() async throws {
        try await enterRoom(Self.long)
        for number in [390, 381] { XCTAssertEqual(room.quote(h(number)), .added) }
        try await mock.answer(.send, .refused)
        write("Said twice")
        let id = try await row("Said twice", .notSent)
        XCTAssertEqual(quotes, [])
        try await mock.answer(.send, .ok)
        room.writing.retry(id)
        try await row("Said twice", .sent)
        try await stored("Said twice", [h(390), h(381)])
        let sent = try await mock.sent()
        XCTAssertEqual(sent.count, 2)
        XCTAssertEqual(Set(sent.map(\.text)).count, 1)
    }

    // 31

    func testTheLinksCountForTheLength() async throws {
        try await start()
        try await mock.longest(200)
        try await startAgain(with: [])
        for number in [390, 381, 370] { XCTAssertEqual(room.quote(h(number)), .added) }
        write("Short enough")
        try await waitUntil("said", timeout: 30) { composer.error != nil }
        XCTAssertEqual(composer.error, L10n.mobile_composer_too_long_quotes(count: 200))
        stands("Short enough", [390, 381, 370].map(h))
        try await nothingSent()
        phone.expectedLog = ["message not taken: messageTooLong"]
    }
}

import RustketCore
import XCTest

@testable import RustketKit

/// A composer whose message quotes others: a text and its quotes stand in one place, and go out once. No failure prints
/// a text.
@MainActor
final class QuotedMessageTests: XCTestCase {
    private let log = FakeLog()
    private let keeper = Keeper()

    /// Notes what the store is told.
    private final class Keeper: ComposerKeeper {
        var took: [Written] = []
        func changed() {}
        func took(_ message: Written) -> Int? {
            took.append(message)
            return nil
        }
        func newId(_ number: Int) -> String? { nil }
        func noted(_ number: Int, _ id: String, in room: TimelineSnapshot) {}
        func returned(_ number: Int) {}
    }

    private func composer(_ out: FakeOut) -> ComposerModel {
        let model = ComposerModel(log: { [log] in log.write($0) })
        model.keeper = keeper
        model.open(out)
        return model
    }

    private static func rich(_ id: String) -> MessageRow { Records.message(id, body: RowRecords.plain("hello")) }

    private func quote(_ id: String, _ at: Int64? = nil) -> Quote { Quote(id: id, atMs: at, words: nil) }

    /// The messages "a" and "b" are there, and older ones.
    private func out(_ rows: [String] = ["a", "b"], more: Bool = true, version: UInt64 = 1) -> FakeOut {
        FakeOut(Records.timeline(rows.map(Self.rich), more: more, version: version))
    }

    private func has(_ model: ComposerModel, _ text: String, _ quotes: [String], line: UInt = #line) {
        XCTAssertTrue(model.text == text, "the text", line: line)
        XCTAssertEqual(model.quotes.map(\.id), quotes, line: line)
    }

    // Choosing

    func testEachMessageIsChosenOnceAndTwentyAtMost() async throws {
        let out = out((0..<30).map { "q\($0)" })
        let model = composer(out)
        XCTAssertEqual(model.choose(quote("q0")), .added)
        XCTAssertEqual(model.choose(quote("q0")), .there)
        for number in 1..<15 { XCTAssertEqual(model.choose(quote("q\(number)")), .added) }
        let gate = Gate()
        out.room.onSend { _ in
            await gate.pass()
            throw FfiError.MessageTooLong(max: 5)
        }
        let field = FakeField(model)
        field.type("hello")
        field.send()
        has(model, "", [])
        // Those on their way count: they may come back.
        XCTAssertEqual(model.choose(quote("q3")), .added)
        for number in 15..<20 { XCTAssertEqual(model.choose(quote("q\(number)")), .added) }
        XCTAssertEqual(model.choose(quote("q20")), .full)
        gate.open()
        try await waitUntil("back") { model.state == .ready }
        has(model, "hello", (0..<20).map { "q\($0)" })
        XCTAssertEqual(model.choose(quote("q20")), .full)
        model.removeQuote("q0")
        XCTAssertEqual(model.choose(quote("q20")), .added)
        model.drop()
        has(model, "", [])
        XCTAssertNil(model.choose(quote("q1")))
    }

    // Handing over

    func testAMessageGoesOutWithItsQuotesInTheirOrder() async throws {
        let out = out()
        let model = composer(out)
        let field = FakeField(model)
        for id in ["b", "a"] { _ = model.choose(quote(id)) }
        field.send()
        has(model, "", ["b", "a"])
        XCTAssertEqual(out.room.count("send"), 0, "quotes alone are no message")
        field.type("hello")
        field.send()
        has(model, "", [])
        try await waitUntil("sent") { model.sent == 1 }
        XCTAssertEqual(out.room.quotes, [["b", "a"]])
        XCTAssertEqual(out.loads, [])
        XCTAssertEqual(keeper.took.map { $0.quotes.map(\.id) }, [["b", "a"]])
    }

    func testARefusedMessageComesBackBeforeWhatWasChosenSince() async throws {
        let out = out(["a", "b", "c"])
        let model = composer(out)
        let field = FakeField(model)
        out.room.limit(3)
        let gate = Gate()
        out.room.onSend { _ in await gate.pass() }
        for id in ["b", "a"] { _ = model.choose(quote(id)) }
        field.type("hello")
        field.send()
        for id in ["c", "a"] { _ = model.choose(quote(id)) }
        field.type("more")
        gate.open()
        try await waitUntil("back") { model.state == .ready }
        has(model, "hello\nmore", ["b", "a", "c"])
        XCTAssertEqual(model.error, L10n.mobile_composer_too_long_quotes(count: 3))
        model.removeQuote("c")
        XCTAssertNil(model.error)
    }

    /// The facade refuses the whole message, and the one that is not there any more has its mark.
    func testAMessageThatWasDeletedIsNotLookedFor() async throws {
        let out = FakeOut(
            Records.timeline([Self.rich("a"), Records.message("b", body: .removed)], more: true, from: 5))
        let model = composer(out)
        let field = FakeField(model)
        for one in [quote("a"), quote("b"), quote("later", 9), quote("above", 1)] { _ = model.choose(one) }
        field.type("hello")
        field.send()
        try await waitUntil("back") { model.failures == 1 }
        has(model, "hello", ["a", "b", "later", "above"])
        XCTAssertEqual(model.error, L10n.mobile_composer_quote_unavailable)
        XCTAssertEqual(model.gone, ["b", "later"])
        XCTAssertEqual(out.loads, [])
        for id in ["b", "later"] { model.removeQuote(id) }
        XCTAssertEqual(model.gone, [])
        XCTAssertNil(model.error)
    }

    func testNothingGoesOutThatWasNotSeen() async throws {
        let out = out()
        let model = composer(out)
        let field = FakeField(model)
        for id in ["a", "b"] { _ = model.choose(quote(id)) }
        for bars in [[], ["a"], ["b", "a"], ["a", "b", "c"]] {
            field.bars = bars
            field.type("x")
            field.send()
            XCTAssertEqual(model.state, .ready)
        }
        has(model, "xxxx", ["a", "b"])
        XCTAssertTrue(field.shown == "xxxx")
        try await quietWindow(0.05)
        XCTAssertEqual(out.room.count("send"), 0)
        field.bars = nil
        field.send()
        try await waitUntil("sent") { model.sent == 1 }
    }

    /// Quotes without a text come back too.
    func testWhatTheStoreGivesStandsInFront() async {
        let model = composer(out())
        _ = model.choose(quote("b"))
        model.restore(Written(text: "", quotes: [quote("a")]))
        has(model, "", ["a", "b"])
        model.returns(Written(text: "hello", quotes: [quote("c")]), isCertain: true)
        has(model, "hello", ["c", "a", "b"])
    }

    /// A bar without words gets them once its message is there, and one that has them keeps them.
    func testBarsGetTheirWords() async {
        let model = composer(out())
        var there: [String: QuoteWords] = [:]
        _ = model.choose(Quote(id: "a", atMs: nil, words: QuoteWords(author: "Bob", excerpt: "before")))
        for id in ["b", "c"] { _ = model.choose(quote(id)) }
        there = [
            "a": QuoteWords(author: "Bob", excerpt: "now"), "b": QuoteWords(author: "Priya", excerpt: "hello"),
            "c": QuoteWords(author: "Sam", excerpt: nil),
        ]
        model.look { there[$0] }
        XCTAssertTrue(model.quotes.map { $0.words?.excerpt } == ["before", "hello", nil])
        // It was collapsed.
        there["c"] = QuoteWords(author: "Sam", excerpt: "shown")
        model.look { there[$0] }
        XCTAssertTrue(model.quotes[2].words?.excerpt == "shown")
        model.restore(Written(text: "", quotes: [quote("b")]))
        XCTAssertTrue(model.quotes[0].words?.author == "Priya")
    }

    // While older pages load

    /// The tap was made, and the page is asked for.
    private func loading(
        _ gate: Gate = Gate(), pages: [[String]] = [["z", "a", "b"]], more: Bool = true
    ) async throws -> (model: ComposerModel, field: FakeField, out: FakeOut) {
        let out = out()
        let model = composer(out)
        let field = FakeField(model)
        out.room.onOlder(
            pages.enumerated().map {
                Records.timeline($1.map(Self.rich), more: more, version: 10 + UInt64($0))
            }, at: gate)
        for id in ["b", "z"] { _ = model.choose(quote(id)) }
        field.type("hello")
        field.send()
        XCTAssertEqual(model.state, .loading)
        XCTAssertEqual(model.note, L10n.mobile_composer_quote_loading)
        XCTAssertFalse(model.canSend)
        has(model, "hello", ["b", "z"])
        XCTAssertTrue(field.shown == "hello")
        try await waitUntil("a page") { out.room.count("older") > 0 }
        XCTAssertTrue(keeper.took.isEmpty, "the store hears of it only when it goes")
        return (model, field, out)
    }

    func testItGoesOutOnceItsQuotesAreLoaded() async throws {
        let gate = Gate()
        let (model, field, out) = try await loading(gate, pages: [["y", "a", "b"], ["z", "y", "a", "b"]])
        // A second tap changes nothing.
        field.send()
        XCTAssertEqual(model.state, .loading)
        // That it is on no disk nobody sees now.
        model.isRefusedByDisk = true
        XCTAssertNotNil(model.keptNote)
        XCTAssertFalse(model.saysKept)
        gate.open()
        try await waitUntil("sent") { model.sent == 1 }
        XCTAssertEqual(out.room.count("older"), 2)
        XCTAssertTrue(out.room.texts == ["hello"])
        XCTAssertEqual(out.room.quotes, [["b", "z"]])
        field.update()
        XCTAssertTrue(field.shown == "")
        has(model, "", [])
        XCTAssertEqual(keeper.took.count, 1)
        XCTAssertEqual(out.ends.count, 1)
    }

    /// Whatever changes meanwhile: nothing goes out, also not later, and the text stands there once.
    func testWhateverChangesMeanwhileEndsIt() async throws {
        typealias Change = @MainActor (ComposerModel, FakeField, FakeOut) throws -> Void
        let changes: [(String, Change, String, [String])] = [
            ("cancel", { model, _, _ in model.stopLoading() }, "hello", ["b", "z"]),
            ("a letter", { _, field, _ in field.type("!") }, "hello!", ["b", "z"]),
            ("one letter less", { _, field, _ in field.deleteLast() }, "hell", ["b", "z"]),
            ("a word", { _, field, _ in field.compose("ni") }, "hello", ["b", "z"]),
            ("a quote less", { model, _, _ in model.removeQuote("b") }, "hello", ["z"]),
            (
                "a quote more", { model, _, _ in _ = model.choose(Quote(id: "a", atMs: nil, words: nil)) },
                "hello", ["b", "z", "a"]
            ),
            (
                "a message from before", { model, _, _ in model.returns("first", isCertain: true) }, "first\nhello",
                ["b", "z"]
            ),
            (
                "a file read late",
                { model, _, _ in model.restore(Written(text: "", quotes: [Quote(id: "a", atMs: nil, words: nil)])) },
                "hello", ["a", "b", "z"]
            ),
            (
                "the room is left",
                { model, _, out in
                    model.leave(out)
                    out.stopLoading()
                }, "hello", ["b", "z"]
            ),
            (
                "nobody can write",
                { model, _, out in
                    try out.become(Records.header(send: .readOnly))
                    model.saw(out.snapshot().header)
                }, "hello", ["b", "z"]
            ),
            ("signed out", { model, _, _ in model.drop() }, "", []),
        ]
        for (name, change, text, quotes) in changes {
            let gate = Gate()
            let (model, field, out) = try await loading(gate)
            try change(model, field, out)
            XCTAssertNotEqual(model.state, .loading, name)
            gate.open()
            try await waitUntil("its place, \(name)") { out.ends.count == 1 }
            try await quietWindow(0.05)
            XCTAssertEqual(out.room.count("send"), 0, name)
            XCTAssertTrue(model.text == text, name)
            XCTAssertEqual(model.quotes.map(\.id), quotes, name)
            XCTAssertTrue(keeper.took.isEmpty, name)
            guard case .cameBack(isCertain: true)? = out.ends.first else { return XCTFail(name) }
        }
    }

    /// Nobody has told of it but the room itself, once the pages are there.
    func testTheLineIsAskedAgainWhenThePagesAreThere() async throws {
        let gate = Gate()
        let (model, field, out) = try await loading(gate, pages: [])
        out.room.set(
            Records.timeline(
                ["z", "a", "b"].map(Self.rich), more: true, version: 30,
                send: .encryptionRequired(block: .waitingKeys), encrypted: true))
        gate.open()
        try await waitUntil("it ends") { model.state != .loading }
        try await quietWindow(0.05)
        XCTAssertEqual(out.room.count("send"), 0)
        has(model, "hello", ["b", "z"])
        XCTAssertTrue(field.shown == "hello")
        XCTAssertNil(model.error, "the line in place of the field says it")
        XCTAssertTrue(keeper.took.isEmpty, "the store does not hear of it")
    }

    func testAPageThatFailsIsSaidAndTheNextTapAsksAgain() async throws {
        let out = out()
        let model = composer(out)
        let field = FakeField(model)
        out.room.onOlder { throw FfiError.Network(reason: "x") }
        _ = model.choose(quote("z"))
        field.type("hello")
        field.send()
        try await waitUntil("said") { model.failures == 1 }
        XCTAssertEqual(model.error, L10n.mobile_composer_quote_not_loaded)
        XCTAssertEqual(model.gone, [])
        XCTAssertEqual(model.state, .ready)
        has(model, "hello", ["z"])
        out.room.onOlder([Records.timeline(["z", "a", "b"].map(Self.rich), version: 40)], at: Self.open())
        field.send()
        XCTAssertNil(model.error)
        try await waitUntil("sent") { model.sent == 1 }
        XCTAssertTrue(out.room.texts == ["hello"])
    }

    private static func open() -> Gate {
        let gate = Gate()
        gate.open()
        return gate
    }

    /// The server asks for patience once: the second question brings the page.
    func testALimitIsWaitedOut() async throws {
        let out = out()
        let model = composer(out)
        let field = FakeField(model)
        out.room.onOlder { throw FfiError.RateLimited(retryAfterMs: 2000) }
        _ = model.choose(quote("z"))
        field.type("hello")
        field.send()
        try await waitUntil("a wait") { out.clock.waits.count == 2 }
        XCTAssertEqual(model.state, .loading)
        out.room.onOlder([Records.timeline(["z", "a", "b"].map(Self.rich), version: 40)], at: Self.open())
        out.clock.advance(by: .seconds(15))
        try await waitUntil("sent") { model.sent == 1 }
        XCTAssertEqual(out.room.count("older"), 2)
    }

    func testNothingGoesOutAfterAMinute() async throws {
        let gate = Gate()
        let (model, _, out) = try await loading(gate)
        out.clock.advance(by: QuotePages.patience)
        try await waitUntil("said") { model.failures == 1 }
        XCTAssertEqual(model.error, L10n.mobile_composer_quote_not_loaded)
        gate.open()
        try await quietWindow(0.05)
        XCTAssertEqual(out.room.count("send"), 0)
        has(model, "hello", ["b", "z"])
    }

    /// The pages show that it is gone: the facade's own word comes at once.
    func testAPageThatShowsThatItIsGone() async throws {
        let gate = Gate()
        let (model, _, _) = try await loading(gate, pages: [["y", "a", "b"]], more: false)
        gate.open()
        try await waitUntil("said") { model.failures == 1 }
        XCTAssertEqual(model.error, L10n.mobile_composer_quote_unavailable)
        XCTAssertEqual(model.gone, ["z"])
        has(model, "hello", ["b", "z"])
    }

    // The pages alone

    func testAWayThatIsStoppedOrReplacedEndsOnce() async throws {
        let clock = ManualClock()
        var shown = Records.timeline([Self.rich("a")], loaded: false)
        var asked = 0
        let pages = QuotePages(
            clock: clock.model, timeline: { shown },
            page: {
                asked += 1
                shown = Records.timeline([Self.rich("a"), Self.rich("z")], version: 9)
                $0(.came(epoch: 1, version: 9))
            })
        var ends: [QuotePages.End] = []
        let first = Task { ends.append(await pages.load([quote("z")], since: shown)) }
        try await waitUntil("it waits") { clock.waits.count == 1 }
        let second = Task { ends.append(await pages.load([quote("z")], since: shown)) }
        await first.value
        XCTAssertEqual(ends, [.stopped])
        XCTAssertEqual(asked, 0, "not before the first page")
        shown = Records.timeline([Self.rich("a")], more: true, version: 2)
        pages.changed()
        await second.value
        XCTAssertEqual(ends, [.stopped, .loaded])
        XCTAssertEqual(asked, 1)
        pages.stop()
        pages.changed()
        // Nothing to ask for: at once.
        let end = await pages.load([quote("a")], since: shown)
        XCTAssertEqual(end, .loaded)
        try await waitUntil("no timer") { clock.waits.isEmpty }
    }

    func testALatePageIsTooLate() async throws {
        let clock = ManualClock()
        var shown = Records.timeline([Self.rich("a")], more: true)
        var answer: (@MainActor (UnreadJump.Page) -> Void)?
        // Without the timer, as when the app was suspended: only the clock has gone on.
        let pages = QuotePages(
            clock: ModelClock(now: { clock.now }, wait: { _ in try await Task.sleep(nanoseconds: .max / 2) }),
            timeline: { shown }, page: { answer = $0 })
        let way = Task { await pages.load([quote("z")], since: shown) }
        try await waitUntil("asked") { answer != nil }
        clock.advance(by: .seconds(61))
        shown = Records.timeline([Self.rich("z"), Self.rich("a")], version: 2)
        answer?(.came(epoch: 1, version: 2))
        let end = await way.value
        XCTAssertEqual(end, .failed)
    }
}

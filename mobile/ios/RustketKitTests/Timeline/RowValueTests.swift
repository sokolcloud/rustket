import Foundation
import RustketCore
import XCTest

@testable import RustketKit

private typealias R = RowRecords

final class RowValueTests: XCTestCase {
    private func face(_ row: MessageRow, _ context: RowContext = R.context(), starts: Bool = true) -> RowFace {
        RowValue(row, in: context).face(startsGroup: starts)
    }

    private func full() -> MessageRow {
        R.row(
            R.rich(R.block(.paragraph, R.span("text")), cut: true), edited: true,
            thread: ThreadSummary(replies: 1, lastReplyMs: nil, participants: [], following: .unknown, unread: nil),
            inThread: "", attachments: [R.image()], moreAttachments: 3, partHidden: true,
            reactions: [R.reaction("👍")], delivery: .failed(error: ErrorInfo(kind: .network, reason: nil)),
            encrypted: .decryptedPlaintextEdited)
    }

    func testThePartsStandInTheirOrder() throws {
        let first = face(full())
        XCTAssertEqual(
            first.names,
            [
                "inThread", "header", "text", "note", "warning", "attachments", "note", "note", "reactions", "thread",
                "failed",
            ])
        XCTAssertEqual(first.parts[0], .inThread("Replied in a thread"))
        XCTAssertEqual(
            Array(first.notes.dropFirst()),
            ["3 more attachments are not shown.", "Part of this message is too large to show."])
        guard case .header(let header) = first.parts[1] else { return XCTFail("no header") }
        XCTAssertEqual(header.author.name, "Bob")
        XCTAssertEqual(header.author.letter, "B")
        XCTAssertEqual(header.time, "10:30")
        XCTAssertEqual(header.marks.map(\.kind), [.encrypted, .edited])
    }

    func testWithinAGroupTheMarksStandBelowTheTextAndTheKeyAtItsEnd() throws {
        let face = face(full(), starts: false)
        XCTAssertEqual(
            face.names,
            [
                "inThread", "text", "note", "warning", "marks", "attachments", "note", "note", "reactions", "thread",
                "failed",
            ])
        guard case .text(let text) = face.parts[1], case .marks(let marks) = face.parts[4] else {
            return XCTFail("other parts")
        }
        XCTAssertEqual(text.mark?.kind, .encrypted)
        XCTAssertEqual(marks.map(\.kind), [.edited])
        // Without a text the key is a mark like the others; without marks there is no line for them.
        let picture = R.row(R.plain(""), attachments: [R.image()], encrypted: .decrypted)
        XCTAssertEqual(self.face(picture, starts: false).names, ["marks", "attachments"])
        XCTAssertEqual(self.face(R.row(), starts: false).names, ["text"])
    }

    func testAPlaceholderSaysWhy() {
        func placeholder(_ body: MessageBody, _ context: RowContext = R.context()) -> RowPart? {
            face(R.row(body), context).parts.last
        }
        func part(_ text: LocalizedText, _ symbol: RowPlaceholder.Symbol?) -> RowPart {
            .placeholder(RowPlaceholder(text: Texts.english.resolve(text), symbol: symbol))
        }
        XCTAssertEqual(placeholder(.removed), part(L10n.room_render_sys_rm, nil))
        let reasons: [(EncryptedReason, LocalizedText, RowPlaceholder.Symbol, Bool)] = [
            (.locked, L10n.e2e_msg_locked, .lock, true), (.waiting, L10n.e2e_msg_waiting, .lock, true),
            (.noKey, L10n.e2e_msg_no_key, .warning, false), (.keyError, L10n.e2e_msg_key_error, .warning, false),
            (.unsupported, L10n.e2e_msg_unsupported, .warning, false),
            (.tooLarge, L10n.e2e_encrypted_message, .warning, false),
        ]
        for (reason, text, symbol, isLocked) in reasons {
            XCTAssertEqual(placeholder(.encrypted(reason: reason)), part(text, symbol))
            XCTAssertEqual(RowValue(R.row(.encrypted(reason: reason)), in: R.context()).isLocked, isLocked)
            // A body above says why: the short word for what it explains.
            let explained = placeholder(.encrypted(reason: reason), R.context(body: .enterPassphrase))
            XCTAssertEqual(explained, part(isLocked ? L10n.e2e_encrypted_message : text, symbol))
        }
    }

    func testReactionsAndTheThread() {
        let row = R.row(
            thread: ThreadSummary(
                replies: 1, lastReplyMs: R.at - R.day, participants: [], following: .following,
                unread: ThreadMark(variant: .thread, filled: false)),
            reactions: [R.reaction("👍", count: 12, mine: true)], moreReactions: 7)
        XCTAssertEqual(
            Array(face(row).parts.suffix(2)),
            [
                .reactions(
                    RowReactions(chips: [ReactionChip(emoji: "👍", count: "12", isMine: true)], more: "+7")),
                .thread(
                    ThreadLine(
                        replies: "1 reply", lastReply: "Last reply 20 Dec 2026 at 10:30",
                        unread: ThreadDot(tone: .thread, words: "Unread"))),
            ])
        XCTAssertEqual(face(R.row(moreReactions: 7)).names.last, "reactions")
    }

    func testAnAuthorWithoutANameHasTheUserName() {
        func name(_ author: Author) -> String? {
            guard case .header(let header)? = face(R.row(author: author)).parts.first else { return nil }
            return header.author.name
        }
        XCTAssertEqual(name(R.author(" ")), "bob")
        XCTAssertEqual(name(R.author("", username: nil)), "")
    }

    func testARowKnowsItsOwnAndOnItsWay() {
        let value = RowValue(R.row(author: R.author(isMe: true), delivery: .sending), in: R.context())
        XCTAssertTrue(value.isMine && value.isPending)
        // One that waits says so beside its name.
        let row = R.row(author: R.author(isMe: true), delivery: .waiting(reason: .connection))
        let waiting = RowValue(row, in: R.context())
        XCTAssertFalse(waiting.isPending)
        guard case .header(let header)? = waiting.face(startsGroup: true).parts.first else {
            return XCTFail("no header")
        }
        XCTAssertEqual(header.marks.map(\.words), ["Waiting for the connection"])
        let other = RowValue(R.row(), in: R.context())
        XCTAssertFalse(other.isMine || other.isPending)
        XCTAssertEqual([other.id, String(other.revision), String(other.atMs)], ["m", "7", String(R.at)])
    }

    /// The row stays when the server is back: it says how it was.
    func testAServerThatWasNotThereIsToldAsItWas() {
        let error = ErrorInfo(kind: .server, reason: "the server failed (HTTP 502)")
        XCTAssertEqual(Sentences.notSent(error, send: .allowed), L10n.errors_send_unavailable(status: "502"))
        XCTAssertEqual(Sentences.inRoom(error), L10n.mobile_error_server_generic)
    }

    /// Android's `SendText.failure`, but for what speaks of the sign-in there.
    func testWhyAMessageWasNotSent() {
        func why(_ kind: ErrorKind, _ send: SendAvailability = .allowed) -> String? {
            let row = R.row(delivery: .failed(error: ErrorInfo(kind: kind, reason: "their-own-words")))
            guard case .failed(let line)? = face(row, R.context(send: send)).parts.last else { return nil }
            return line.reason
        }
        let cases: [(ErrorKind, SendAvailability, LocalizedText)] = [
            (.server, .allowed, L10n.mobile_error_server_generic), (.network, .allowed, L10n.errors_send_network),
            (.rateLimited(retryAfterMs: 5000), .allowed, L10n.errors_send_rate_limited),
            (.timeout, .allowed, L10n.errors_timeout), (.tls, .allowed, L10n.mobile_error_tls),
            (.internal, .allowed, L10n.mobile_error_internal), (.invalidUrl, .allowed, L10n.mobile_error_internal),
            (.messageTooLong(max: 5000), .allowed, L10n.room_composer_too_long(count: 5000)),
            (.messageTooLong(max: .max), .allowed, L10n.room_composer_too_long(count: Int64(UInt32.max))),
            (.unknownRoom, .allowed, L10n.mobile_room_closed_gone),
            (.notConnected, .allowed, L10n.mobile_invite_not_connected),
            (.unauthorized(rejection: .invalidCredentials), .allowed, L10n.mobile_refusal_other),
            (.notSignedIn, .allowed, L10n.mobile_error_internal),
            (.encryptionRequired, .allowed, L10n.e2e_composer_unavailable),
            (.encryptionRequired, .muted, L10n.e2e_composer_unavailable),
            (.encryptionRequired, .encryptionRequired(block: .locked), L10n.e2e_composer_locked),
            (.encryptionRequired, .encryptionRequired(block: .waitingKeys), L10n.e2e_composer_waiting),
            (.encryptionRequired, .encryptionRequired(block: .roomUnknown), L10n.e2e_composer_room_unknown),
            (.encryptionRequired, .encryptionRequired(block: .settingsUnknown), L10n.e2e_composer_settings_unknown),
            (.encryptionRequired, .encryptionRequired(block: .unavailable), L10n.e2e_composer_unavailable),
            (.encryptionRequired, .askUnencrypted(why: .roomOff, keyLocked: false), L10n.mobile_e2e_answer_first),
            (.encryptionRequired, .askUnencrypted(why: .serverOff, keyLocked: false), L10n.mobile_e2e_answer_first),
            (.encryptionRequired, .askUnencrypted(why: .noKey, keyLocked: true), L10n.mobile_e2e_answer_first),
            (
                .refused(refusal: .roomNotWritable), .askUnencrypted(why: .roomOff, keyLocked: false),
                L10n.e2e_ask_room_off
            ),
            (
                .refused(refusal: .roomNotWritable), .askUnencrypted(why: .serverOff, keyLocked: false),
                L10n.e2e_ask_server_off
            ),
            (.refused(refusal: .roomNotWritable), .askUnencrypted(why: .noKey, keyLocked: false), L10n.e2e_ask_no_key),
            (.refused(refusal: .encryptionChanged), .allowed, L10n.mobile_refusal_encryption_changed),
            (.refused(refusal: .roomNotWritable), .allowed, L10n.mobile_refusal_room_not_writable),
            (.refused(refusal: .roomNotWritable), .muted, L10n.room_composer_block_muted),
            (.refused(refusal: .roomNotWritable), .archived, L10n.room_composer_block_archived),
            (.refused(refusal: .roomNotWritable), .notJoined, L10n.room_composer_block_not_subscribed),
            (.refused(refusal: .roomNotWritable), .readOnly, L10n.room_composer_block_read_only),
            (.refused(refusal: .roomNotWritable), .youBlocked, L10n.room_composer_block_you_blocked),
            (.refused(refusal: .roomNotWritable), .blockedByPartner, L10n.room_composer_block_blocked),
            (.refused(refusal: .notAllowed), .muted, L10n.admin_not_allowed),
        ]
        for (index, (kind, send, text)) in cases.enumerated() {
            XCTAssertEqual(why(kind, send), Texts.english.resolve(text), "case \(index)")
        }
    }

    func testATimeNoCalendarIsMeantForIsLeftOut() {
        for at in [Int64.min, .max] {
            XCTAssertEqual(
                face(R.row(atMs: at, attachments: [R.quote(atMs: at)])).spoken.label,
                "Bob\nhello\nQuote of Priya\nquoted")
        }
    }

    // MARK: Equality

    func testEqualInputGivesAnEqualValue() {
        XCTAssertEqual(RowValue(full(), in: R.context()), RowValue(full(), in: R.context()))
        XCTAssertNotEqual(RowValue(R.row(edited: true), in: R.context()), RowValue(R.row(), in: R.context()))
    }

    func testAContextIsAnotherWithAnythingThatChangesARow() throws {
        let one = R.context()
        XCTAssertEqual(one, R.context(now: R.at + 3_600_000), "the same day")
        let russian = Texts(directory: KitFiles.strings, language: .ru) { XCTFail($0) }
        let zone = try XCTUnwrap(TimeZone(identifier: "Asia/Bangkok"))
        for other in [
            R.context(now: R.at + R.day), R.context(me: "bob"), R.context(body: .waitingKeys),
            R.context(formats: R.formats("en_US")), R.context(formats: R.formats(zone: zone)),
            R.context(texts: russian), R.context(send: .muted),
        ] {
            XCTAssertNotEqual(one, other)
        }
    }

    // MARK: What gets out

    func testNothingOfARowIsPrinted() {
        let row = R.row(
            R.plain("secretword"), author: R.author("secretname"), inThread: "secretparent",
            attachments: [
                R.image(name: "secretfile.png"), R.card(title: "secrettitle", link: "https://secret.example/"),
            ],
            reactions: [R.reaction("secretemoji")])
        let value = RowValue(row, in: R.context(me: "secretme"))
        let face = value.face(startsGroup: true)
        var values: [Any] = [value, face, face.spoken, R.context(me: "secretme"), face.text, face.attachments]
        values += face.parts as [Any]
        values += face.spoken.actions as [Any]
        values += face.spoken.actions.map(\.kind) as [Any]
        values += face.attachments.compactMap(\.look) as [Any]
        values += face.attachments.compactMap(\.file) as [Any] + face.attachments.compactMap(\.card) as [Any]
        values += face.text.flatMap(\.runs) as [Any]
        for value in values {
            var dumped = ""
            dump(value, to: &dumped)
            for text in [dumped, "\(value)", String(reflecting: value)] {
                XCTAssertFalse(text.contains("secret"), "printed by \(type(of: value))")
            }
        }
    }

    // MARK: Time

    /// A message of 512 KiB with everything in it.
    private func heavy() -> MessageRow {
        let spans = (0..<4000).map {
            R.span(
                String(repeating: "word\n", count: 6), bold: $0.isMultiple(of: 2), spoiler: $0.isMultiple(of: 5),
                link: $0.isMultiple(of: 3) ? "https://a.example/\($0)" : nil, timestampMs: $0 % 7 == 0 ? R.at : nil)
        }
        let caption = R.text(String(repeating: "👩‍👩‍👧 e\u{301}\n", count: 400))
        let attachments = (0..<32).map { $0.isMultiple(of: 2) ? R.image(caption: caption) : R.quote(depth: 1) }
        let blocks = [
            TextBlock(kind: .paragraph, quoteDepth: 9, spans: spans),
            R.block(.code(language: "x"), R.span(String(repeating: "y", count: 150 * 1024))),
        ]
        return R.row(
            .rich(text: RichText(blocks: blocks), textCut: true), attachments: attachments,
            reactions: [ReactionStub](repeating: R.reaction("👍"), count: 50), collapsed: .ignoredAuthor)
    }

    /// Each makes one kind of work as large as 512 KiB allow.
    private func hostile() -> [MessageRow] {
        func row(_ spans: [TextSpan]) -> MessageRow {
            let text = RichText(blocks: [TextBlock(kind: .paragraph, quoteDepth: 0, spans: spans)])
            return R.row(
                .rich(text: text, textCut: false), attachments: [Attachment](repeating: R.quote(), count: 32))
        }
        let path = String(repeating: "p", count: 8000)
        return [
            row((0..<20_000).map { _ in R.span("") }),
            row((0..<20_000).map { R.span("t", bold: $0.isMultiple(of: 2), timestampMs: R.at + Int64($0) * 61_000) }),
            row((0..<60).map { R.span("l", bold: $0.isMultiple(of: 2), link: "https://a.example/\($0)\(path)") }),
            row((0..<20_000).map { R.span("👩‍👩‍👧", spoiler: $0.isMultiple(of: 2)) }),
            row([R.span("e" + String(repeating: "\u{301}", count: 250_000), spoiler: true)]),
        ]
    }

    func testRowsAreBuiltFastEnough() {
        let context = R.context()
        let plain = (0..<50).map { R.row(R.plain("A plain message number \($0), as people write them.")) }
        let heavy = heavy()
        // The first time too: a room's first rows are built once.
        func time(_ build: () -> Void) -> Duration { ContinuousClock().measure(build) }
        let fifty = time { for row in plain { _ = RowValue(row, in: context) } }
        let one = ([heavy] + hostile()).map { row in time { _ = RowValue(row, in: context) } }.max() ?? .zero
        print("rows: 50 plain in \(fifty), the slowest of 512 KiB in \(one)")
        // Far above what a debug build takes on a busy machine; the numbers to look at are a release build's.
        XCTAssertLessThan(fifty, .seconds(10))
        XCTAssertLessThan(one, .seconds(10))
    }
}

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

    /// As Android's `EncryptionQuestionTest`: the facade alone says which row has it.
    func testAnOpenLockStandsWhereTheKeyWould() throws {
        let row = R.row(edited: true, openLock: true)
        guard case .header(let header)? = face(row).parts.first else { return XCTFail("no header") }
        XCTAssertEqual(header.marks.map(\.kind), [.readable, .edited])
        XCTAssertEqual(header.marks.first?.words, "Not encrypted")
        XCTAssertEqual(face(row).spoken.label, "Bob, 10:30, Not encrypted, (edited)\nhello")
        let following = face(row, starts: false)
        guard case .text(let text)? = following.parts.first else { return XCTFail("no text") }
        XCTAssertEqual(text.mark?.kind, .readable)
        XCTAssertEqual(following.names, ["text", "marks"])
        XCTAssertEqual(following.spoken, face(row).spoken)
        let picture = R.row(R.plain(""), attachments: [R.image()], openLock: true)
        XCTAssertEqual(face(picture, starts: false).names, ["marks", "attachments"])
        guard case .header(let none)? = face(R.row(), R.context(encrypted: true)).parts.first else {
            return XCTFail("no header")
        }
        XCTAssertEqual(none.marks, [], "the room decides instead of the row")
    }

    func testAPlaceholderSaysWhy() {
        func placeholder(_ body: MessageBody, _ context: RowContext = R.context()) -> RowPart? {
            face(R.row(body), context).parts.last
        }
        func part(_ text: LocalizedText, _ symbol: RowPlaceholder.Symbol?, opens: Bool = false) -> RowPart {
            let unlock = opens ? Texts.english.resolve(L10n.e2e_banner_enter_password_action) : nil
            return .placeholder(RowPlaceholder(text: Texts.english.resolve(text), symbol: symbol, unlock: unlock))
        }
        XCTAssertEqual(placeholder(.removed), part(L10n.room_render_sys_rm, nil))
        let reasons: [(EncryptedReason, LocalizedText, RowPlaceholder.Symbol, Bool)] = [
            (.locked, L10n.e2e_msg_locked, .lock, true), (.waiting, L10n.e2e_msg_waiting, .lock, true),
            (.noKey, L10n.e2e_msg_no_key, .warning, false), (.keyError, L10n.e2e_msg_key_error, .warning, false),
            (.unsupported, L10n.e2e_msg_unsupported, .warning, false),
            (.tooLarge, L10n.e2e_encrypted_message, .warning, false),
        ]
        for (reason, text, symbol, isLocked) in reasons {
            let asked = R.context(account: .passphraseNeeded(lastWrong: false))
            XCTAssertEqual(placeholder(.encrypted(reason: reason), asked), part(text, symbol, opens: reason == .locked))
            XCTAssertEqual(face(R.row(.encrypted(reason: reason)), R.context()).isLocked, isLocked)
            // A body above says why: the short word for what it explains.
            let body = R.context(body: .enterPassphrase, account: .passphraseNeeded(lastWrong: false))
            let explained = placeholder(.encrypted(reason: reason), body)
            let said = isLocked ? L10n.e2e_encrypted_message : text
            XCTAssertEqual(explained, part(said, symbol, opens: reason == .locked))
        }
        // Another state of the account or of the room's key builds the rows anew.
        XCTAssertNotEqual(R.context(account: .loading), R.context(account: .passphraseNeeded(lastWrong: true)))
        XCTAssertNotEqual(R.context(key: .establishing), R.context(key: .waitingKeys))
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
                    RowReactions(
                        chips: [ReactionChip(key: ":x:", emoji: "👍", isCustom: false, count: "12", isMine: true)],
                        more: "+7", canReact: true)),
                .thread(
                    ThreadLine(
                        replies: "1 reply", lastReply: "Last reply 20 Dec 2026 at 10:30",
                        unread: ThreadDot(tone: .thread, words: "Unread"))),
            ])
        XCTAssertEqual(face(R.row(moreReactions: 7)).names.last, "reactions")
    }

    /// By the rule of the room list, and in place of when the last reply came.
    func testTheLineOfAThreadHasTheMarkOfWhatWaitsThere() {
        let summary = ThreadSummary(
            replies: 1, lastReplyMs: R.at, participants: [], following: .following,
            unread: ThreadMark(variant: .thread, filled: false))
        let table: [(UnsentMark?, Bool, LocalizedText?)] = [
            (nil, false, nil), (nil, true, L10n.mobile_room_mark_draft),
            (.failed, false, L10n.mobile_room_mark_not_sent),
            (.failed, true, L10n.mobile_room_mark_not_sent), (.waiting, false, L10n.mobile_uploads_waiting),
            (.waiting, true, L10n.mobile_uploads_waiting),
        ]
        for (index, (unsent, hasText, sentence)) in table.enumerated() {
            for thread in [summary, nil] {
                let mark = sentence.map(Texts.english.resolve)
                let row = Records.message("p", body: R.plain("words"), thread: thread, threadUnsent: unsent)
                let face = RowValue(row, in: R.context()).face(startsGroup: true, hasThreadText: hasText)
                let line = face.parts.lazy.compactMap { if case .thread(let line) = $0 { line } else { nil } }.first
                let what = "number \(index), \(thread == nil ? "no reply" : "a reply")"
                XCTAssertEqual(line?.text, mark, what)
                XCTAssertEqual(line == nil, thread == nil && mark == nil, what)
                XCTAssertEqual(line?.lastReply == nil, thread == nil || mark != nil, what)
                let heard = face.spoken.label.split(separator: "\n").last.map(String.init)
                XCTAssertEqual(line.map { $0.words.joined(separator: ", ") }, line == nil ? nil : heard, what)
                let ways = face.spoken.actions.filter { $0.kind == .openThread }.map(\.name)
                XCTAssertEqual(ways, line.map { [$0.replies] } ?? [], what)
            }
        }
        // On the thread's own page there is no such line.
        var context = R.context()
        context.isInThread = true
        let row = Records.message("p", body: R.plain("words"), thread: summary, threadUnsent: .failed)
        let parts = RowValue(row, in: context).face(startsGroup: true, hasThreadText: true).parts
        XCTAssertFalse(parts.contains { if case .thread = $0 { true } else { false } })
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
        // One that waits says so in its own line, not beside its name.
        let row = R.row(author: R.author(isMe: true), delivery: .waiting(reason: .connection))
        let waiting = RowValue(row, in: R.context())
        XCTAssertFalse(waiting.isPending)
        guard case .header(let header)? = waiting.face(startsGroup: true).parts.first else {
            return XCTFail("no header")
        }
        XCTAssertEqual(header.marks, [])
        let other = RowValue(R.row(), in: R.context())
        XCTAssertFalse(other.isMine || other.isPending)
        XCTAssertEqual([other.id, String(other.revision), String(other.atMs)], ["m", "7", String(R.at)])
    }

    private func failed(_ kind: ErrorKind, maybe: Bool = false, in context: RowContext = R.context()) -> FailedLine? {
        let row = R.row(delivery: .failed(error: ErrorInfo(kind: kind, reason: "their-own-words")), maybeSent: maybe)
        guard case .failed(let line)? = face(row, context).parts.last else { return nil }
        return line
    }

    /// Every kind is in `SendFailureTests`. As Android's `aFailedEncryptedRowSaysEncryptionIsNotReady` and
    /// `aServerErrorInTheRoomIsThePlainSentence`.
    func testWhyAMessageWasNotSent() {
        let cases: [(ErrorKind, SendAvailability, LocalizedText)] = [
            (.server, .allowed, L10n.mobile_error_server_generic), (.network, .allowed, L10n.errors_send_network),
            (.messageTooLong(max: .max), .allowed, L10n.room_composer_too_long(count: Int64(UInt32.max))),
            (.notConnected, .allowed, L10n.mobile_composer_not_connected),
            (.encryptionRequired, .allowed, L10n.mobile_e2e_only_encrypted),
            (.encryptionRequired, .encryptionRequired(block: .waitingKeys), L10n.e2e_composer_waiting),
            (.encryptionRequired, .askUnencrypted(why: .roomOff, keyLocked: false), L10n.mobile_e2e_only_encrypted),
            (.refused(refusal: .encryptionChanged), .allowed, L10n.mobile_refusal_encryption_changed),
            (.refused(refusal: .commandNotSent), .allowed, L10n.mobile_refusal_command_not_sent),
            (.refused(refusal: .roomNotWritable), .allowed, L10n.mobile_refusal_room_not_writable),
            (.refused(refusal: .roomNotWritable), .muted, L10n.room_composer_block_muted),
            (.refused(refusal: .notAllowed), .muted, L10n.admin_not_allowed),
        ]
        for (index, (kind, send, text)) in cases.enumerated() {
            let line = failed(kind, in: R.context(send: send))
            XCTAssertEqual(line?.text, "Message not sent", "case \(index)")
            XCTAssertEqual(line?.reason, Texts.english.resolve(text), "case \(index)")
        }
    }

    func testAMessageThatMayHaveBeenSentIsNeverCalledNotSent() {
        for kind in [ErrorKind.network, .timeout, .refused(refusal: .other)] {
            let line = failed(kind, maybe: true)
            XCTAssertEqual(line?.text, Texts.english.resolve(L10n.mobile_room_maybe_sent))
            XCTAssertEqual(line?.reason, Texts.english.resolve(L10n.mobile_room_maybe_sent_why))
            XCTAssertEqual(line?.mark, .maybeSent)
            XCTAssertEqual(failed(kind)?.mark, .notSent)
            XCTAssertEqual(line?.actions.map(\.kind), [.retry, .discard])
            XCTAssertEqual(line?.actions.map(\.isOn), [true, true])
        }
        let row = R.row(delivery: .failed(error: ErrorInfo(kind: .network, reason: nil)), maybeSent: true)
        XCTAssertTrue(face(row).spoken.label.contains("may have been sent"))
        XCTAssertFalse(strings(in: face(row)).contains { $0.contains("not sent") })
    }

    /// Android's `aFailedRowHasItsLinesAndASentOrPendingRowNone`.
    func testOnlyAFailedRowHasItsLinesAndActions() {
        for delivery in [Delivery.sent, .sending] {
            XCTAssertFalse(face(R.row(delivery: delivery, maybeSent: true)).names.contains("failed"))
        }
        XCTAssertEqual(failed(.network)?.actions.map(\.name), ["Retry", "Discard"])
    }

    /// It goes out by itself: no error, and the person may send it at once or throw it away.
    func testAMessageThatWaitsSaysWhatForAndIsNoFailure() {
        let cases: [(WaitReason, LocalizedText, LocalizedText?, Bool)] = [
            (.connection, L10n.mobile_room_waiting, L10n.mobile_room_waiting_why, true),
            (.earlier, L10n.cache_waiting_earlier, nil, true), (.nextTry, L10n.cache_waiting_retry, nil, true),
            // No tap brings the keys, and one that goes out readable for want of them says so before the tap.
            (.encryption, L10n.cache_waiting_key, nil, false), (.roomKey, L10n.cache_waiting_key_plain, nil, true),
        ]
        for (reason, text, why, isThere) in cases {
            let row = R.row(delivery: .waiting(reason: reason), maybeSent: true)
            for (send, mayWrite) in [(SendAvailability.allowed, true), (.readOnly, false)] {
                let face = face(row, R.context(send: send, sending: mayWrite ? .agreed : .off))
                let line = face.failed
                XCTAssertEqual(line?.mark, .waits, "\(reason)")
                // `testWhatWaitsForTheKeyPromisesNothingThatIsOff`
                if reason == .roomKey, !mayWrite { continue }
                XCTAssertEqual(line?.text, Texts.english.resolve(text), "\(reason)")
                XCTAssertEqual(line?.reason, why.map(Texts.english.resolve), "\(reason)")
                let again = isThere ? ["Send now"] : []
                XCTAssertEqual(line?.actions.map(\.name), again + ["Discard"], "\(reason)")
                XCTAssertEqual(line?.actions.map(\.isOn), isThere ? [mayWrite, true] : [true], "\(reason)")
                XCTAssertTrue(face.spoken.label.contains(Texts.english.resolve(text)), "\(reason)")
                XCTAssertFalse(strings(in: face).contains { $0.lowercased().contains("not sent") }, "\(reason)")
                XCTAssertEqual(
                    face.spoken.actions.map(\.name),
                    (mayWrite ? again : []) + ["Discard", "Copy text", "Select text…", "Bob: User info"])
            }
        }
    }

    /// A message of an encrypted room is not on the disk: no sentence lets the person rely on it after the app's end.
    func testAMessageThatEndsWithTheAppSaysSo() {
        let cases: [(WaitReason, LocalizedText)] = [
            (.connection, L10n.mobile_room_waiting_lost), (.earlier, L10n.mobile_composer_kept_until_closed),
            (.nextTry, L10n.mobile_composer_kept_until_closed), (.encryption, L10n.mobile_composer_kept_until_closed),
            (.roomKey, L10n.mobile_composer_kept_until_closed),
        ]
        for (reason, why) in cases {
            let row = R.row(delivery: .waiting(reason: reason), lostWithApp: true)
            XCTAssertEqual(face(row, R.context()).failed?.reason, Texts.english.resolve(why), "\(reason)")
        }
    }

    /// "Send now" sends it unencrypted only where one may write.
    func testWhatWaitsForTheKeyPromisesNothingThatIsOff() {
        let row = R.row(delivery: .waiting(reason: .roomKey))
        let cases: [(RowContext, LocalizedText?)] = [
            (R.context(encrypted: true), nil), (R.context(send: .encryptionRequired(block: .keysLoading)), nil),
            (R.context(encrypted: true, sending: .notEncrypted), L10n.mobile_room_no_encrypted_writing),
            (R.context(send: .readOnly), L10n.room_composer_block_read_only),
            (R.context(send: .readOnly, encrypted: true), L10n.room_composer_block_read_only),
            (R.context(send: .askUnencrypted(why: .roomOff, keyLocked: false)), L10n.e2e_ask_room_off),
        ]
        for (index, (context, why)) in cases.enumerated() {
            let face = face(row, context)
            XCTAssertEqual(face.failed?.text, Texts.english.resolve(L10n.cache_waiting_key), "case \(index)")
            XCTAssertEqual(face.failed?.reason, why.map(Texts.english.resolve), "case \(index)")
            XCTAssertEqual(face.failed?.actions.map(\.kind), [.discard], "case \(index)")
            XCTAssertEqual(
                face.spoken.actions.map(\.name), ["Discard", "Copy text", "Select text…", "Bob: User info"],
                "case \(index)")
            XCTAssertFalse(strings(in: face).contains { $0.contains("Send now") }, "case \(index)")
        }
        let agreed = face(row, R.context(sending: .agreed))
        XCTAssertEqual(agreed.failed?.text, Texts.english.resolve(L10n.cache_waiting_key_plain))
        XCTAssertEqual(agreed.failed?.actions.map(\.kind), [.retry, .discard])
        XCTAssertEqual(agreed.failed?.actions.map(\.isOn), [true, true])
        // Another way for a message to go out is another row.
        XCTAssertNotEqual(R.context(), R.context(sending: .agreed))
    }

    /// Written to go out encrypted, in a room that is not encrypted any more.
    func testAMessageThatNeverGoesOutReadableHasNoRetry() {
        for (context, isSealed) in [
            (R.context(sending: .agreed), true), (R.context(), true),
            (R.context(send: .askUnencrypted(why: .roomOff, keyLocked: false)), true),
            (R.context(encrypted: true), false), (R.context(send: .encryptionRequired(block: .keysLoading)), false),
        ] {
            let line = failed(.encryptionRequired, maybe: false, in: context)
            XCTAssertEqual(line?.actions.map(\.kind), isSealed ? [.discard] : [.retry, .discard])
            XCTAssertEqual(line?.reason == Texts.english.resolve(L10n.mobile_e2e_only_encrypted), isSealed)
        }
    }

    func testRetryIsOffWhereNobodyMayWrite() {
        let closed = [
            R.context(send: .encryptionRequired(block: .keysLoading), encrypted: true),
            R.context(send: .readOnly), R.context(send: .notJoined),
            R.context(send: .encryptionRequired(block: .roomUnknown)),
            R.context(send: .askUnencrypted(why: .roomOff, keyLocked: false)),
        ]
        for context in closed {
            for maybe in [false, true] {
                let actions = failed(.network, maybe: maybe, in: context)?.actions
                XCTAssertEqual(actions?.map(\.kind), [.retry, .discard])
                XCTAssertEqual(actions?.map(\.isOn), [false, true])
            }
        }
        XCTAssertNotEqual(R.context(), R.context(encrypted: true), "its rows are built anew")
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
            R.context(texts: russian), R.context(send: .muted), R.context(canReact: false),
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

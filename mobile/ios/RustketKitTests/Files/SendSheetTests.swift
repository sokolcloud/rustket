import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// The files chosen in a room, until they are sent.
@MainActor
final class SendSheetTests: SendFilesTestCase {
    private let gate = Gate()

    override func tearDown() async throws {
        gate.open()
        try await super.tearDown()
    }

    /// `mobile/rules/files.json`, `sheet`.
    func testATapOnSend() async throws {
        let cases = try FilesTable.read().sheet
        XCTAssertEqual(Set(cases.flatMap(\.files).map(\.answer)), Set(FilesTable.SheetCase.Answer.allCases))
        let (model, room) = try await open()
        let sheet = model.sheet
        for one in cases {
            let before = room.files.count
            for file in one.files {
                if file.answer == .unread {
                    sheet.expect(1, from: .files).first?.fail()
                    try await waitUntil("failed") { sheet.files.last?.state == .failed }
                } else {
                    try await choose(file.file, in: sheet)
                }
            }
            sheet.type(one.words)
            let answers = Dictionary(uniqueKeysWithValues: one.files.map { ($0.file, $0.answer) })
            room.onFile { file in
                switch answers[file.name] {
                case .refused?: throw FfiError.Refused(refusal: .fileTypeNotAllowed)
                case .wordsRefused?: throw FfiError.Refused(refusal: .commandNotSent)
                default: break
                }
            }
            tap(sheet)
            XCTAssertTrue(sheet.isSending, one.name)
            try await sent(sheet)
            let calls = room.files.dropFirst(before).map { FilesTable.SheetCase.Call($0.file.name, $0.options.text) }
            XCTAssertEqual(calls, one.calls, one.name)
            // One that never came has no name.
            let names = one.files.filter { $0.answer != .unread }.map(\.file)
            XCTAssertEqual(sheet.files.compactMap(\.name), one.stays.filter(names.contains), one.name)
            XCTAssertEqual(sheet.files.count, one.stays.count, one.name)
            // Blank words that went with no message are none.
            XCTAssertEqual(FieldRules.isBlank(sheet.words) ? "" : sheet.words, one.wordsLeft, one.name)
            XCTAssertEqual(sheet.wordsError != nil, one.wordsRefused, one.name)
            let refused = Set(one.files.filter { $0.answer == .refused }.map(\.file))
            for file in sheet.files {
                let why = file.why(in: Records.context())
                let isTold = file.name.map(refused.contains) ?? true
                XCTAssertEqual(why != nil, isTold, one.name)
            }
            XCTAssertTrue(sheet.close())
            try room.publish(uploads: [])
            try await gone()
            try await rested(sheet)
        }
    }

    func testAFileOfTheHandlerIsTakenThere() async throws {
        let (model, room) = try await open()
        let seat = try XCTUnwrap(model.sheet.expect(1, from: .files).first)
        XCTAssertTrue(model.sheet.isOpen)
        XCTAssertEqual(model.sheet.files.map(\.state), [.preparing(nil)])
        XCTAssertFalse(model.sheet.canSend, "it is not there yet")
        let file = try source("plan.pdf")
        await Task.detached {
            seat.take(file, type: "application/pdf")
            try? FileManager.default.removeItem(at: file)
            // A second word of the system counts no more.
            seat.fail()
        }.value
        try await waitUntil("ready") { model.sheet.files.first?.state == .ready }
        let one = try XCTUnwrap(model.sheet.files.first)
        XCTAssertEqual(one.name, "plan.pdf")
        XCTAssertEqual(one.size, 5)
        XCTAssertEqual(one.symbol, .other)
        XCTAssertNil(one.picture)
        tap(model.sheet)
        try await sent(model.sheet)
        let sent = try XCTUnwrap(room.files.first)
        XCTAssertEqual(sent.file.mime, "application/pdf")
        XCTAssertNil(sent.file.width)
        XCTAssertFalse(sent.options.readable)
        XCTAssertTrue(FileManager.default.fileExists(atPath: sent.file.path), "the core reads it")
        XCTAssertFalse(model.sheet.isOpen)
    }

    /// Whoever chose several has to see which of them it is.
    func testAFileThatIsNotTakenKeepsItsName() async throws {
        let (model, _) = try await open()
        let seats = model.sheet.expect(4, from: .files)
        XCTAssertEqual(seats.count, 4)
        seats[0].take(try source("plan.pdf", ""), type: "application/pdf")
        seats[1].take(Data(), name: "list", type: "text/plain")
        seats[2].fail(name: "IMG_0001")
        seats[3].fail()
        try await waitUntil("all have failed") { model.sheet.files.allSatisfy { $0.state == .failed } }
        XCTAssertEqual(model.sheet.files.map(\.name), ["plan.pdf", "list.txt", "IMG_0001", nil])
        XCTAssertNil(model.sheet.files[0].size, "nothing is known of it but its name")
        XCTAssertEqual(folders.count, 0)
    }

    func testTenAtMost() async throws {
        let (model, _) = try await open()
        let sheet = model.sheet
        XCTAssertEqual(sheet.expect(8, from: .files).count, 8)
        XCTAssertNil(sheet.note)
        let seats = sheet.expect(3, from: .files)
        XCTAssertEqual(seats.count, 2)
        XCTAssertEqual(sheet.note, L10n.mobile_send_files_only_first(count: "10"))
        XCTAssertEqual(sheet.expect(1, from: .files).count, 0)
        sheet.remove(try XCTUnwrap(sheet.files.first?.id))
        XCTAssertNil(sheet.note)
        XCTAssertEqual(sheet.files.count, 9)
    }

    func testAPictureIsCleanedAndAFileIsNot() async throws {
        let (model, room) = try await open()
        let sheet = model.sheet
        for source in FileSource.allCases { try await choose("a.png", from: source, in: sheet) }
        XCTAssertEqual(sheet.files.map(\.state), [.ready, .ready, .ready, .ready])
        XCTAssertEqual(sheet.files.compactMap(\.name), ["a.jpg", "a.jpg", "a.png", "a.jpg"])
        XCTAssertEqual(sheet.files.compactMap(\.sides?.width), [40, 40, 40])
        XCTAssertNotNil(sheet.files.first?.picture)
        XCTAssertEqual(sheet.files.first?.symbol, .picture)
        tap(sheet)
        try await sent(sheet)
        XCTAssertEqual(room.files.map(\.file.width), [40, 40, nil, 40])
        XCTAssertEqual(room.files.map(\.file.height), [30, 30, nil, 30])
        XCTAssertEqual(room.files.first?.file.mime, "image/jpeg")
    }

    func testAVeryLargePictureStandsAsASymbol() async throws {
        let (model, _) = try await open()
        let sheet = model.sheet
        for size in [SheetFile.mostDrawn, SheetFile.mostDrawn + 1] {
            let seat = try XCTUnwrap(sheet.expect(1, from: .files).first)
            let file = try source("a.png")
            let handle = try FileHandle(forWritingTo: file)
            try handle.truncate(atOffset: size)
            try handle.close()
            await Task.detached { seat.take(file, type: "image/png") }.value
            try await waitUntil("prepared") { !sheet.files.contains(where: \.isPreparing) }
        }
        XCTAssertEqual(sheet.files.map(\.state), [.ready, .ready])
        XCTAssertEqual(sheet.files.map { $0.picture != nil }, [true, false])
        XCTAssertEqual(sheet.files.map(\.symbol), [.picture, .picture])
    }

    func testAPictureThatIsNotCleanDoesNotGo() async throws {
        try await closeInTime(app)
        cleaner = nil
        try await start()
        let (model, room) = try await open()
        try await choose("a.png", from: .photos, in: model.sheet)
        XCTAssertEqual(model.sheet.files.map(\.state), [.failed])
        XCTAssertNil(model.sheet.files.first?.picture)
        XCTAssertFalse(model.sheet.canSend)
        tap(model.sheet)
        XCTAssertEqual(room.files.count, 0)
        try await gone()
    }

    private func held() async throws -> RoomModel {
        try await closeInTime(app)
        cleaner = cleans(gate)
        try await start()
        return try await open().model
    }

    func testAPictureIsPreparedWithProgress() async throws {
        let sheet = try await held().sheet
        let seat = try XCTUnwrap(sheet.expect(1, from: .photos).first)
        seat.progress(0.256)
        try await waitUntil("moved") { sheet.files.first?.state == .preparing(0.25) }
        XCTAssertEqual(sheet.files.first?.symbol, .picture)
        seat.take(try source("a.png"), type: "image/png")
        try await waitUntil("half") { sheet.files.first?.state == .preparing(0.5) }
        XCTAssertFalse(sheet.canSend)
        gate.open()
        try await waitUntil("ready") { sheet.files.first?.state == .ready }
        XCTAssertTrue(sheet.canSend)
    }

    func testOneThatIsTakenOutWhileItIsPrepared() async throws {
        let sheet = try await held().sheet
        sheet.expect(1, from: .photos).first?.take(try source("a.png"), type: "image/png")
        try await waitUntil("half") { sheet.files.first?.state == .preparing(0.5) }
        try await choose("b", in: sheet, waits: false)
        try await waitUntil("the other") { sheet.files.last?.state == .ready }
        XCTAssertFalse(sheet.canSend, "one is prepared still")
        sheet.remove(try XCTUnwrap(sheet.files.first?.id))
        XCTAssertTrue(sheet.canSend)
        try await quietWindow(0.2)
        XCTAssertEqual(folders.count, 2, "somebody writes there still")
        XCTAssertTrue(sheet.close())
        gate.open()
        try await gone()
    }

    func testOneThatIsTakenOutWhileTheSystemBringsIt() async throws {
        let sheet = try await open().model.sheet
        let seat = try XCTUnwrap(sheet.expect(1, from: .files).first)
        let stops = FakeLog()
        seat.onStop { stops.write("stop") }
        sheet.remove(try XCTUnwrap(sheet.files.first?.id))
        XCTAssertEqual(stops.lines, ["stop"])
        seat.onStop { stops.write("late") }
        XCTAssertEqual(stops.lines, ["stop", "late"])
        seat.take(try source("a.pdf"), type: nil)
        XCTAssertEqual(folders.count, 0)
        XCTAssertFalse(sheet.isOpen)
    }

    /// The system's work was over just as the file was taken out.
    func testAFileThatComesTooLate() async throws {
        let sheet = try await open().model.sheet
        let seat = try XCTUnwrap(sheet.expect(1, from: .files).first)
        seat.take(try source("a.pdf"), type: nil)
        // It is ours, and the main actor has not heard of it.
        XCTAssertEqual(folders.count, 1)
        sheet.remove(try XCTUnwrap(sheet.files.first?.id))
        try await gone()
        XCTAssertFalse(sheet.isOpen)
    }

    func testClosingTakesAll() async throws {
        let (model, _) = try await open()
        try await choose("a", "b", in: model.sheet)
        model.sheet.type("Look")
        XCTAssertTrue(model.isCovered)
        XCTAssertTrue(model.sheet.close())
        XCTAssertFalse(model.isCovered)
        XCTAssertFalse(model.sheet.isOpen)
        XCTAssertEqual(model.sheet.words, "")
        try await gone()
    }

    /// They were for the file that is not there any more.
    func testTheWordsGoWithTheLastFileThatIsTakenOut() async throws {
        let (model, _) = try await open()
        let sheet = model.sheet
        try await choose("a", "b", in: sheet)
        sheet.type("Look")
        sheet.remove(sheet.files[0].id)
        XCTAssertEqual(sheet.words, "Look")
        sheet.remove(sheet.files[0].id)
        XCTAssertFalse(sheet.isOpen)
        try await choose("c", in: sheet)
        XCTAssertEqual(sheet.words, "")
    }

    func testNothingIsClosedOrSentTwiceWhileItSends() async throws {
        let (model, room) = try await open()
        let sheet = model.sheet
        try await choose("a", "b", in: sheet)
        sheet.type("Look")
        room.onFile { [gate] _ in await gate.pass() }
        let drawn = sheet.button
        sheet.send(drawn)
        sheet.send(drawn)
        try await waitUntil("asked") { room.files.count == 1 }
        XCTAssertFalse(sheet.close())
        XCTAssertFalse(sheet.canSend)
        sheet.type("Other")
        XCTAssertEqual(sheet.words, "Look")
        sheet.remove(try XCTUnwrap(sheet.files.first?.id))
        XCTAssertEqual(sheet.files.count, 2, "its call is under way")
        sheet.remove(try XCTUnwrap(sheet.files.last?.id))
        XCTAssertEqual(sheet.files.count, 1)
        gate.open()
        try await sent(sheet)
        XCTAssertEqual(room.files.map(\.file.name), ["a"])
        // A late second tap finds other files.
        try await choose("c", in: sheet)
        sheet.send(drawn)
        XCTAssertFalse(sheet.isSending)
        XCTAssertEqual(room.files.count, 1)
    }

    func testAfterARefusalTheButtonRests() async throws {
        let (model, room) = try await open()
        let sheet = model.sheet
        room.onFile { _ in throw FfiError.Refused(refusal: .tooManyUploads) }
        try await choose("a", in: sheet)
        tap(sheet)
        try await sent(sheet)
        XCTAssertEqual(sheet.files.first?.why(in: Records.context()), L10n.mobile_refusal_too_many_uploads)
        tap(sheet)
        XCTAssertFalse(sheet.isSending)
        try await rested(sheet)
        room.onFile { _ in }
        tap(sheet)
        XCTAssertNil(sheet.files.first?.why(in: Records.context()), "it is tried again")
        try await sent(sheet)
        XCTAssertFalse(sheet.isOpen)
        XCTAssertEqual(room.files.count, 2)
    }

    // What the button says

    private let readable = Records.header(encrypted: true, sending: .encrypted)

    func testTheMeaningOfTheButton() async throws {
        let (model, room) = try await open()
        let sheet = model.sheet
        try await choose("a", in: sheet)
        XCTAssertEqual(sheet.sendText, L10n.room_composer_send)
        XCTAssertNil(sheet.warning)
        let plain = sheet.button
        try await show(readable, in: room, model)
        XCTAssertEqual(sheet.sendText, L10n.room_composer_upload_send_readable)
        XCTAssertEqual(sheet.warning, L10n.mobile_e2e_files_unencrypted)
        XCTAssertNotNil(sheet.restsUntil)
        tap(sheet)
        XCTAssertFalse(sheet.isSending, "it has just changed under the finger")
        try await rested(sheet)
        sheet.send(plain)
        XCTAssertFalse(sheet.isSending, "it said something else")
        tap(sheet)
        try await sent(sheet)
        XCTAssertEqual(room.files.map(\.options.readable), [true])
    }

    func testAnUnencryptedButtonRestsWhenTheSheetOpens() async throws {
        let (model, room) = try await open()
        try await show(readable, in: room, model)
        try await rested(model.sheet)
        try await choose("a", in: model.sheet)
        XCTAssertNotNil(model.sheet.restsUntil)
        tap(model.sheet)
        XCTAssertFalse(model.sheet.isSending)
    }

    func testARoomThatTakesNoFiles() async throws {
        let (model, room) = try await open()
        XCTAssertFalse(model.mayAttach, "nothing is drawn yet")
        model.draw(in: Records.setting())
        try await waitUntil("drawn") { model.mayAttach }
        try await choose("a", in: model.sheet)
        try await show(Records.header(upload: .off), in: room, model)
        try await waitUntil("drawn") { !model.mayAttach }
        XCTAssertEqual(model.sheet.warning, L10n.room_composer_upload_disabled)
        XCTAssertFalse(model.sheet.canSend)
        try await rested(model.sheet)
        tap(model.sheet)
        XCTAssertFalse(model.sheet.isSending)
        XCTAssertTrue(model.sheet.isOpen)
    }

    /// The main actor has not heard yet that the files would go unencrypted now.
    func testARoomThatChangesUnderTheTap() async throws {
        let (model, room) = try await open()
        try await choose("a", in: model.sheet)
        room.set(Records.changed(room.snapshot(), header: readable))
        tap(model.sheet)
        try await sent(model.sheet)
        XCTAssertEqual(room.files.count, 0)
        XCTAssertTrue(model.sheet.isOpen)
        XCTAssertNil(model.sheet.files.first?.why(in: Records.context()))
    }

    func testAnEncryptedRoomThatEncryptsFiles() async throws {
        let (model, room) = try await open()
        try await choose("a", in: model.sheet)
        // Stricter than what was drawn: no other yes is needed.
        room.set(
            Records.changed(
                room.snapshot(), header: Records.header(encrypted: true, sending: .encrypted, filesEncrypted: true)))
        tap(model.sheet)
        try await sent(model.sheet)
        XCTAssertEqual(room.files.map(\.options.readable), [false])
    }

    func testTheTapAnswersTheRoomsQuestion() async throws {
        let (model, room) = try await open()
        let sheet = model.sheet
        try await choose("a", "b", in: sheet)
        try await show(
            Records.header(send: .askUnencrypted(why: .roomOff, keyLocked: false), sending: .notEncrypted), in: room,
            model)
        try await rested(sheet)
        tap(sheet)
        try await sent(sheet)
        let calls = room.calls.filter { $0 == "agree" || $0.hasPrefix("sendFile") }
        XCTAssertEqual(calls, ["agree", "sendFile a", "sendFile b"])
        XCTAssertEqual(room.files.map(\.options.readable), [false, false])
        XCTAssertFalse(sheet.isOpen)
    }

    // The words

    func testTheWordsObeyTheFieldsLimit() async throws {
        let (model, room) = try await open()
        let composer = model.writing.composer
        composer.typed("draft", base: composer.version)
        try await choose("a", in: model.sheet)
        model.sheet.type(String(repeating: "x", count: FieldRules.most + 5))
        XCTAssertEqual(model.sheet.words.utf16.count, FieldRules.most)
        tap(model.sheet)
        try await sent(model.sheet)
        XCTAssertEqual(model.sheet.wordsError, L10n.room_composer_too_long(count: 5000))
        XCTAssertNil(model.sheet.files.first?.why(in: Records.context()), "nothing is wrong with the file")
        model.sheet.type("short")
        XCTAssertNil(model.sheet.wordsError)
        try await rested(model.sheet)
        tap(model.sheet)
        try await sent(model.sheet)
        XCTAssertEqual(room.files.last?.options.text, "short")
        XCTAssertEqual(composer.text, "draft", "the field is not touched")
    }

    // When the page goes

    func testAnAnswerAfterThePageCounts() async throws {
        let (model, room) = try await open()
        let sheet = model.sheet
        try await choose("a", "b", in: sheet)
        room.onFile { [gate] _ in await gate.pass() }
        tap(sheet)
        try await waitUntil("asked") { room.files.count == 1 }
        leave()
        XCTAssertNil(app.room(Chat(rid: "general")))
        detached(room, 0)
        gate.open()
        try await sent(sheet)
        XCTAssertEqual(room.files.map(\.file.name), ["a", "b"])
        XCTAssertFalse(sheet.isOpen)
        detached(room, 0)
        XCTAssertEqual(folders.count, 2)
        try room.publish(uploads: [])
        try await gone()
        detached(room)
    }

    func testTheSheetOutlivesItsPage() async throws {
        let (model, room) = try await open()
        try await choose("a", in: model.sheet)
        model.sheet.type("Look")
        leave()
        detached(room)
        XCTAssertFalse(model.sheet.canSend, "no page has the room")
        let (again, next) = try await open()
        XCTAssertTrue(again.sheet === model.sheet)
        XCTAssertTrue(again.isCovered)
        XCTAssertEqual(again.sheet.words, "Look")
        tap(again.sheet)
        try await sent(again.sheet)
        XCTAssertEqual(next.files.count, 1)
        // Another thread has its own.
        let thread = try await open(thread: "t1").model
        XCTAssertFalse(thread.sheet === model.sheet)
    }

    func testTheEndOfTheSessionTakesAll() async throws {
        let (model, room) = try await open()
        let sheet = model.sheet
        try await choose("a", in: sheet)
        tap(sheet)
        try await sent(sheet)
        try await choose("b", "c", in: sheet)
        sheet.type("Look")
        room.onFile { [gate] _ in await gate.pass() }
        tap(sheet)
        try await waitUntil("asked") { room.files.count == 2 }
        XCTAssertEqual(folders.count, 3)
        await account.signOut()
        XCTAssertFalse(sheet.isOpen)
        XCTAssertEqual(sheet.words, "")
        gate.open()
        try await gone()
        // Whatever the last call answers.
        try await waitUntil("answered") { room.count("sendFile b") == 1 && !sheet.isSending }
        XCTAssertEqual(room.files.count, 2, "the third was not tried")
    }

    func testAThreadThatIsGone() async throws {
        let (model, room) = try await open(thread: "t1")
        try await choose("a", in: model.sheet)
        model.sheet.type("Look")
        try room.end(.threadGone)
        try await gone()
        XCTAssertFalse(model.sheet.isOpen)
        var told: [LocalizedText] = []
        while let message = app.messages.current {
            told.append(message.text)
            app.messages.close(message.id)
        }
        XCTAssertTrue(told.contains(L10n.mobile_send_files_left))
        // As a draft of the thread: into the field of its room.
        let (general, _) = try await open()
        try await waitUntil("moved") { general.writing.composer.text == "Look" }
    }

    func testAThreadThatGoesWhileItSends() async throws {
        let (model, room) = try await open(thread: "t1")
        try await choose("a", in: model.sheet)
        model.sheet.type("Look")
        room.onFile { [gate] _ in
            await gate.pass()
            throw FfiError.UnknownRoom
        }
        tap(model.sheet)
        try await waitUntil("asked") { room.files.count == 1 }
        try room.end(.threadGone)
        try await waitUntil("closed") { if case .closed = model.phase { true } else { false } }
        XCTAssertTrue(model.sheet.isOpen)
        gate.open()
        try await gone()
        XCTAssertFalse(model.sheet.isOpen)
        let (general, _) = try await open()
        try await waitUntil("moved") { general.writing.composer.text == "Look" }
    }

    func testARoomThatIsGone() async throws {
        let (model, room) = try await open()
        try await choose("a", in: model.sheet)
        try room.end(.gone)
        try await gone()
        XCTAssertFalse(model.sheet.isOpen)
    }

    /// Nobody has it open: only the list tells.
    func testARoomThatIsNotInTheListAnyMore() async throws {
        let (model, _) = try await open()
        try await choose("a", in: model.sheet)
        leave()
        a.set(list(3, "general", "random"))
        try a.publish()
        a.set(list(4, "random"))
        try a.publish()
        try await gone()
        XCTAssertEqual(try said(), L10n.mobile_send_files_left)
    }

    func testNothingOfTheSheetIsPrinted() async throws {
        let (model, room) = try await open()
        room.onFile { _ in throw FfiError.Refused(refusal: .fileTypeNotAllowed) }
        try await choose("secret-name", in: model.sheet)
        model.sheet.type("secret-words")
        tap(model.sheet)
        try await sent(model.sheet)
        let file = try XCTUnwrap(model.sheet.files.first)
        let seats = model.sheet.expect(2, from: .files)
        XCTAssertEqual(seats.count, 2)
        seats[1].fail(name: "secret-late")
        try await waitUntil("it has failed") { model.sheet.files.last?.name == "secret-late" }
        let (seat, late) = (seats[0], try XCTUnwrap(model.sheet.files.last))
        var printed = log.lines.joined()
        for value in [model, model.sheet, file, late, seat, model.sheet.button, model.files.account.outgoing] as [Any] {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertFalse(printed.contains("secret-"))
        XCTAssertFalse(printed.contains(folder.path))
        XCTAssertTrue(log.lines.contains("file not accepted: refused"), "\(log.lines.count)")
    }
}

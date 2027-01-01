import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The button beside the field, what it opens, and the sheet over the room's page.
@MainActor
final class SendSheetTests: SendFilesStageCase {
    private func way(_ way: FileWay) { composer.attaches(way) }

    private func tapSend() throws { try XCTUnwrap(part("send.go")).activate() }

    /// Until the button takes a tap.
    private func sendIsOn() async throws {
        try await waitUntil("the button is on") {
            self.sheet.canSend && self.sheet.restsUntil == nil
                && self.part("send.go")?.object.accessibilityTraits.contains(.notEnabled) == false
        }
    }

    // The button

    func testTheButtonIsThereWhereFilesMayGo() async throws {
        try await open()
        let button = composer.attachButton
        XCTAssertFalse(button.isHidden)
        XCTAssertEqual(button.bounds.size, CGSize(width: 44, height: 44))
        XCTAssertEqual(button.accessibilityLabel, texts.resolve(L10n.mobile_attach_button))
        let entries = button.menu?.children.compactMap { $0 as? UIAction } ?? []
        XCTAssertEqual(entries.map(\.accessibilityIdentifier), ["attach.photos", "attach.camera", "attach.files"])
        XCTAssertGreaterThanOrEqual(composer.field.frame.minX, button.frame.maxX)
        XCTAssertLessThanOrEqual(composer.field.frame.maxX, composer.sendButton.frame.minX)
        try await stage.publish(
            Records.timeline([]).with(rows: stageRows, header: Records.header(upload: .off)), in: room)
        try await waitUntil("no button") { button.isHidden }
        XCTAssertFalse(composer.field.takesPictures)
    }

    private var stageRows: [MessageRow] { [Records.message("0", body: RowRecords.plain("words"))] }

    func testAPhoneWithoutACameraOffersNone() async throws {
        camera.isThere = false
        try await open()
        XCTAssertEqual(composer.attachButton.menu?.children.count, 2)
    }

    /// At the largest size the buttons stand under the field, which loses nothing for this one.
    func testTheFieldKeepsItsWidthAtTheLargestSize() async throws {
        try await open(size: .accessibilityExtraExtraExtraLarge)
        XCTAssertEqual(composer.field.frame.minX, 8)
        XCTAssertEqual(composer.field.frame.width, composer.bounds.width - 16)
        XCTAssertGreaterThanOrEqual(composer.attachButton.frame.minY, composer.field.frame.maxY)
        XCTAssertLessThanOrEqual(composer.attachButton.frame.maxX, composer.sendButton.frame.minX)
    }

    // The way through the camera

    func testAPhotoComesIntoOneSheetAndTheKeyboardComesBack() async throws {
        try await open()
        try await stage.openKeyboard()
        page.field.insertText("draft")
        composer.attachOpened()
        way(.camera)
        way(.camera)
        try await waitUntil("the camera") { self.camera.taken != nil && self.page.isPresentedOver }
        XCTAssertEqual(page.presentedOver.count, 1)
        try await settle()
        camera.taken?(TakenPhoto(image: Self.picture(40, 30), facts: [:]))
        try await sheetIsThere()
        XCTAssertEqual(sheet.files.count, 1)
        XCTAssertEqual(sheet.files[0].source, .camera)
        XCTAssertFalse(page.field.isFirstResponder)
        XCTAssertNotNil(part("send.file.1"))
        XCTAssertTrue(page.field.text == "draft", "the field's text is another")
        try XCTUnwrap(part("send.cancel")).activate()
        try await nothingIsThere()
        XCTAssertFalse(sheet.isOpen)
        try await waitUntil("the keyboard is back") { self.page.field.isFirstResponder && self.isKeyboardUp }
        XCTAssertTrue(page.field.text == "draft", "the field's text is another")
        try await settle()
        XCTAssertFalse(page.isPresentedOver, "an empty sheet")
    }

    /// By a finger and the system's own menu, which may take the keyboard away.
    func testTheMenuOfTheButton() async throws {
        try await open()
        try await stage.openKeyboard()
        let button = composer.attachButton
        let place = button.convert(CGPoint(x: button.bounds.midX, y: button.bounds.midY), to: nil)
        try await TestFinger.tap(place, in: stage.window)
        try await waitUntil("the menu") { self.part("attach.camera") != nil }
        XCTAssertNotNil(part("attach.photos"))
        XCTAssertNotNil(part("attach.files"))
        try await settle()
        let entry = try XCTUnwrap(part("attach.camera")?.object.accessibilityFrame)
        try await TestFinger.tap(CGPoint(x: entry.midX, y: entry.midY), in: stage.window)
        try await waitUntil("the camera") { self.camera.taken != nil && self.page.isPresentedOver }
        try await settle()
        camera.taken?(nil)
        try await nothingIsThere()
        try await waitUntil("the keyboard is back") { self.page.field.isFirstResponder && self.isKeyboardUp }
    }

    func testNoPhotoNoSheetAndNoKeyboardThatWasNotThere() async throws {
        try await open()
        composer.attachOpened()
        way(.camera)
        try await waitUntil("the camera") { self.camera.taken != nil && self.page.isPresentedOver }
        try await settle()
        camera.taken?(nil)
        try await nothingIsThere()
        try await settle()
        XCTAssertFalse(page.isPresentedOver)
        XCTAssertFalse(page.field.isFirstResponder, "nobody has asked for the keyboard")
    }

    func testARefusedCameraSaysHowToAllowIt() async throws {
        camera.isAllowed = nil
        camera.answer = false
        try await open()
        way(.camera)
        try await waitUntil("the reason") {
            (self.page.presentedOver.first as? UIAlertController)?.message
                == self.texts.resolve(L10n.mobile_attach_camera_blocked)
        }
        XCTAssertEqual(camera.asked, 1)
        XCTAssertNil(camera.taken)
        let alert = try XCTUnwrap(page.presentedOver.first as? UIAlertController)
        XCTAssertEqual(alert.actions.last?.title, texts.resolve(L10n.mobile_push_open_system))
        try await waitUntil("it has come") { !alert.isBeingPresented }
        try await settle()
        let words = texts.resolve(L10n.mobile_push_open_system)
        let button = try XCTUnwrap(Ear.elements(alert.view).first { $0.label == words }?.object.accessibilityFrame)
        try await TestFinger.tap(CGPoint(x: button.midX, y: button.midY), in: stage.window)
        try await waitUntil("the settings") {
            self.stage.shown.links.map(\.absoluteString) == [UIApplication.openSettingsURLString]
        }
        try await nothingIsThere()
        XCTAssertFalse(sheet.isOpen)
    }

    // The sheet

    func testTheSheetHasWhatWasChosen() async throws {
        let clock = stopRests()
        try await open()
        try await choose("a.jpg", "b.jpg")
        try await sheetIsThere()
        try await waitUntil("both files") { self.part("send.file.2") != nil }
        try expectAnEdge(try XCTUnwrap(scrollView(in: sheets[0].view)))
        XCTAssertTrue(part("send.file.1")?.label.contains("a.jpg") == true)
        XCTAssertEqual(
            part("send.file.2.remove")?.label, texts.resolve(L10n.mobile_send_files_remove(name: "b.jpg")))
        // A file has just come: the cross may be another one's.
        part("send.file.2.remove")?.activate()
        XCTAssertEqual(sheet.files.count, 2)
        clock.advance(by: QuestionGate.delay)
        part("send.file.2.remove")?.activate()
        try await waitUntil("one is left") { self.part("send.file.2") == nil }
        part("send.file.1.remove")?.activate()
        XCTAssertEqual(sheet.files.count, 1, "the next one went with the same finger")
        XCTAssertTrue(sheets.first?.isModalInPresentation == true, "a pull would lose the file")
    }

    func testAFileThatCannotGoSaysWhyAndMayBePulledAway() async throws {
        try await open()
        var told: [LocalizedText] = []
        Say.said = { told.append($0) }
        ChosenFiles.take([NSItemProvider()], from: .photos, into: sheet)
        try await sheetIsThere()
        let why = texts.resolve(L10n.mobile_send_files_read_failed)
        try await waitUntil("why") { self.part("send.file.1")?.label.contains(why) == true }
        try await waitUntil("by ear too") { told == [L10n.mobile_send_files_read_failed] }
        try await waitUntil("a pull loses nothing") { self.sheets.first?.isModalInPresentation == false }
        let next = try XCTUnwrap(sheets.first)
        next.pulledDown()
        XCTAssertFalse(sheet.isOpen)
        try await nothingIsThere()
    }

    func testAFileThatFailsUnderTheEyesIsTold() async throws {
        try await open()
        try await choose("a.jpg")
        try await sheetIsThere()
        var told: [LocalizedText] = []
        Say.said = { told.append($0) }
        ChosenFiles.take([NSItemProvider()], from: .photos, into: sheet)
        try await waitUntil("told") { told == [L10n.mobile_send_files_read_failed] }
    }

    /// The words are the sheet's, and the field keeps its own.
    func testSendingLeavesTheFieldAlone() async throws {
        try await open()
        page.field.insertText("draft")
        try await choose("a.jpg", "b.jpg")
        sheet.type("caption")
        try await sheetIsThere()
        try await sendIsOn()
        let gate = Gate()
        room.onFile { _ in await gate.pass() }
        try tapSend()
        try await waitUntil("it sends") { self.sheet.isSending }
        try await waitUntil("no way out") {
            self.part("send.cancel")?.object.accessibilityTraits.contains(.notEnabled) == true
                && self.sheets.first?.isModalInPresentation == true
        }
        part("send.cancel")?.activate()
        XCTAssertTrue(sheet.isOpen)
        gate.open()
        try await nothingIsThere()
        XCTAssertEqual(room.files.count, 2)
        XCTAssertTrue(room.files.first?.options.text == "caption")
        XCTAssertNil(room.files.last?.options.text)
        XCTAssertTrue(page.field.text == "draft", "the field's text is another")
    }

    /// The room has become an encrypted one that still takes files as they are, between the look and the tap.
    func testATapCountsForWhatWasDrawn() async throws {
        let clock = ManualClock()
        try await open(clock: clock.model)
        try await choose("a.jpg")
        try await sheetIsThere()
        try await sendIsOn()
        let old = try XCTUnwrap(part("send.go"))
        try room.publish(
            Records.timeline([]).with(rows: stageRows, header: Records.header(encrypted: true, sending: .agreed)))
        try await waitUntil("the other meaning") { self.sheet.warning != nil }
        // By the sheet's clock no time has gone, however slow the machine.
        old.activate()
        try await settle()
        XCTAssertEqual(room.files.count, 0, "it went unencrypted")
        try await waitUntil("the warning") { self.part("send.warning") != nil }
        clock.advance(by: FieldTap.rest)
        try await sendIsOn()
        XCTAssertEqual(part("send.go")?.label, texts.resolve(L10n.room_composer_upload_send_readable))
        try tapSend()
        try await waitUntil("it went") { self.room.files.count == 1 }
    }

    func testTheSheetGoesWithItsPage() async throws {
        try await open()
        try await choose("a.jpg")
        try await sheetIsThere()
        let model = try XCTUnwrap(stage.model)
        // As a tap on a notification leads there.
        let way = stage.app.messages.post(
            L10n.mobile_notice_upload_failed, target: PushTarget(account: "a", room: "random", thread: nil))
        stage.app.show(try XCTUnwrap(stage.app.messages.current))
        stage.app.messages.close(way)
        try await waitUntil("the other room") { self.stage.model !== model && self.stage.page != nil }
        try await waitUntil("no sheet over it") {
            !(self.stage.window.rootViewController?.presentedOver.contains { $0 is SendPage } ?? true)
        }
        try await settle()
        XCTAssertFalse(page.isPresentedOver, "a sheet over another room")
        XCTAssertFalse(sheet.isOpen, "the files of another room")
        stage.app.messages.post(
            L10n.mobile_notice_upload_failed, target: PushTarget(account: "a", room: RoomStage.rid, thread: nil))
        stage.app.show(try XCTUnwrap(stage.app.messages.current))
        try await waitUntil("the room is back") { self.stage.model?.chat.rid == RoomStage.rid && self.sheet.isOpen }
        try await sheetIsThere()
    }

    /// A thread over the room's page hides the sheet of the room.
    func testASheetUnderAThread() async throws {
        try await open()
        try await choose("a.jpg")
        try await sheetIsThere()
        let model = try XCTUnwrap(stage.model)
        stage.app.openThread(of: "3", in: model, toWrite: false, atMs: 3000)
        try await waitUntil("the thread") { self.stage.model?.chat.thread != nil }
        try await waitUntil("no sheet over it") { self.stage.page?.isPresentedOver == false }
        XCTAssertTrue(model.sheet.isOpen)
        let pages = try XCTUnwrap(page.navigationController)
        // It is pushed only once the sheet has gone.
        try await waitUntil("the thread stands still") {
            pages.viewControllers.count == 3 && pages.transitionCoordinator == nil
        }
        pages.popViewController(animated: true)
        try await waitUntil("the room") { self.stage.model === model }
        try await sheetIsThere()
    }

    // The short message of a file that did not get there

    func testShowOfAMessageLeadsToItsRoom() async throws {
        try await open()
        stage.app.messages.post(L10n.mobile_notice_upload_failed)
        try await waitUntil("a message") { self.part("message.close") != nil }
        XCTAssertNil(part("message.show"), "it leads nowhere")
        stage.app.messages.close(try XCTUnwrap(stage.app.messages.current).id)
        stage.app.messages.post(
            L10n.mobile_notice_upload_failed, target: PushTarget(account: "a", room: "random", thread: nil))
        try await waitUntil("its button") { self.part("message.show") != nil }
        XCTAssertEqual(part("message.show")?.label, texts.resolve(L10n.mobile_notice_show))
        XCTAssertGreaterThanOrEqual(part("message.show")?.object.accessibilityFrame.height ?? 0, 44)
        part("message.show")?.activate()
        try await waitUntil("the room") { self.stage.model?.chat.rid == "random" }
        try await waitUntil("the message has gone") { self.stage.app.messages.current == nil }
    }

    // Pasting

    func testAPictureIsPastedIntoTheSheet() async throws {
        try await open()
        page.field.insertText("draft")
        XCTAssertTrue(page.field.pasteConfiguration?.acceptableTypeIdentifiers.contains("public.image") == true)
        page.field.paste(itemProviders: [try photo("a.jpg")])
        try await sheetIsThere()
        XCTAssertEqual(sheet.files.map(\.source), [.clipboard])
        XCTAssertTrue(page.field.text == "draft", "the field's text is another")
        sheet.close()
        try await nothingIsThere()
        try await settle()
        page.field.paste(itemProviders: [NSItemProvider(object: "words" as NSString), try photo("b.jpg")])
        try await waitUntil("the words") { self.page.field.text.hasSuffix("words") }
        try await settle()
        XCTAssertFalse(sheet.isOpen, "a text stays a text")
    }
}

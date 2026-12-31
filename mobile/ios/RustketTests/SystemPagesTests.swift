import PhotosUI
import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The system's pages for photos and for files, by what they call when the person has chosen. Each comes from another
/// process, a while after it was asked for.
@MainActor
final class SystemPagesTests: SendFilesStageCase {
    private let ways = [FileWay.photos, .files]

    private func listener(of page: UIViewController) -> FileChooser? {
        let delegate: Any? =
            (page as? PHPickerViewController)?.delegate ?? (page as? UIDocumentPickerViewController)?.delegate
        return delegate as? FileChooser
    }

    /// The page of this way, once it stands still.
    private func come(_ way: FileWay, line: UInt = #line) async throws -> UIViewController {
        composer.attaches(way)
        try await waitUntil("\(way): it has come", line: line) {
            self.page.presentedOver.first.map { !$0.isBeingPresented && $0.viewIfLoaded?.window != nil } == true
        }
        // Whoever let go of it too early has done so by then.
        try await settle()
        return try XCTUnwrap(page.presentedOver.first, line: line)
    }

    /// The person does not want any file.
    private func cancel(_ picker: UIViewController) {
        if let picker = picker as? PHPickerViewController {
            picker.delegate?.picker(picker, didFinishPicking: [])
        } else if let picker = picker as? UIDocumentPickerViewController {
            picker.delegate?.documentPickerWasCancelled?(picker)
        }
    }

    private func isFree(line: UInt = #line) async throws {
        try await waitUntil("the button works again", line: line) {
            !self.page.isPresentedOver && !self.stage.app.isRoomCovered && self.page.isFree()
        }
    }

    func testSomebodyListensForAsLongAsThePageIsThere() async throws {
        try await open()
        for way in ways {
            let picker = try await come(way)
            XCTAssertEqual(picker is UIDocumentPickerViewController, way == .files)
            XCTAssertNotNil(listener(of: picker), "\(way): what is chosen there comes to nobody")
            XCTAssertTrue(stage.app.isRoomCovered, "\(way): a message runs out unseen")
            // Pulled down, which tells nobody.
            picker.presentingViewController?.dismiss(animated: false)
            try await isFree()
            XCTAssertFalse(sheet.isOpen)
        }
    }

    func testChosenPhotosComeWithoutTheirPlace() async throws {
        try await open()
        let picker = try await come(.photos)
        // Of the system's own results no test can make one.
        try XCTUnwrap(listener(of: picker)).chose([try photo("a.jpg"), try photo("b.jpg")])
        XCTAssertEqual(sheet.files.map(\.source), [.photos, .photos], "else their place goes out")
        try await sheetIsThere()
        XCTAssertFalse(page.presentedOver.contains { $0 is PHPickerViewController })
        try await waitUntil("the cleaned ones") { self.sheet.files.allSatisfy { $0.sides?.width == 40 } }
    }

    func testAChosenFileComesAndItsCopyGoes() async throws {
        try await open()
        let copy = try source("a.txt", Data("words".utf8))
        let picker = try await come(.files)
        let files = try XCTUnwrap(picker as? UIDocumentPickerViewController)
        files.delegate?.documentPicker?(files, didPickDocumentsAt: [copy])
        try await sheetIsThere()
        XCTAssertEqual(sheet.files.map(\.source), [.files])
        try await waitUntil("it is ready") { self.sheet.files.first?.state == .ready }
        try await waitUntil("the system's copy is gone") { !FileManager.default.fileExists(atPath: copy.path) }
    }

    func testCancelClosesThePageAndTheButtonWorksAgain() async throws {
        try await open()
        for way in ways {
            for _ in 0..<2 {
                cancel(try await come(way))
                try await isFree()
                XCTAssertFalse(sheet.isOpen)
            }
        }
    }

    func testWhatThePagesAreAskedFor() async throws {
        try await open()
        try await choose("a.jpg")
        let photos = FileChooser(.photos, for: sheet)
        let setting = try XCTUnwrap(photos.page as? PHPickerViewController).configuration
        XCTAssertEqual(setting.preferredAssetRepresentationMode, .compatible, "other phones cannot show it")
        XCTAssertEqual(setting.selectionLimit, AttachRules.most - 1)
        XCTAssertEqual(setting.selection, .ordered)
        let files = FileChooser(.files, for: sheet)
        let picker = try XCTUnwrap(files.page as? UIDocumentPickerViewController)
        XCTAssertTrue(picker.allowsMultipleSelection)
        // By its name, since the property is an old one: 0 is `import`, 1 `open`.
        XCTAssertEqual(picker.value(forKey: "documentPickerMode") as? Int, 0, "the file itself and no copy")
    }

    // The room goes

    private func toOtherRoom() throws {
        stage.app.messages.post(
            L10n.mobile_notice_upload_failed, target: PushTarget(account: "a", room: "random", thread: nil))
        stage.app.show(try XCTUnwrap(stage.app.messages.current))
    }

    private var isAnythingOver: Bool { stage.window.rootViewController?.presentedOver.isEmpty == false }

    /// Also one that has not come yet.
    func testAPageGoesWithItsRoom() async throws {
        for way in ways {
            // Nil: it is there; else so long after it was asked for.
            for wait in [nil, .zero, .milliseconds(50), .milliseconds(200)] as [Duration?] {
                let what = "\(way), \(wait.map { "after \($0)" } ?? "there")"
                try await open()
                let old = try XCTUnwrap(stage.model)
                if let wait {
                    composer.attaches(way)
                    try await waitUntil("\(what): asked for") { self.stage.app.isRoomCovered }
                    try await settle(wait)
                } else {
                    _ = try await come(way)
                }
                try toOtherRoom()
                try await waitUntil("\(what): the other room") { self.stage.model !== old && self.stage.page != nil }
                // Only bounds the time in which it may still come.
                try await settle(.seconds(3))
                try await waitUntil("\(what): nothing lies over the other room") { !self.isAnythingOver }
                XCTAssertFalse(stage.app.isRoomCovered, what)
                try await stage.close()
                stage = nil
            }
        }
    }

    func testAPageGoesWhenItsRoomHasEnded() async throws {
        for way in ways {
            try await open()
            _ = try await come(way)
            let window = stage.window
            try room.end(.gone)
            try await waitUntil("\(way): it goes") { window.rootViewController?.presentedOver.isEmpty == true }
            try await stage.close()
            stage = nil
        }
    }

    /// Of a page that the thread hides nothing comes back.
    func testAPageOnItsWayGoesUnderAThread() async throws {
        try await open()
        let model = try XCTUnwrap(stage.model)
        composer.attaches(.photos)
        try await waitUntil("asked for") { self.stage.app.isRoomCovered }
        stage.app.openThread(of: "3", in: model, toWrite: false, atMs: 3000)
        try await waitUntil("the thread") { self.stage.model?.chat.thread != nil }
        try await waitUntil("it has come and gone", timeout: 20) { !model.isUnderSystem && !self.isAnythingOver }
    }

    func testNoFilesAreChosenOverTheCardOfAPerson() async throws {
        try await open()
        let model = try XCTUnwrap(stage.model)
        let people = try XCTUnwrap(stage.app.people)
        // At the last moment: the button's menu has just gone.
        composer.attaches(.photos)
        stage.app.openCard(ofAuthor: "u-bob", in: model)
        XCTAssertNotNil(people.over)
        try await settle()
        XCTAssertFalse(model.isUnderSystem)
        composer.attaches(.photos)
        page.field.paste(itemProviders: [try photo("a.jpg")])
        try await settle()
        XCTAssertFalse(model.isUnderSystem || sheet.isOpen)
        XCTAssertFalse(page.presentedOver.contains { $0 is PHPickerViewController || $0 is SendPage })
        people.closeOver()
        try await isFree()
        cancel(try await come(.photos))
        try await isFree()
    }

    /// The system shows no page over one that is on its way itself.
    func testAPageThatNeverComes() async throws {
        try await open()
        let other = UIViewController()
        camera.isMade = { self.page.present(other, animated: false) }
        composer.attaches(.camera)
        try await waitUntil("something else is there") { other.presentingViewController != nil }
        camera.isMade = {}
        try await settle()
        other.presentingViewController?.dismiss(animated: false)
        try await waitUntil("it is given up", timeout: 30) { !self.stage.app.isRoomCovered }
        try await isFree()
        cancel(try await come(.photos))
        try await isFree()
    }
}

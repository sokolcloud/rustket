import RustketCore
import UIKit
import UniformTypeIdentifiers
import XCTest

@testable import RustketApp
@testable import RustketKit

/// A room on a window with a real folder for the files that are to be sent.
@MainActor
class SendFilesStageCase: XCTestCase {
    var stage: RoomStage!
    /// Where a test puts its files.
    private(set) var files: URL!
    private(set) var room: FakeRoom!

    var sheet: SendSheet { stage.model!.sheet }
    var page: WritingController { stage.page! }
    var composer: ComposerView { page.composer }
    var texts: Texts { stage.shown.texts }

    /// A phone's camera whose photo is a test's.
    final class Camera: PhotoCamera {
        var isThere = true
        var isAllowed: Bool? = true
        var answer = true
        var asked = 0
        var taken: ((TakenPhoto?) -> Void)?
        /// Its page is made, and is about to be shown.
        var isMade: () -> Void = {}

        func ask() async -> Bool {
            asked += 1
            return answer
        }

        func page(taken: @escaping @MainActor (TakenPhoto?) -> Void) -> UIViewController {
            let page = UIViewController()
            page.modalPresentationStyle = .fullScreen
            self.taken = { [weak page] in
                taken($0)
                page?.presentingViewController?.dismiss(animated: true)
            }
            isMade()
            return page
        }
    }

    let camera = Camera()
    private var phones: (any PhotoCamera)?

    override func setUp() async throws {
        try Ear.listen()
        phones = FileChooser.camera
        FileChooser.camera = camera
        files = FileManager.default.temporaryDirectory
            .appendingPathComponent("rustket-send-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: files, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        if let phones { FileChooser.camera = phones }
        (Say.said, Say.told, Say.heard) = (nil, nil, nil)
        if let stage {
            stage.page?.field.resignFirstResponder()
            stage.model?.sheet.close()
            try await waitUntil("nothing lies over the page") { stage.page?.isPresentedOver != true }
            try await stage.close()
        }
        stage = nil
        try? FileManager.default.removeItem(at: files)
    }

    @discardableResult
    func open(
        _ language: TextLanguage = .en, header: RoomHeader? = nil, rows: Int = 30,
        size: UIContentSizeCategory = .large, style: UIUserInterfaceStyle = .light, cleaner: FileCleaner? = nil,
        clock: ModelClock = .system
    ) async throws -> FakeRoom {
        stage = try await RoomStage(
            language, size: size, style: style, clock: clock,
            outgoing: OutgoingFolder(files.appendingPathComponent("outgoing", isDirectory: true)),
            cleaner: cleaner ?? Self.cleaner)
        let timeline = Records.timeline(
            (0..<rows).map {
                Records.message("\($0)", at: Int64($0) * 1000, body: RowRecords.plain("\($0) some words of a message"))
            })
        room = try await stage.open(header.map { timeline.with(header: $0) } ?? timeline)
        return room
    }

    /// Another file with the same bytes.
    static let cleaner: FileCleaner = { file, folder, _ in
        let made = folder.appendingPathComponent("\(UUID().uuidString).jpg")
        try FileManager.default.copyItem(at: file, to: made)
        return CleanedFile(url: made, type: "image/jpeg", ending: "jpg", width: 40, height: 30)
    }

    // What the system would give

    static func picture(_ width: CGFloat, _ height: CGFloat, _ color: UIColor = .systemTeal) -> UIImage {
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        return UIGraphicsImageRenderer(size: CGSize(width: width, height: height), format: format).image {
            color.setFill()
            $0.fill(CGRect(x: 0, y: 0, width: width, height: height))
        }
    }

    func source(_ name: String, _ bytes: Data) throws -> URL {
        let file = files.appendingPathComponent(name)
        try bytes.write(to: file)
        return file
    }

    func provider(
        _ type: String,
        _ load: @escaping @Sendable (@escaping @Sendable (URL?, Bool, (any Error)?) -> Void) -> Void
    ) -> NSItemProvider {
        let provider = NSItemProvider()
        provider.registerFileRepresentation(forTypeIdentifier: type, fileOptions: [], visibility: .all) {
            load($0)
            return nil
        }
        return provider
    }

    func photo(_ name: String, _ color: UIColor = .systemTeal) throws -> NSItemProvider {
        let bytes = try XCTUnwrap(Self.picture(40, 30, color).jpegData(compressionQuality: 0.9))
        let file = try source(name, bytes)
        let provider = provider(UTType.jpeg.identifier) { $0(file, false, nil) }
        provider.suggestedName = (name as NSString).deletingPathExtension
        return provider
    }

    /// As the person chooses them, and all are ready.
    func choose(_ names: String...) async throws {
        let count = sheet.files.count + names.count
        ChosenFiles.take(try names.map { try photo($0) }, from: .photos, into: sheet)
        try await waitUntil("the files are ready") {
            self.sheet.files.filter { $0.state == .ready }.count == count
        }
    }

    // What is on screen

    func part(_ id: String) -> Ear.Element? { Ear.element(id, in: stage.window) }

    /// The sheets with files that are on screen or on their way.
    var sheets: [SendPage] { page.presentedOver.compactMap { $0 as? SendPage } }

    func sheetIsThere() async throws {
        try await waitUntil("the sheet") {
            self.sheets.count == 1 && self.sheets[0].viewIfLoaded?.window != nil && !self.sheets[0].isBeingPresented
                && self.part("send.cancel") != nil
        }
    }

    func nothingIsThere() async throws {
        try await waitUntil("nothing lies over the page") { !self.page.isPresentedOver }
    }

    var isKeyboardUp: Bool {
        page.view.keyboardLayoutGuide.layoutFrame.height > page.view.safeAreaInsets.bottom + 100
    }

    /// Only bounds the time in which something must not happen.
    func settle(_ time: Duration = .milliseconds(400)) async throws { try await Task.sleep(for: time) }
}

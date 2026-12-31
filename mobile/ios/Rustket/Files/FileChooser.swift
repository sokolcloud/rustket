import AVFoundation
import PhotosUI
import RustketKit
import UIKit
import UniformTypeIdentifiers

/// Where the button beside the field gets its files from.
enum FileWay {
    case photos, camera, files
}

/// What the phone has to take a photo with. A test has one of its own.
@MainActor
protocol PhotoCamera {
    var isThere: Bool { get }
    /// Nil: the person has not been asked yet.
    var isAllowed: Bool? { get }
    /// The system asks.
    func ask() async -> Bool
    /// The page with which one photo is taken. `taken` gets it with what the camera knows of it, or nil: none was.
    func page(taken: @escaping @MainActor (TakenPhoto?) -> Void) -> UIViewController
}

struct TakenPhoto: @unchecked Sendable, Unprinted {
    let image: UIImage
    /// As `UIImagePickerController.InfoKey.mediaMetadata` has it. Only read.
    let facts: [String: Any]
}

/// One of the system's pages on which files are chosen, and the way of what was chosen into the sheet. The page does not
/// keep it: whoever shows the page has to, until that has gone.
@MainActor
final class FileChooser: NSObject {
    static var camera: any PhotoCamera = PhoneCamera()

    private let sheet: SendSheet
    let page: UIViewController
    /// The person has chosen, or does not want to: the page is to go.
    private(set) var isOver = false
    /// Nobody else closes the page then.
    var ended: () -> Void = {}

    init(_ way: FileWay, for sheet: SendSheet) {
        self.sheet = sheet
        switch way {
        case .photos:
            var setting = PHPickerConfiguration()
            setting.selectionLimit = max(1, AttachRules.most - sheet.files.count)
            setting.filter = .any(of: [.images, .videos])
            setting.selection = .ordered
            // Else a photo or a film may come in a format that other phones cannot show.
            setting.preferredAssetRepresentationMode = .compatible
            page = PHPickerViewController(configuration: setting)
        case .files:
            let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.item], asCopy: true)
            picker.allowsMultipleSelection = true
            page = picker
        case .camera:
            page = Self.camera.page { [weak sheet] photo in
                if let photo, let sheet { ChosenFiles.take(photo, into: sheet) }
            }
        }
        super.init()
        (page as? PHPickerViewController)?.delegate = self
        (page as? UIDocumentPickerViewController)?.delegate = self
    }
}

extension FileChooser: PHPickerViewControllerDelegate {
    func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
        chose(results.map(\.itemProvider))
    }

    /// Of the page for photos and films.
    func chose(_ photos: [NSItemProvider]) {
        // First: a page that asks for the sheet finds it open once this one has gone.
        ChosenFiles.take(photos, from: .photos, into: sheet)
        isOver = true
        ended()
    }
}

/// The system closes this page itself.
extension FileChooser: UIDocumentPickerDelegate {
    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        ChosenFiles.take(urls, into: sheet)
        isOver = true
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) { isOver = true }
}

/// Fills the places of the sheet: each of them ends in `take` or in `fail`.
enum ChosenFiles {
    @MainActor
    static func take(_ providers: [NSItemProvider], from source: FileSource, into sheet: SendSheet) {
        for (seat, provider) in zip(sheet.expect(providers.count, from: source), providers) {
            fill(seat, from: provider, source)
        }
    }

    private static func fill(_ seat: FileSeat, from provider: NSItemProvider, _ source: FileSource) {
        let given = provider.suggestedName
        // The clipboard's file is called by a random word: one that nobody named is called by its kind.
        let name = source == .clipboard ? given ?? "" : nil
        guard let type = type(of: provider.registeredTypeIdentifiers) else { return seat.fail(name: given) }
        let watch = Watch()
        let progress = provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { file, _ in
            watch.end()
            // The system takes its file away as soon as this returns.
            guard let file else { return seat.fail(name: given) }
            seat.take(file, name: name, type: type.preferredMIMEType)
        }
        watch.follow(progress) { seat.progress($0) }
        seat.onStop { progress.cancel() }
    }

    /// The picture, also of a Live Photo, whose film stays here; else the film. Nil: it is neither.
    static func type(of identifiers: [String]) -> UTType? {
        let types = identifiers.compactMap { UTType($0) }.filter { $0.preferredMIMEType != nil }
        return types.first { $0.conforms(to: .image) } ?? types.first { $0.conforms(to: .movie) }
    }

    @MainActor
    static func take(_ files: [URL], into sheet: SendSheet) {
        let seats = sheet.expect(files.count, from: .files)
        for (number, file) in files.enumerated() {
            let seat = number < seats.count ? seats[number] : nil
            Task.detached {
                defer { drop(file) }
                let type = (try? file.resourceValues(forKeys: [.contentTypeKey]))?.contentType
                seat?.take(file, type: type?.preferredMIMEType)
            }
        }
    }

    /// The copies that nobody took before an earlier process ended. To be called before a page can be shown.
    static func sweep(of bundle: String? = Bundle.main.bundleIdentifier) {
        guard let bundle else { return }
        // So the system names its folder for them.
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("\(bundle)-Inbox", isDirectory: true)
        let left = try? FileManager.default.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)
        for file in left ?? [] { drop(file) }
    }

    /// The system's page leaves a copy in the app's folder for passing files (`asCopy`), and nobody else deletes it.
    /// What lies elsewhere is not ours.
    private static func drop(_ file: URL) {
        let folder = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().pathComponents
        let path = file.resolvingSymlinksInPath().pathComponents
        guard path.count > folder.count, path.starts(with: folder) else { return }
        // One that is gone already is as good.
        try? FileManager.default.removeItem(at: file)
    }

    @MainActor
    static func take(_ photo: TakenPhoto, into sheet: SendSheet) {
        guard let seat = sheet.expect(1, from: .camera).first else { return }
        let name = name(of: .now)
        Task.detached {
            guard let bytes = jpeg(photo) else { return seat.fail() }
            seat.take(bytes, name: name, type: UTType.jpeg.preferredMIMEType)
        }
    }

    /// By the phone's clock, as other cameras name theirs.
    static func name(of date: Date, zone: TimeZone = .current) -> String {
        let format = DateFormatter()
        format.locale = Locale(identifier: "en_US_POSIX")
        format.timeZone = zone
        format.dateFormat = "yyyyMMdd_HHmmss"
        return "IMG_\(format.string(from: date)).jpg"
    }

    /// With its date, and with its turn beside the pixels, which stay as the camera has them.
    static func jpeg(_ photo: TakenPhoto) -> Data? {
        guard let image = photo.image.cgImage else { return nil }
        let data = NSMutableData()
        guard
            let file = CGImageDestinationCreateWithData(data, UTType.jpeg.identifier as CFString, 1, nil)
        else { return nil }
        var facts = photo.facts
        facts[kCGImagePropertyOrientation as String] = photo.image.imageOrientation.inFile.rawValue
        facts[kCGImageDestinationLossyCompressionQuality as String] = 0.9
        CGImageDestinationAddImage(file, image, facts as CFDictionary)
        return CGImageDestinationFinalize(file) ? data as Data : nil
    }

    /// Hands on how much of a file the system has brought.
    private final class Watch: @unchecked Sendable {
        private let lock = NSLock()
        private var seen: NSKeyValueObservation?
        private var isOver = false

        func follow(_ progress: Progress, _ tell: @escaping @Sendable (Double) -> Void) {
            let new = progress.observe(\.fractionCompleted) { progress, _ in tell(progress.fractionCompleted) }
            lock.withLock { if !isOver { seen = new } }
        }

        func end() { lock.withLock { (isOver, seen) = (true, nil) } }
    }
}

extension UIImage.Orientation {
    fileprivate var inFile: CGImagePropertyOrientation {
        switch self {
        case .up: .up
        case .down: .down
        case .left: .left
        case .right: .right
        case .upMirrored: .upMirrored
        case .downMirrored: .downMirrored
        case .leftMirrored: .leftMirrored
        case .rightMirrored: .rightMirrored
        @unknown default: .up
        }
    }
}

/// The phone's own.
private struct PhoneCamera: PhotoCamera {
    var isThere: Bool { UIImagePickerController.isSourceTypeAvailable(.camera) }

    var isAllowed: Bool? {
        switch AVCaptureDevice.authorizationStatus(for: .video) {
        case .authorized: true
        case .notDetermined: nil
        default: false
        }
    }

    func ask() async -> Bool { await AVCaptureDevice.requestAccess(for: .video) }

    func page(taken: @escaping @MainActor (TakenPhoto?) -> Void) -> UIViewController {
        let page = CameraPage()
        page.taken = taken
        page.sourceType = .camera
        page.mediaTypes = [UTType.image.identifier]
        page.modalPresentationStyle = .fullScreen
        page.delegate = page
        return page
    }
}

private final class CameraPage: UIImagePickerController, UIImagePickerControllerDelegate, UINavigationControllerDelegate
{
    var taken: (TakenPhoto?) -> Void = { _ in }

    func imagePickerController(
        _ picker: UIImagePickerController, didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]
    ) {
        let image = info[.originalImage] as? UIImage
        ends(image.map { TakenPhoto(image: $0, facts: info[.mediaMetadata] as? [String: Any] ?? [:]) })
    }

    func imagePickerControllerDidCancel(_ picker: UIImagePickerController) { ends(nil) }

    private func ends(_ photo: TakenPhoto?) {
        taken(photo)
        presentingViewController?.dismiss(animated: true)
    }
}

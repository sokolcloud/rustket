import AVKit
import QuickLook
import RustketCore
import RustketKit
import SwiftUI
import UIKit

/// The pages that show a file over a room, but for the system's sheet (`ViewerShare`).
@MainActor
enum FilePages {
    static let id = "file.page"

    /// `isWanted`, `closed`: as of `SheetPage`. `open`: a link in the file was tapped. `share`: in place of this page.
    /// `ends`: nothing of it works on.
    static func made(
        _ handed: HandedFile, of files: RoomFiles, _ drawing: TimelineDrawing, isWanted: @escaping () -> Bool,
        closed: @escaping () -> Void, open: @escaping (URL) -> Void, share: @escaping () -> Void
    ) -> (page: UIViewController, ends: () -> Void) {
        switch handed.how {
        case .system(let copy), .share(let copy):
            return (
                SystemPage(copy, title: handed.title, isWanted: isWanted, closed: closed, open: open), {}
            )
        case .video(let file):
            let film = Film(file) { [weak files] in files?.fails(handed.number) }
            return (film.page, { film.ends() })
        case .player:
            return (
                hosted(L10n.preview_audio, drawing, isWanted, closed) { [weak files] in
                    if let files { PlayerPage(files: files, handed: handed) }
                }, {}
            )
        case .unreadable:
            return (
                hosted(L10n.room_render_file, drawing, isWanted, closed) {
                    UnreadablePage(handed: handed, share: share)
                }, {}
            )
        }
    }

    private static func hosted(
        _ title: LocalizedText, _ drawing: TimelineDrawing, _ isWanted: @escaping () -> Bool,
        _ closed: @escaping () -> Void, @ViewBuilder _ content: @escaping () -> some View
    ) -> UIViewController {
        HostedPage(
            SheetFrame(title: title, closeId: "file.close", close: closed) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) { content() }
                        .padding(20)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }.environment(\.texts, drawing.texts), id: id, isWanted: isWanted, closed: closed)
    }
}

/// The system's own page for files. It changes nothing in one, and opens none of its links by itself.
private final class SystemPage: QLPreviewController, QLPreviewControllerDataSource,
    @preconcurrency QLPreviewControllerDelegate
{
    /// UIKit may print it.
    private final class Item: NSObject, QLPreviewItem {
        let previewItemURL: URL?
        let previewItemTitle: String?

        init(_ copy: URL, _ title: String) { (previewItemURL, previewItemTitle) = (copy, title) }

        override var description: String { "file" }
        override var debugDescription: String { "file" }
    }

    private let item: Item
    private let isWanted: () -> Bool
    private let closed: () -> Void
    private let open: (URL) -> Void

    init(
        _ copy: URL, title: String, isWanted: @escaping () -> Bool, closed: @escaping () -> Void,
        open: @escaping (URL) -> Void
    ) {
        (item, self.isWanted, self.closed, self.open) = (Item(copy, title), isWanted, closed, open)
        super.init(nibName: nil, bundle: nil)
        dataSource = self
        delegate = self
        modalPresentationStyle = .fullScreen
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.accessibilityIdentifier = FilePages.id
    }

    /// However late the system has shown it.
    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        if !isWanted() { RoomOver.leave(self, keepsAsking: true) }
    }

    func numberOfPreviewItems(in controller: QLPreviewController) -> Int { 1 }

    func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> any QLPreviewItem { item }

    func previewController(
        _ controller: QLPreviewController, editingModeFor previewItem: any QLPreviewItem
    ) -> QLPreviewItemEditingMode { .disabled }

    func previewController(
        _ controller: QLPreviewController, shouldOpen url: URL, for item: any QLPreviewItem
    ) -> Bool {
        if LinkRules.opens(url.absoluteString) { open(url) }
        return false
    }

    func previewControllerDidDismiss(_ controller: QLPreviewController) { closed() }
}

extension SystemPage: CustomReflectable {
    /// `dump` would print the file's name.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// A film from its file, on the system's player.
@MainActor
private final class Film {
    let page = AVPlayerViewController()
    private let player: AVPlayer
    private let breaks: () -> Void
    private var watch: NSKeyValueObservation?
    private var stop: (any NSObjectProtocol)?
    private var hasEnded = false

    init(_ file: LocalFile, breaks: @escaping () -> Void) {
        self.breaks = breaks
        let item = AVPlayerItem(asset: file.film)
        player = AVPlayer(playerItem: item)
        player.allowsExternalPlayback = false
        page.player = player
        page.allowsPictureInPicturePlayback = false
        page.updatesNowPlayingInfoCenter = false
        page.modalPresentationStyle = .fullScreen
        page.view.accessibilityIdentifier = FilePages.id
        PhoneAudio.begins()
        watch = item.observe(\.status) { [weak self] item, _ in
            guard item.status == .failed else { return }
            Task { @MainActor in self?.breaks() }
        }
        // One that is cut off stands black, or still, for its whole length first.
        stop = NotificationCenter.default.addObserver(
            forName: AVPlayerItem.failedToPlayToEndTimeNotification, object: item, queue: .main
        ) { [weak self] _ in MainActor.assumeIsolated { self?.breaks() } }
        player.play()
    }

    func ends() {
        guard !hasEnded else { return }
        hasEnded = true
        watch?.invalidate()
        if let stop { NotificationCenter.default.removeObserver(stop) }
        player.pause()
        player.replaceCurrentItem(with: nil)
        PhoneAudio.ends()
    }
}

private struct PlayerPage: View, Unprinted {
    let files: RoomFiles
    let handed: HandedFile

    @Environment(\.texts) private var texts

    var body: some View {
        let phase = files.sound(at: handed.place)
        Text(verbatim: handed.title).font(.headline).whole()
        if phase == .failed { ErrorLine(sentence: SoundModel.words).accessibilityIdentifier("file.said") }
        Button {
            files.playHanded()
        } label: {
            Image(systemName: phase == .playing ? "pause.circle.fill" : "play.circle.fill")
                .font(.system(.largeTitle))
                .frame(minWidth: 60, minHeight: 60)
                .contentShape(.rect)
        }
        .buttonStyle(.borderless)
        .frame(maxWidth: .infinity)
        .accessibilityLabel(Text(verbatim: texts.resolve(FileWords.tap(.audio, .idle, phase))))
        .accessibilityIdentifier("player.play")
        SoundBar(files: files, place: handed.place)
    }
}

private struct UnreadablePage: View, Unprinted {
    let handed: HandedFile
    let share: () -> Void

    @Environment(\.texts) private var texts

    var body: some View {
        Text(verbatim: handed.title).font(.headline).whole()
        if let words = handed.words {
            Text(verbatim: texts.resolve(words)).whole().accessibilityIdentifier("file.said")
        }
        Button(action: share) {
            Label {
                Text(verbatim: texts.resolve(L10n.mobile_files_share)).whole()
            } icon: {
                Image(systemName: MenuEntry.shareSymbol)
            }
            .frame(minHeight: SheetFrame<EmptyView>.finger)
            .contentShape(.rect)
        }
        .buttonStyle(.borderless)
        .accessibilityIdentifier("file.share")
    }
}

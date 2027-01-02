import Observation
import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The app's rooms on a window, over a core without a server, with a room open.
@MainActor
final class RoomStage {
    @Observable final class Shown {
        var texts: Texts
        var phase = ScenePhase.active
        /// The links that went to the system, and whether it has an app for them.
        @ObservationIgnored var links: [URL] = []
        @ObservationIgnored var opensLinks = true

        init(_ language: TextLanguage) {
            texts = Texts(directory: KitFiles.strings, language: language) { XCTFail($0) }
        }
    }

    private struct Root: View {
        let app: AppModel
        let shown: Shown
        let pictures: PictureLoaders?
        let notices: NoticesFile?

        var body: some View {
            Group {
                if let pictures {
                    ScreenView(app: app, pictures: pictures)
                } else if let account = app.selectedAccount {
                    HomeStack(title: nil, app: app, account: account).id(account.id)
                }
            }
            .modifier(MessageBar(messages: app.messages, covered: false))
            .environment(\.showsMessage) { app.show($0) }
            .environment(\.texts, shown.texts)
            .environment(\.notices, notices)
            .environment(\.scenePhase, shown.phase)
            .environment(
                \.openURL,
                OpenURLAction { [shown] link in
                    shown.links.append(link)
                    return shown.opensLinks ? .handled : .discarded
                })
        }
    }

    nonisolated static let rid = "general"

    let account = FakeAccount("a")
    /// Another workspace, with a room of the same id.
    let other = FakeAccount("b")
    let core: FakeCore
    let app: AppModel
    let shown: Shown
    let window: UIWindow
    private(set) var recorder: TimelineRecorder?
    private var revision: UInt64 = 10
    private let start = Date()

    /// `pictures`: with the app's own root around the rooms, which gives them these. `notices`: never the bundle's.
    /// `disk`: for the files of messages; `outgoing`, `cleaner`: for those that are sent.
    init(
        _ language: TextLanguage = .en, rooms: [RoomRow] = [Records.row(RoomStage.rid), Records.row("random")],
        size: UIContentSizeCategory = .large, style: UIUserInterfaceStyle = .light, hasOther: Bool = false,
        clock: ModelClock = .system, texts: (any TextFiles)? = nil, push: (any PushPlatform)? = nil,
        pictures: PictureLoaders? = nil, notices: NoticesFile? = nil, disk: any FileDisk = NoDisk(),
        outgoing: any OutgoingDisk = NoOutgoing(), cleaner: FileCleaner? = nil, sound: (any SoundDriver)? = nil
    ) async throws {
        for (id, account) in [("a", account), ("b", other)] {
            account.set(Records.info(id, username: "maya"))
            account.set(Records.state(2, id: id, phase: .signedIn, connection: .online, user: "maya"))
            account.set(
                RoomListSnapshot(
                    revision: 2, filter: "", loaded: true,
                    sections: [
                        RoomSection(id: "all", kind: nil, title: .verbatim(text: "All"), rooms: rooms, folded: nil)
                    ]))
        }
        core = FakeCore(hasOther ? [account, other] : [account])
        app = AppModel(
            core: core, pictures: pictures?.avatars, messagePictures: pictures?.messages,
            emojiPictures: pictures?.emoji, clock: clock, texts: texts, disk: disk, outgoing: outgoing,
            cleaner: cleaner, sound: sound, push: push, pushName: "app",
            log: { _ in })
        shown = Shown(language)
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        app.launch()
        app.scene(.active)
        try await waitUntil("the rooms") { self.app.screen == .home(id: "a") }
        window.traitOverrides.preferredContentSizeCategory = size
        window.overrideUserInterfaceStyle = style
        window.rootViewController = UIHostingController(
            rootView: Root(app: app, shown: shown, pictures: pictures, notices: notices))
        // Of a window that is not the key one nothing counts as read.
        window.makeKeyAndVisible()
    }

    /// Whether a page is on its way.
    private var isSliding: Bool {
        var left = [window.rootViewController].compactMap { $0 }
        while let next = left.popLast() {
            if next.transitionCoordinator != nil { return true }
            left += next.children + [next.presentedViewController].compactMap { $0 }
        }
        return false
    }

    func close() async throws {
        recorder?.stop()
        recorder = nil
        // The keyboard goes with a page that slides. Without a window for the way's end it would never move again, in no
        // test of this process.
        try await waitUntil("no page on its way") { !self.isSliding }
        if window.windowScene?.interfaceOrientation.isLandscape == true { try await turn(.portrait) }
        window.leave()
        await app.close()
        try checkNoCircle(since: start)
    }

    /// Opens the page; its room answers with what the test publishes.
    @discardableResult
    func open(_ timeline: TimelineSnapshot? = nil, rid: String = RoomStage.rid) async throws -> FakeRoom {
        // Before that the app takes no tap on them. A page that a finger takes back is not in `page` from the first move.
        try await waitUntil("the rooms are in front") {
            if case .home(let id) = self.app.screen { self.app.showsRooms(of: id) } else { false }
        }
        app.open(.room(rid: rid))
        try await waitUntil("the room is open") { self.model?.phase == .open && self.page != nil }
        let room = try XCTUnwrap(account.opened.last)
        if let timeline { try await publish(timeline, in: room) }
        return room
    }

    var model: RoomModel? {
        guard case .chat(let chat)? = app.places.last else { return nil }
        return app.room(chat)
    }

    /// The newest one with another header.
    func lastTimeline(header: RoomHeader) throws -> TimelineSnapshot {
        try XCTUnwrap(model?.newest).with(header: header)
    }

    func publish(_ timeline: TimelineSnapshot, in room: FakeRoom) async throws {
        try room.publish(timeline)
        try await waitUntil("the timeline is taken") {
            self.model?.header == timeline.header && self.model?.view.epoch == timeline.epoch
                && self.model?.typing == timeline.typing
                && self.model?.view.lines.filter(\.isMessage).count
                    == timeline.rows.count + (timeline.thread?.parent == nil ? 0 : 1)
        }
        if !timeline.rows.isEmpty { try await list() }
    }

    func connect(_ connection: Connection, saved: SavedData? = nil) throws {
        revision += 1
        account.set(
            Records.state(revision, id: "a", phase: .signedIn, connection: connection, user: "maya", saved: saved))
        try account.publish()
    }

    // The list

    /// Waits until the list is on screen, and records it.
    @discardableResult
    func list() async throws -> TimelineController {
        try await waitUntil("the list") { self.controller.map { !$0.view.isHidden } ?? false }
        let controller = try XCTUnwrap(controller)
        if recorder == nil || recorded !== controller {
            recorder?.stop()
            recorder = TimelineRecorder(controller)
            recorded = controller
            recorder?.start()
        }
        try await frames(30)
        return controller
    }

    private weak var recorded: TimelineController?

    func stopRecording() {
        recorder?.stop()
        recorder = nil
    }

    /// Nil: there is no list on the page.
    var controller: TimelineController? { Self.find(window) }

    /// The newest page of a room, with its list or without.
    var page: WritingController? {
        func all(_ controller: UIViewController) -> [WritingController] {
            (controller as? WritingController).map { [$0] } ?? controller.children.flatMap(all)
        }
        return window.rootViewController.map(all)?.last
    }

    /// The page is on screen, and a finger on its field finds it.
    private var isFieldThere: Bool {
        guard let page, let window = page.view.window, page.transitionCoordinator == nil else { return false }
        let field = page.field
        let middle = field.convert(CGPoint(x: field.bounds.midX, y: field.bounds.midY), to: nil)
        return field.isEditable && window.hitTest(middle, with: nil)?.isDescendant(of: field) == true
    }

    /// Asks for the keyboard no earlier than a person can. What the model has taken is on the page only with its next
    /// layout, and until a room says that one may write the field is hidden: given the cursor then, it would let go of
    /// it again when it comes, by the rule for a text that could only be read.
    func openKeyboard() async throws {
        try await waitUntil("the field") { self.isFieldThere }
        let page = try XCTUnwrap(page)
        XCTAssertTrue(page.field.becomeFirstResponder())
        try await waitUntil("the keyboard") {
            page.view.keyboardLayoutGuide.layoutFrame.height > page.view.safeAreaInsets.bottom + 100
                && !page.isUnderWay
        }
    }

    private static func find(_ view: UIView) -> TimelineController? {
        if view is UICollectionView, view.accessibilityIdentifier == "timeline" {
            return view.next as? TimelineController
        }
        return view.subviews.lazy.compactMap(find).first
    }

    func frames(_ count: Int) async throws {
        guard let recorder else { return }
        let end = recorder.ticks + count
        try await waitUntil("\(count) frames") { recorder.ticks >= end }
    }

    func now() throws -> TimelineRecorder.Frame {
        try XCTUnwrap(TimelineRecorder.frame(of: try XCTUnwrap(controller)))
    }

    /// Until UIKit has laid out what the test has changed by hand.
    func pause() async throws { try await Task.sleep(for: .milliseconds(100)) }

    func turn(_ to: UIInterfaceOrientationMask) async throws {
        let scene = try XCTUnwrap(window.windowScene)
        scene.ask(toTurn: to)
        try await waitUntil("the phone is turned") {
            scene.interfaceOrientation.isLandscape == (to != .portrait)
                && (self.window.bounds.width > self.window.bounds.height) == (to != .portrait)
        }
        if recorder != nil { try await frames(70) }
    }

    func picture() -> UIImage {
        UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
            window.drawHierarchy(in: window.bounds, afterScreenUpdates: true)
        }
    }
}

extension TimelineSnapshot {
    /// The same timeline with something else in it.
    func with(
        rows: [MessageRow]? = nil, typing: LocalizedText? = nil, header: RoomHeader? = nil
    ) -> TimelineSnapshot {
        TimelineSnapshot(
            rid: rid, epoch: epoch, version: version + 1, header: header ?? self.header, rows: rows ?? self.rows,
            hasMoreBefore: hasMoreBefore, loadingBefore: loadingBefore, firstPageLoaded: firstPageLoaded,
            historyError: historyError, unreadDividerId: unreadDividerId, typing: typing, reading: reading,
            firstUnreadId: firstUnreadId, thread: thread, savedRows: savedRows, viewing: viewing,
            loadedFromMs: loadedFromMs)
    }
}

extension RoomHeader {
    func with(
        name: String? = nil, kind: RoomKind? = nil, send: SendAvailability? = nil, dmStatus: PresenceStatus? = nil
    ) -> RoomHeader {
        RoomHeader(
            name: name ?? self.name, kind: kind ?? self.kind, avatarUrl: avatarUrl, topic: topic,
            send: send ?? self.send, canReact: canReact, dmStatus: dmStatus ?? self.dmStatus, threads: threads,
            threadsUnread: threadsUnread, unreadThreads: unreadThreads, upload: upload, uploadMaxBytes: uploadMaxBytes,
            join: join, detailsDigest: detailsDigest, encryption: encryption, videoCall: videoCall)
    }
}

extension [TimelineRecorder.Frame] {
    /// From the first to the last. How many there are in that time depends on the machine.
    var duration: CFTimeInterval {
        guard let first, let last else { return 0 }
        return last.time - first.time
    }
}

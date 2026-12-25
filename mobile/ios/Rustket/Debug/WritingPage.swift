#if DEBUG
    import RustketCore
    @testable import RustketKit
    import SwiftUI
    import UIKit

    /// Plain English: this page is never in a release, and no text key is made for a trial.
    private enum TrialWords {
        static let room = "general"
        static let field = "Message"
        static let send = "Send"
        static let hide = "Hide keyboard"
        static let strip = "No connection"
        static let reply = "Reply"
        static let copy = "Copy"
        static let oneText = "one text"
        static let twoTexts = "two texts"
        static let typing = "Leo is typing…"
        static let error = "Cannot reach the server. The message is still here."
        static let waits = "The message before this one is still on its way."
        static let note = "Only moderators can write in this room."
        static let newest = "To the newest message"
    }

    /// `RUSTKET_UI_WRITING`: the list and the field over made messages, for the walks; no core is needed.
    struct WritingTrial: View {
        enum Host: String {
            /// The page in a `UINavigationController`.
            case uikit
            /// The page as SwiftUI holds it, in a `PageStack`.
            case swiftui
            /// `WritingPlainPage`, to compare with.
            case plain
        }

        let host: Host
        @State private var path = [0]

        var body: some View {
            switch host {
            case .uikit: Stack().ignoresSafeArea()
            case .plain: PlainPage().ignoresSafeArea()
            case .swiftui:
                PageStack(path: $path) {
                    Color(.systemGroupedBackground)
                        .navigationDestination(for: Int.self) { _ in
                            Page().ignoresSafeArea()
                                .navigationTitle(Text(verbatim: TrialWords.room))
                                .navigationBarTitleDisplayMode(.inline)
                                .toolbar { ToolbarItemGroup { tools } }
                        }
                }
            }
        }

        private var tools: some View {
            ForEach(WritingTrialRoom.Tool.allCases, id: \.self) { tool in
                Button {
                    WritingTrialRoom.shared.use(tool)
                } label: {
                    Image(systemName: tool.image)
                }
                .accessibilityIdentifier(tool.rawValue)
            }
        }

        private struct Stack: UIViewControllerRepresentable {
            func makeUIViewController(context: Context) -> UINavigationController {
                let first = UIViewController()
                first.view.backgroundColor = .systemGroupedBackground
                let stack = UINavigationController(rootViewController: first)
                let page = WritingTrialRoom.shared.page
                page.navigationItem.title = TrialWords.room
                page.navigationItem.rightBarButtonItems = WritingTrialRoom.Tool.allCases.map { tool in
                    let action = UIAction(image: UIImage(systemName: tool.image)) { _ in
                        WritingTrialRoom.shared.use(tool)
                    }
                    let button = UIBarButtonItem(primaryAction: action)
                    button.accessibilityIdentifier = tool.rawValue
                    return button
                }
                stack.pushViewController(page, animated: false)
                return stack
            }

            func updateUIViewController(_ stack: UINavigationController, context: Context) {}
        }

        private struct PlainPage: UIViewControllerRepresentable {
            func makeUIViewController(context: Context) -> WritingPlainPage { WritingPlainPage() }
            func updateUIViewController(_ page: WritingPlainPage, context: Context) {}
        }

        private struct Page: UIViewControllerRepresentable {
            func makeUIViewController(context: Context) -> WritingController { WritingTrialRoom.shared.page }
            func updateUIViewController(_ page: WritingController, context: Context) {}
        }
    }

    /// 400 made messages. What is sent becomes one more.
    @MainActor
    final class WritingTrialRoom: NSObject, UIContextMenuInteractionDelegate {
        static let shared = WritingTrialRoom()
        let page: WritingController
        /// What stands in the composer.
        private var value = ComposerValue(
            words: ComposerValue.Words(field: TrialWords.field, send: TrialWords.send, hide: TrialWords.hide))
        private var state = 0
        private var view = RustketKit.TimelineView.empty
        private let drawing = TimelineDrawing(
            texts: Texts(directory: KitFiles.strings, language: .en) { _ in },
            formats: RoomFormats(.en, zone: .gmt, phone: Locale(identifier: "en_GB")), acts: TimelineActs())
        private var texts: [String]
        private var number = 0
        /// What the page was told of the field.
        private var typed = ""
        private var cuts = 0
        private let strip = UILabel()
        private lazy var stripHeight = strip.heightAnchor.constraint(equalToConstant: 60)

        override init() {
            texts = (0..<400).map { number in
                let mix = (number * 7919 + 104_729) % 1000
                let lines = mix % 17 == 0 ? 12 : 1 + mix % 4
                return (0..<lines).map { "Message \(number), line \($0 + 1) of \(lines)" }.joined(separator: "\n")
            }
            page = WritingController(TimelineController(drawing))
            super.init()
            show()
            page.loadViewIfNeeded()
            page.show(value)
            page.toNewest = { [weak self] in
                self?.page.timeline?.go(to: ScrollTarget(number: (self?.number ?? 0) + 1_000_000, place: .newest))
                self?.change { $0.newest = nil }
            }
            page.field.typed = { [weak self] text, _, _ in self?.typed = text }
            page.field.sent = { [weak self] text, _ in
                guard let self else { return }
                // The walk asks for it: the text itself is only in the new line.
                let told = typed == text ? TrialWords.oneText : TrialWords.twoTexts
                change { $0.words.sendState = told }
                typed = ""
                texts.append(text)
                show()
            }
            if LaunchOptions.current.onlyLetters { page.field.autocorrectionType = .no }
            page.field.wasCut = { [weak self] in
                guard let self else { return }
                cuts += 1
                page.hideButton.accessibilityValue = String(cuts)
            }
            if let room = LaunchOptions.current.roomLeft {
                typed = String(String(repeating: "so and I ", count: 4000).suffix(FieldRules.most - room))
                page.field.write(typed, version: 1)
                // Where the walk's tap puts the cursor is anywhere in it.
                NotificationCenter.default.addObserver(
                    self, selector: #selector(goToTheEnd), name: UIResponder.keyboardDidShowNotification, object: nil)
            }
            page.timeline?.view.addInteraction(UIContextMenuInteraction(delegate: self))
            makeStrip()
        }

        @objc private func goToTheEnd() {
            page.field.selectedRange = NSRange(location: page.field.textStorage.length, length: 0)
        }

        private func show() {
            number += 1
            let context = RowContext(
                RoomHeader(
                    name: "general", kind: .channel, avatarUrl: "", topic: nil, send: .allowed, canReact: true,
                    dmStatus: nil, threads: true, threadsUnread: nil, unreadThreads: [], upload: .allowed,
                    uploadMaxBytes: nil, join: nil, detailsDigest: 0,
                    encryption: RoomEncryption(encrypted: false, key: .off, body: nil, sending: .off)),
                formats: drawing.formats.rows, texts: drawing.texts, me: "maya", now: Date(timeIntervalSince1970: 1000))
            var lines = [TimelineLine(id: TimelineLines.top, atMs: 0, isMessage: false)]
            var items: [String: TimelineItem] = [:]
            for (index, text) in texts.enumerated() {
                let id = TimelineLines.id(ofMessage: "\(index)")
                let atMs = Int64(index) * 1000
                lines.append(TimelineLine(id: id, atMs: atMs, startsGroup: index % 3 == 0 || index >= 400))
                items[id] = .message(RowValue(row(index, text, atMs), in: context))
            }
            view = RustketKit.TimelineView(
                epoch: 1, number: number, viewing: 1, lines: lines, items: items, top: (.start, false), tapped: nil)
            page.timeline?.show(view)
        }

        private func change(_ change: (inout ComposerValue) -> Void) {
            change(&value)
            page.show(value)
        }

        private func row(_ index: Int, _ text: String, _ atMs: Int64) -> MessageRow {
            let span = TextSpan(
                text: text, bold: false, italic: false, strike: false, code: false, spoiler: false, link: nil,
                mention: nil, emoji: nil, timestampMs: nil)
            let isMe = index >= 400
            return MessageRow(
                id: "\(index)", revision: 1, tsMs: atMs,
                author: Author(
                    userId: isMe ? "maya" : "bob", username: isMe ? "maya" : "bob", name: isMe ? "Maya" : "Bob",
                    avatarUrl: "", isMe: isMe),
                body: .rich(
                    text: RichText(blocks: [TextBlock(kind: .paragraph, quoteDepth: 0, spans: [span])]), textCut: false),
                edited: false, thread: nil, tmid: nil, inThread: nil, attachments: [], moreAttachments: 0,
                partHidden: false, reactions: [], moreReactions: 0, delivery: .sent, ephemeral: false, encrypted: nil,
                collapsed: nil, call: nil, followsPrevious: false)
        }

        /// What the walk can tap.
        enum Tool: String, CaseIterable {
            case middle = "writing.middle"
            case write = "writing.write"
            case strip = "writing.strip"
            /// The next of: an error and somebody who types; something on its way; no field; nothing.
            case line = "writing.line"
            /// The list goes, or another one comes.
            case list = "writing.list"

            var image: String {
                switch self {
                case .middle: "arrow.up.to.line"
                case .write: "pencil"
                case .strip: "rectangle.topthird.inset.filled"
                case .line: "text.bubble"
                case .list: "list.bullet"
                }
            }
        }

        func use(_ tool: Tool) {
            switch tool {
            case .middle:
                goToTheMiddle()
                change { $0.newest = ComposerValue.Newest(label: TrialWords.newest, count: 3) }
            case .write:
                typed = "written. " + typed
                page.field.write(typed, version: page.field.version + 1)
            case .strip: toggleStrip()
            case .line: nextLine()
            case .list: toggleList()
            }
        }

        private func nextLine() {
            state = (state + 1) % 4
            change { value in
                value.typing = state == 1 ? TrialWords.typing : nil
                value.send = state == 2 ? .waits : .on
                value.hasField = state != 3
                switch state {
                case 1: value.line = ComposerValue.Line(kind: .error, text: TrialWords.error)
                case 2: value.line = ComposerValue.Line(kind: .waiting, text: TrialWords.waits)
                case 3: value.line = ComposerValue.Line(kind: .note, text: TrialWords.note)
                default: value.line = nil
                }
            }
        }

        private func toggleList() {
            guard page.timeline == nil else { return page.show(nil) }
            let list = TimelineController(drawing)
            list.show(view)
            list.view.addInteraction(UIContextMenuInteraction(delegate: self))
            page.show(list)
        }

        private func goToTheMiddle() {
            guard let list = page.timeline?.view as? UICollectionView else { return }
            for _ in 1...6 {
                guard let place = list.layoutAttributesForItem(at: IndexPath(item: 200, section: 0)) else { return }
                list.contentOffset.y = place.frame.minY - list.adjustedContentInset.top
                list.layoutIfNeeded()
            }
        }

        private func makeStrip() {
            strip.text = TrialWords.strip
            strip.textAlignment = .center
            strip.backgroundColor = .systemYellow
            strip.textColor = .black
            strip.isHidden = true
            strip.translatesAutoresizingMaskIntoConstraints = false
            page.view.addSubview(strip)
            NSLayoutConstraint.activate([
                strip.topAnchor.constraint(equalTo: page.view.safeAreaLayoutGuide.topAnchor),
                strip.leadingAnchor.constraint(equalTo: page.view.leadingAnchor),
                strip.trailingAnchor.constraint(equalTo: page.view.trailingAnchor), stripHeight,
            ])
            page.stands = { [weak self] place in
                guard let self else { return }
                strip.isHidden = !place.topFits || page.top == 0
            }
        }

        private func toggleStrip() {
            page.cover(top: page.top == 0 ? 60 : 0, bottom: 0)
            strip.isHidden = page.top == 0 || !page.isTopShown
        }

        // The menu of a message

        private var held: IndexPath?

        func contextMenuInteraction(
            _ interaction: UIContextMenuInteraction, configurationForMenuAtLocation location: CGPoint
        ) -> UIContextMenuConfiguration? {
            guard let list = page.timeline?.view as? UICollectionView, let path = list.indexPathForItem(at: location),
                path.item > 0
            else { return nil }
            held = path
            return UIContextMenuConfiguration(actionProvider: { _ in
                UIMenu(children: [
                    UIAction(title: TrialWords.reply, image: UIImage(systemName: "arrowshape.turn.up.left")) { _ in },
                    UIAction(title: TrialWords.copy, image: UIImage(systemName: "doc.on.doc")) { _ in },
                ])
            })
        }

        func contextMenuInteraction(
            _ interaction: UIContextMenuInteraction, configuration: UIContextMenuConfiguration,
            highlightPreviewForItemWithIdentifier identifier: any NSCopying
        ) -> UITargetedPreview? { preview }

        func contextMenuInteraction(
            _ interaction: UIContextMenuInteraction, configuration: UIContextMenuConfiguration,
            dismissalPreviewForItemWithIdentifier identifier: any NSCopying
        ) -> UITargetedPreview? { preview }

        private var preview: UITargetedPreview? {
            guard let list = page.timeline?.view as? UICollectionView, let cell = held.flatMap(list.cellForItem),
                cell.window != nil
            else { return nil }
            return UITargetedPreview(view: cell)
        }
    }
#endif

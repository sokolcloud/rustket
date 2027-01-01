import RustketCore
import RustketKit
import SwiftUI
import UIKit

/// The list of a room's threads, with the filters and the search field as its first line: on a turned phone and at the
/// largest text there would be no room for a row beside them.
struct ThreadCollection: UIViewControllerRepresentable, Unprinted {
    /// Nil: the strip lies over the list, or there is none.
    let strip: [StatusLine]?
    let filter: ThreadFilter
    let block: LocalizedText?
    let rows: [ThreadListRowValue]
    let footer: ThreadListFooter
    let number: Int
    let listNumber: Int
    /// How much of the list's ends lies under the strip and under a short message.
    let covered: CGFloat
    let coveredBelow: CGFloat
    let texts: Texts
    let avatars: AvatarSource?
    let model: ThreadListModel
    /// A tap on a row; false: nothing has opened.
    let open: @MainActor (String) -> Bool
    let reconnect: @MainActor () -> Void

    func makeUIViewController(context: Context) -> ThreadCollectionController { ThreadCollectionController(self) }

    func updateUIViewController(_ controller: ThreadCollectionController, context: Context) {
        controller.update.show(in: controller) { [weak controller] in controller?.show(self) }
    }

    static func dismantleUIViewController(_ controller: ThreadCollectionController, coordinator: ()) {
        controller.update.drop()
        controller.letGo()
    }

    fileprivate var lines: [ThreadCollectionLine] {
        (strip.map { [.strip($0)] } ?? []) + [.head(filter, block)] + rows.map(ThreadCollectionLine.row)
            + (footer == .none ? [] : [.footer(footer)])
    }

    fileprivate var insets: UIEdgeInsets { UIEdgeInsets(top: covered, left: 0, bottom: coveredBelow, right: 0) }
}

enum ThreadCollectionLine: PlacedLine {
    case strip([StatusLine])
    case head(ThreadFilter, LocalizedText?)
    case row(ThreadListRowValue)
    case footer(ThreadListFooter)

    var id: String {
        switch self {
        case .strip: "strip"
        case .head: "head"
        case .row(let row): Self.id(row.id)
        case .footer: "footer"
        }
    }

    static func id(_ thread: String) -> String { "r:\(thread)" }

    var takesTap: Bool { if case .row = self { true } else { false } }
}

final class ThreadCollectionController: PlacedListController<ThreadCollectionLine> {
    private var shown: ThreadCollection
    /// The thread that was opened from here and lies over the page.
    private var opened: String?
    private var wasThere = false
    private var isLooking = false

    init(_ shown: ThreadCollection) {
        self.shown = shown
        super.init(shown.lines, covered: shown.insets, identifier: "threads.list")
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        list.keyboardDismissMode = .onDrag
        // Also a list of few rows closes the keyboard.
        list.alwaysBounceVertical = true
    }

    func show(_ next: ThreadCollection) {
        let before = shown
        shown = next
        show(
            next.lines, covered: next.insets, redrawn: next.texts.language != before.texts.language,
            toTop: next.listNumber != before.listNumber)
        if next.listNumber != before.listNumber { showField() }
    }

    /// The field in which somebody types: where the filters are high, the top of a new list has it under the keyboard.
    private func showField() {
        func find(_ view: UIView) -> UIView? {
            view.isFirstResponder ? view : view.subviews.lazy.compactMap(find).first
        }
        guard let field = cell("head").flatMap(find) else { return }
        list.scrollRectToVisible(field.convert(field.bounds, to: list).insetBy(dx: 0, dy: -8), animated: false)
    }

    override func letGo() {
        super.letGo()
        shown.model.touch(false)
        shown.model.scroll(false)
    }

    override func touches(_ down: Bool) { shown.model.touch(down) }

    override func scrolls(_ moving: Bool) { shown.model.scroll(moving) }

    // The end

    override func viewDidLayoutSubviews() {
        super.viewDidLayoutSubviews()
        lookAtEnd()
    }

    /// After the layout: within it SwiftUI must not hear of anything new.
    private func lookAtEnd() {
        guard !isLooking, isEndInSight else { return }
        isLooking = true
        Task { [weak self] in
            guard let self else { return }
            isLooking = false
            if isEndInSight { shown.model.endReached(shown.number) }
        }
    }

    // The way to a thread and back

    override func tapped(_ line: ThreadCollectionLine) {
        guard case .row(let row) = line else { return }
        // Else the keyboard would come again with the page.
        view.endEditing(true)
        if shown.open(row.id) { opened = row.id }
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        if wasThere { comesBack() }
        wasThere = true
        lookAtEnd()
    }

    /// VoiceOver goes to the row that was opened, or to the first one.
    private func comesBack() {
        guard let id = opened else { return }
        opened = nil
        guard let row = shown.rows.first(where: { $0.id == id }) ?? shown.rows.first else { return }
        let line = ThreadCollectionLine.id(row.id)
        // A thread in which something was typed stands first now. For the eye the list stays where it was.
        // The list may still have the cell of a row that has gone far away.
        let isOnScreen = cell(line).map(list.visibleCells.contains) ?? false
        if !isOnScreen, Say.isListenedTo { bring(line) }
        if let cell = cell(line) { Say.changed(cell) }
    }

    // The lines

    override func hasSeparator(above: ThreadCollectionLine, below: ThreadCollectionLine) -> Bool {
        above.takesTap && below.takesTap
    }

    override func draw(_ line: ThreadCollectionLine, in cell: UICollectionViewCell) {
        let model = shown.model
        cell.contentConfiguration = UIHostingConfiguration {
            Group {
                switch line {
                case .strip(let lines):
                    HeadLineView(line: .strip(lines), retry: { [weak self] in self?.shown.reconnect() })
                case .head(let filter, let block):
                    ThreadListHead(filter: filter, block: block, model: model)
                case .row(let row):
                    ThreadRow(row: row, model: model) { [weak self] in self?.act(line.id) }
                case .footer(let footer):
                    ThreadListEnd(footer: footer) { model.retry() }
                }
            }
            .environment(\.texts, shown.texts)
            .environment(\.avatars, shown.avatars)
        }
        .margins(.all, 0)
        // From iOS 26 on a cell of a list has a least height of UIKit's own.
        .minSize(width: 0, height: 0)
    }
}

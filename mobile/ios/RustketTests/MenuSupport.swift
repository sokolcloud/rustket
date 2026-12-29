import UIKit
import XCTest

@testable import RustketApp

/// The menu of a message without a finger: the calls that the system makes to its delegate, in its order, and in the
/// place of what it presents a page that shows nothing.
@MainActor
final class MadeMenu {
    private final class Way: NSObject, UIContextMenuInteractionAnimating {
        private var ends: [() -> Void] = []
        var previewViewController: UIViewController? { nil }

        func addAnimations(_ animations: @escaping () -> Void) {}
        func addCompletion(_ completion: @escaping () -> Void) { ends.append(completion) }

        func end() {
            let all = ends
            ends = []
            for end in all { end() }
        }
    }

    let configuration: UIContextMenuConfiguration
    private let menu: RowMenu
    private let interaction: UIContextMenuInteraction
    private weak var list: TimelineController?
    private var page: UIViewController?
    private let going = Way()
    /// The app has told it to close.
    private(set) var isClosed = false

    /// Nil: a long press there opens none.
    init?(_ list: TimelineController, at place: CGPoint) throws {
        let menu = try XCTUnwrap(list.menu)
        (self.menu, self.list) = (menu, list)
        interaction = try XCTUnwrap(
            list.view.interactions.lazy.compactMap { $0 as? UIContextMenuInteraction }.first { $0.delegate === menu })
        guard let made = menu.contextMenuInteraction(interaction, configurationForMenuAtLocation: place) else {
            return nil
        }
        configuration = made
    }

    /// On the line of this id.
    convenience init?(_ list: TimelineController, on line: String) throws {
        let frame = try XCTUnwrap(list.cell(line), "it is not on screen").frame
        let seen = frame.intersection(list.list.bounds.inset(by: list.list.adjustedContentInset))
        try self.init(list, at: CGPoint(x: seen.midX, y: seen.midY))
    }

    var preview: UITargetedPreview? {
        menu.contextMenuInteraction(
            interaction, configuration: configuration, highlightPreviewForItemWithIdentifier: configuration.identifier)
    }

    /// The menu as the system asks for it, about half a second after the press.
    func made() throws -> UIMenu {
        typealias Provider = @convention(block) (NSArray) -> UIMenu?
        let provider = try XCTUnwrap(configuration.value(forKey: "actionProvider")) as AnyObject
        return try XCTUnwrap(unsafeBitCast(provider, to: Provider.self)([]))
    }

    /// All that can be chosen, from top to bottom.
    func actions() throws -> [UIAction] { Self.actions(try made()) }

    static func actions(_ menu: UIMenu) -> [UIAction] {
        menu.children.flatMap { ($0 as? UIMenu).map(actions) ?? [$0 as? UIAction].compactMap { $0 } }
    }

    /// The first entry is 0.
    func choose(_ number: Int) throws {
        let all = try actions()
        guard all.indices.contains(number) else { return XCTFail("no such entry") }
        all[number].performWithSender(nil, target: nil)
    }

    /// `over`: who presents what stands for the menu; nil: nobody presents anything.
    /// `comes`: it is told that all of it is on screen.
    func open(over: UIViewController? = nil, comes: Bool = true) async throws {
        let way = Way()
        menu.closing = { [weak self] in self?.isClosed = true }
        menu.contextMenuInteraction(interaction, willDisplayMenuFor: configuration, animator: way)
        if let over {
            let page = UIViewController()
            page.modalPresentationStyle = .overFullScreen
            over.present(page, animated: false)
            self.page = page
            // The system tells that all has come only after it has presented it.
            try await waitUntil("the menu") { self.list?.presentedOver.contains { $0 === page } ?? false }
        }
        if comes { way.end() }
    }

    /// It is not on screen any more. The system tells its end only a second later.
    func fades() async throws {
        page?.presentingViewController?.dismiss(animated: false)
        try await waitUntil("the menu is gone") { self.page?.presentingViewController == nil }
        menu.contextMenuInteraction(interaction, willEndFor: configuration, animator: going)
    }

    func ends() { going.end() }

    func close() async throws {
        try await fades()
        ends()
    }
}

import RustketCore
import RustketKit
import SwiftUI
import UIKit

/// A page over the list of a room that belongs to one of its messages. It goes when that goes, whoever holds it at the
/// moment.
class SheetPage: UIViewController, UIAdaptivePresentationControllerDelegate {
    /// Whether its message is still there, and nobody has closed it.
    private let isWanted: () -> Bool
    /// It has gone, or the person has closed it.
    private let closed: () -> Void
    /// All of it is on screen.
    var hasCome: () -> Void = {}
    /// Whether the person may close it.
    var mayClose: () -> Bool = { true }
    /// VoiceOver's own gesture for "close". Nil: the system answers it, by `mayClose` as a drag.
    var escapes: (() -> Void)?
    /// It is not on screen any more.
    var gone: () -> Void = {}
    /// It is to go once nobody pulls at it.
    private var waiting: Task<Void, Never>?

    init(isWanted: @escaping () -> Bool, closed: @escaping () -> Void) {
        (self.isWanted, self.closed) = (isWanted, closed)
        super.init(nibName: nil, bundle: nil)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    /// The page, or the navigation around it.
    private var sheet: UIViewController { navigationController ?? self }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        // Asked for its presentation before, a sheet that the system does not show would never be let go of.
        sheet.presentationController?.delegate = self
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        hasCome()
        // The system shows it only once the menu has gone, and the message may have gone meanwhile.
        if !isWanted() { goes() }
    }

    /// Also when something else has taken it away, as the question about a link does.
    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        guard sheet.isBeingDismissed || !isShown else { return }
        closed()
        gone()
    }

    func show(over page: UIViewController) { page.present(sheet, animated: true) }

    var isShown: Bool { sheet.presentingViewController != nil }

    func close() {
        closed()
        goes()
    }

    /// With all that lies over it. While a finger pulls at the sheet it cannot be told to go, and the finger may let it
    /// stay: no call of the system's says so for certain, so it is asked again.
    func goes() {
        guard sheet.isBeingDismissed else {
            sheet.presentingViewController?.dismiss(animated: true)
            return
        }
        guard waiting == nil else { return }
        waiting = Task { [weak self] in
            while self?.sheet.isBeingDismissed == true {
                do { try await Task.sleep(for: .milliseconds(100)) } catch { return }
            }
            self?.waiting = nil
            self?.goes()
        }
    }

    override func accessibilityPerformEscape() -> Bool {
        guard let escapes else { return super.accessibilityPerformEscape() }
        escapes()
        return true
    }

    func presentationControllerShouldDismiss(
        _ presentationController: UIPresentationController
    ) -> Bool { mayClose() }

    func presentationControllerDidDismiss(_ presentationController: UIPresentationController) { closed() }
}

/// A sheet of SwiftUI: half the screen or all of it, or always all; or a page over the whole screen.
class HostedPage: SheetPage {
    private let host: UIHostingController<AnyView>
    /// Never half the screen: the keyboard would leave nothing of it.
    private let isWhole: Bool

    init(
        _ content: some View, id: String, isWhole: Bool = false, coversScreen: Bool = false,
        isWanted: @escaping () -> Bool,
        closed: @escaping () -> Void
    ) {
        host = UIHostingController(rootView: AnyView(content))
        self.isWhole = isWhole
        super.init(isWanted: isWanted, closed: closed)
        // What lies under it stays where it is.
        if coversScreen { modalPresentationStyle = .overFullScreen }
        view.accessibilityIdentifier = id
        // VoiceOver would go on to it.
        view.accessibilityViewIsModal = coversScreen
    }

    override func viewDidLoad() {
        super.viewDidLoad()
        addChild(host)
        view.addSubview(host.view)
        host.view.frame = view.bounds
        host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        host.didMove(toParent: self)
        registerForTraitChanges([UITraitPreferredContentSizeCategory.self]) { (self: Self, _) in self.fit() }
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        fit()
    }

    /// Half a screen of the largest text has hardly one whole line.
    private func fit() {
        guard let sheet = sheetPresentationController else { return }
        let isLarge = isWhole || traitCollection.preferredContentSizeCategory.isAccessibilityCategory
        sheet.detents = isLarge ? [.large()] : [.medium(), .large()]
        sheet.prefersGrabberVisible = !isWhole
    }
}

extension HostedPage: CustomReflectable {
    /// `dump` would print what of the message is in it.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// The bar of such a sheet.
struct SheetFrame<Content: View>: View {
    /// Nil: it stands in the content.
    var title: LocalizedText?
    var closeName = L10n.app_close
    /// The person may close it.
    var closes = true
    /// Of its button.
    var closeId = "sheet.close"
    let close: () -> Void
    @ViewBuilder let content: Content

    @Environment(\.texts) private var texts

    /// What is 44 points on screen: iOS 26 draws a sheet of half height a little smaller than it is.
    nonisolated static var finger: CGFloat { 46 }

    var body: some View {
        NavigationStack {
            content
                // Through a sheet of half height the messages below would shine: grey and red words could hardly be read.
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background { Color(.systemBackground).ignoresSafeArea() }
                .navigationTitle(Text(verbatim: title.map(texts.resolve) ?? String()))
                .navigationBarTitleDisplayMode(.inline)
                .modifier(BarEdge(isHard: title == nil))
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button(action: close) { Text(verbatim: texts.resolve(closeName)) }
                            .disabled(!closes)
                            .accessibilityIdentifier(closeId)
                    }
                }
        }
    }
}

/// Without a title the system gives the bar no edge, and words would pass under its button. Of iOS 26 see
/// `passesUnderBar`.
private struct BarEdge: ViewModifier {
    let isHard: Bool

    func body(content: Content) -> some View {
        if #available(iOS 27, *) {
            content.scrollEdgeEffectStyle(isHard ? .hard : nil, for: .top)
        } else {
            content.passesUnderBar()
        }
    }
}

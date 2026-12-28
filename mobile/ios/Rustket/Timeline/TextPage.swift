import RustketCore
import RustketKit
import UIKit

/// The page of "Select text…": the text of one message, in which a part can be selected. It stays as it was opened.
final class TextPage: UIViewController, UIAdaptivePresentationControllerDelegate {
    private let words: SelectableText
    /// The room's line about a text whose end is not shown.
    private let note: String?
    private let closeTitle: String
    /// Whether its message is still there, and nobody has closed it.
    private let isWanted: () -> Bool
    /// It has gone, or the person has closed it.
    private let closed: () -> Void
    /// It is to go once nobody pulls at it.
    private var waiting: Task<Void, Never>?

    init(_ text: MessageText, in texts: Texts, isWanted: @escaping () -> Bool, closed: @escaping () -> Void) {
        words = SelectableText(staysHere: text.staysHere)
        words.text = text.words
        note = text.isCut ? texts.resolve(L10n.room_render_text_cut) : nil
        closeTitle = texts.resolve(L10n.app_close)
        (self.isWanted, self.closed) = (isWanted, closed)
        super.init(nibName: nil, bundle: nil)
        title = text.author.isEmpty ? texts.resolve(L10n.mobile_room_select_text_title) : text.author.name()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground
        view.addSubview(words)
        words.translatesAutoresizingMaskIntoConstraints = false
        // Its own insets keep it clear of the bars: the text goes on behind them.
        NSLayoutConstraint.activate([
            words.topAnchor.constraint(equalTo: view.topAnchor),
            words.bottomAnchor.constraint(equalTo: view.bottomAnchor),
            words.leadingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.leadingAnchor),
            words.trailingAnchor.constraint(equalTo: view.safeAreaLayoutGuide.trailingAnchor),
        ])
        setContentScrollView(words)
        if let note {
            words.note.text = note
            words.note.isHidden = false
            // A text view tells nothing of what stands in it but its text.
            view.accessibilityElements = [words, words.note]
        }
        let close = UIBarButtonItem(title: closeTitle, primaryAction: UIAction { [weak self] _ in self?.close() })
        close.accessibilityIdentifier = "text.close"
        navigationItem.rightBarButtonItem = close
    }

    override func viewWillAppear(_ animated: Bool) {
        super.viewWillAppear(animated)
        // Asked for its presentation before, a sheet that the system does not show would never be let go of.
        navigationController?.presentationController?.delegate = self
    }

    override func viewDidAppear(_ animated: Bool) {
        super.viewDidAppear(animated)
        // The system shows it only once the menu has gone, and the message may have gone meanwhile.
        if !isWanted() { goes() }
    }

    /// Also when something else has taken it away, as the question about a link does.
    override func viewDidDisappear(_ animated: Bool) {
        super.viewDidDisappear(animated)
        if navigationController?.isBeingDismissed ?? true || !isShown { closed() }
    }

    /// Over `page`, on a sheet of its own.
    func show(over page: UIViewController) {
        page.present(UINavigationController(rootViewController: self), animated: true)
    }

    var isShown: Bool { navigationController?.presentingViewController != nil }

    private func close() {
        closed()
        goes()
    }

    /// With all that lies over it. While a finger pulls at the sheet it cannot be told to go, and the finger may let it
    /// stay: no call of the system's says so for certain, so it is asked again.
    func goes() {
        guard let sheet = navigationController else { return }
        guard sheet.isBeingDismissed else {
            sheet.presentingViewController?.dismiss(animated: true)
            return
        }
        guard waiting == nil else { return }
        waiting = Task { [weak self] in
            while self?.navigationController?.isBeingDismissed == true {
                do { try await Task.sleep(for: .milliseconds(100)) } catch { return }
            }
            self?.waiting = nil
            self?.goes()
        }
    }

    func presentationControllerDidDismiss(_ presentationController: UIPresentationController) { closed() }
}

extension TextPage: CustomReflectable {
    /// `dump` would print the message.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

/// Text that is read and selected and never typed in.
final class SelectableText: UITextView {
    /// Below the text, no part of it.
    let note = UILabel()
    private let staysHere: Bool
    private static let edge: CGFloat = 16

    init(staysHere: Bool) {
        self.staysHere = staysHere
        super.init(frame: .zero, textContainer: nil)
        isEditable = false
        font = .preferredFont(forTextStyle: .body)
        adjustsFontForContentSizeCategory = true
        textColor = .label
        backgroundColor = .systemBackground
        alwaysBounceVertical = true
        textContainerInset = UIEdgeInsets(top: Self.edge, left: 12, bottom: Self.edge, right: 12)
        accessibilityIdentifier = "text.words"
        note.font = .preferredFont(forTextStyle: .footnote)
        note.adjustsFontForContentSizeCategory = true
        note.textColor = UIColor(resource: .secondaryText)
        note.numberOfLines = 0
        note.isHidden = true
        note.accessibilityIdentifier = "text.cut"
        addSubview(note)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard !note.isHidden else { return }
        let side = textContainerInset.left + textContainer.lineFragmentPadding
        let width = max(0, bounds.width - 2 * side)
        let height = note.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height.rounded(.up)
        let below = height + 2 * Self.edge
        if textContainerInset.bottom != below {
            textContainerInset.bottom = below
            super.layoutSubviews()
        }
        note.frame = CGRect(x: side, y: contentSize.height - Self.edge - height, width: width, height: height)
    }

    /// Where the selection is copied to is the message's matter.
    override func copy(_ sender: Any?) {
        guard let range = selectedTextRange, let part = text(in: range), !part.isEmpty else { return }
        Clipboard.put(part, staysHere: staysHere)
    }

    /// UIKit's own holds the text, and is in every line that the system writes about a view.
    override var description: String { "\(Self.self)" }
}

extension SelectableText: CustomReflectable {
    /// `dump` would print the message.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

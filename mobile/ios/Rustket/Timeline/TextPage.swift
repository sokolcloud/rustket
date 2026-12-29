import RustketCore
import RustketKit
import UIKit

/// The page of "Select text…": the text of one message, in which a part can be selected. It stays as it was opened.
final class TextPage: SheetPage {
    private let words: SelectableText
    /// The room's line about a text whose end is not shown.
    private let note: String?
    private let closeTitle: String

    init(_ text: MessageText, in texts: Texts, isWanted: @escaping () -> Bool, closed: @escaping () -> Void) {
        words = SelectableText(staysHere: text.staysHere)
        words.text = text.words
        note = text.isCut ? texts.resolve(L10n.room_render_text_cut) : nil
        closeTitle = texts.resolve(L10n.app_close)
        super.init(isWanted: isWanted, closed: closed)
        title = text.author.isEmpty ? texts.resolve(L10n.mobile_room_select_text_title) : text.author.name()
    }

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

    /// In a navigation of its own.
    override func show(over page: UIViewController) {
        let navigation = UINavigationController(rootViewController: self)
        page.present(navigation, animated: true)
    }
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

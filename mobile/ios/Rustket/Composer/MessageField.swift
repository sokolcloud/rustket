import RustketKit
import UIKit
import UniformTypeIdentifiers

/// The field in which a message is written. It owns the text while somebody types; the app writes only through
/// `write`.
final class MessageField: UITextView, UITextViewDelegate, UITextPasteDelegate, UITextDragDelegate {
    /// Told after each change by the person, with the version that the field was last written from. A word that is
    /// still being composed is not in `text`; `withWord` is all that stands in the field then, else nil.
    var typed: ((_ text: String, _ base: UInt64, _ withWord: String?) -> Void)?
    /// Told once the text has left the field.
    var sent: ((_ text: String, _ base: UInt64) -> Void)?
    /// The same for "Send" or its key where there is no text.
    var sentBlank: (() -> Void)?
    /// Told each time that not all of what somebody put in had room: never cut in silence.
    var wasCut: (() -> Void)?
    /// Told when somebody has pasted and no text came. The system closes its menu and says nothing.
    var pasteFailed: (() -> Void)?
    /// The parts of what is pasted that are still loaded, and whether one of the others was all right.
    private var parts = (loading: 0, isFine: false)
    /// Told of the pictures that somebody has pasted, when there was no text beside them.
    var pastedPictures: (([NSItemProvider]) -> Void)?
    private var pictures: [NSItemProvider] = []
    /// Else "Paste" is not offered for a picture alone.
    var takesPictures = false {
        didSet { if takesPictures != oldValue { pasteConfiguration = accepted } }
    }
    /// Something in the field is another than before, whoever has changed it.
    var changed: (() -> Void)?
    /// Its text has other lines now.
    var widthChanged: (() -> Void)?

    /// Asked when the person copies, cuts or drags: the text goes to none of their other devices, and into no other app.
    var staysHere: () -> Bool = { false }

    /// Whether "Send" does something, the key for it too.
    var maySend = true
    /// The text stays here when it is sent, with the cursor and what can be undone: that of an edit until it is saved.
    var keepsSent = false

    /// Of the last write that is in the field.
    private(set) var version: UInt64 = 0
    /// What the owner knows of the text.
    private var told = ""
    private var toldWithWord: String?
    /// All that stood there when no word was being composed last, and what of it the word now stands in place of.
    private var whole = ""
    private var place: Range<Int>?
    /// A write that waits until a word is composed, and what the owner knew then.
    private var held: (text: String, version: UInt64, told: String)?
    private var isPutting = false
    private var width: CGFloat = 0
    private var height: CGFloat = 0

    init() {
        // TextKit 2, until somebody asks for the layout manager.
        super.init(frame: .zero, textContainer: nil)
        font = .preferredFont(forTextStyle: .body)
        adjustsFontForContentSizeCategory = true
        textColor = .label
        backgroundColor = .clear
        // Clear of the round corners, and one line in the middle of a button's height.
        textContainerInset = UIEdgeInsets(top: 11, left: 8, bottom: 11, right: 8)
        contentInsetAdjustmentBehavior = .never
        // A tap on the clock is the list's.
        scrollsToTop = false
        smartQuotesType = .no
        smartDashesType = .no
        inlinePredictionType = .no
        if #available(iOS 18.0, *) {
            writingToolsBehavior = .none
            supportsAdaptiveImageGlyph = false
        }
        allowsEditingTextAttributes = false
        pasteConfiguration = accepted
        accessibilityIdentifier = "composer.field"
        delegate = self
        pasteDelegate = self
        textDragDelegate = self
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    /// No page of the web alone: it is read by a browser's engine, which loads what the page names.
    private var accepted: UIPasteConfiguration {
        let accepted = UIPasteConfiguration(forAccepting: NSString.self)
        accepted.addAcceptableTypeIdentifiers(
            [UTType.rtf.identifier] + (takesPictures ? [UTType.image.identifier] : []))
        return accepted
    }

    var isBlank: Bool { FieldRules.isBlank(text) }

    /// Gives up the keyboard just after this turn: the system then asks every page behind the field whether it takes
    /// the keyboard, and SwiftUI, asked in the middle of its own update, goes round in a circle.
    func closeKeyboard(then: @escaping @MainActor () -> Void = {}) {
        guard isFirstResponder else { return then() }
        Task { [weak self] in
            self?.resignFirstResponder()
            then()
        }
    }

    /// Posted with the field once it has the focus, by whomever.
    static let getsFocus = UITextView.textDidBeginEditingNotification

    /// The person has asked for the field.
    func openKeyboard() { if !isFirstResponder { becomeFirstResponder() } }

    /// A write waits for the end of a word.
    var isHolding: Bool { held != nil }

    // The app writes

    /// The whole text, made of what was told last, and in the same turn of the main actor: a key that came between
    /// would be taken away, and nothing here can notice. The same or an older version writes nothing. While a word is
    /// composed it waits.
    func write(_ text: String, version: UInt64) {
        guard version > max(self.version, held?.version ?? 0) else { return }
        held = (text, version, told)
        release()
    }

    /// The text has another owner, which counts its versions anew: it stands in place of all that is here or waits, also
    /// of a word that is being composed. Nothing is told of that.
    func replace(_ text: String, version: UInt64) {
        held = nil
        if markedTextRange != nil {
            isPutting = true
            unmarkText()
            isPutting = false
        }
        self.version = version
        (told, toldWithWord) = (text, nil)
        put(text, end: (text as NSString).length)
        (whole, place) = (text, nil)
    }

    private func release() {
        guard markedTextRange == nil, let held else { return }
        self.held = nil
        let now: String = text
        version = held.version
        let new = FieldRules.merged(write: held.text, told: held.told, now: now)
        // Of the same text the cursor stays, and what can be undone.
        if new.utf16.elementsEqual(now.utf16) { changed?() } else { put(new) }
        told = held.text
        tell()
    }

    /// `end`: where the cursor goes; nil: it keeps its distance from the end.
    private func put(_ new: String, end: Int? = nil) {
        isPutting = true
        let (old, length) = (selectedRange, textStorage.length)
        text = new
        let chosen = FieldRules.selection(
            old.location..<old.location + old.length, length: length, newLength: textStorage.length)
        selectedRange = end.map { NSRange(location: $0, length: 0) } ?? NSRange(chosen)
        // Shaking the phone must not bring back a text that has gone.
        undoManager?.removeAllActions()
        isPutting = false
        changed?()
    }

    /// Nothing that stood there until now comes back.
    func forgetUndo() {
        // The step that is being undone puts itself among those that can be done again.
        if undoManager?.isUndoing == true || undoManager?.isRedoing == true {
            Task { [weak self] in self?.forgetUndo() }
        } else {
            undoManager?.removeAllActions()
        }
    }

    // The person writes

    private func tell() {
        var now: String = text
        var withWord: String?
        if let marked = markedTextRange {
            withWord = now
            let word = NSRange(
                location: offset(from: beginningOfDocument, to: marked.start),
                length: offset(from: marked.start, to: marked.end))
            let end = whole.utf16.count - (textStorage.length - NSMaxRange(word))
            place = word.location <= end ? word.location..<end : nil
            now = (now as NSString).replacingCharacters(in: word, with: "")
        } else {
            (whole, place) = (now, nil)
        }
        guard now != told || withWord != toldWithWord else { return }
        (told, toldWithWord) = (now, withWord)
        typed?(now, version, withWord)
    }

    /// What is undone or done again had room before.
    private var isBounded: Bool {
        markedTextRange == nil && undoManager?.isUndoing != true && undoManager?.isRedoing != true
    }

    /// Asked for keys and corrections: what has no room does not go in at all, for a part of a correction would spoil the
    /// word that stands there. Nor may a letter of Hangul be taken away behind its keyboard's back: the next one would
    /// join, and so replace, whatever stands there then. A word that is composed is let through, and cut when it is
    /// chosen.
    func textView(
        _ textView: UITextView, shouldChangeTextIn range: NSRange, replacementText text: String
    ) -> Bool {
        let left = isBounded ? FieldRules.cut(text, replacing: range.length, in: textStorage.length) : nil
        guard left != nil else { return true }
        wasCut?()
        return false
    }

    /// What came in without being asked for, above all a word that was composed.
    private func keepBound() {
        guard isBounded, let left = FieldRules.cut(text, from: whole, at: place) else { return }
        put(left.text, end: left.end)
        wasCut?()
    }

    func textViewDidChange(_ textView: UITextView) {
        guard !isPutting else { return }
        keepBound()
        if held != nil, markedTextRange == nil { return release() }
        tell()
        changed?()
    }

    override func unmarkText() {
        super.unmarkText()
        // iOS 27.3 has told of it as a change by now, and nothing is left to do.
        guard !isPutting else { return }
        keepBound()
        if held != nil { release() } else { tell() }
    }

    /// In one turn: what the field holds goes, and the field is empty. The keyboard takes the tap on "Send" for the end
    /// of the word, as in every app: a correction it offers comes as an ordinary change, directly before this. So the
    /// text is read once, here, and the owner has been told the same.
    ///
    /// Nobody has seen a text that still waited to be written, or one that loses the end of its last word: then it is
    /// only written, or cut.
    func send() {
        guard maySend else { return }
        let isComposed = markedTextRange != nil
        let isOther = isHolding || isComposed && FieldRules.cut(text, from: whole, at: place) != nil
        if isComposed { unmarkText() }
        release()
        guard !isOther else { return }
        if isBlank {
            sentBlank?()
            return
        }
        let text: String = text
        if !keepsSent {
            put("")
            (told, whole, place) = ("", "", nil)
        }
        sent?(text, version)
    }

    override var keyCommands: [UIKeyCommand]? {
        guard markedTextRange == nil else { return super.keyCommands }
        let send = UIKeyCommand(input: "\r", modifierFlags: .command, action: #selector(sendByKey))
        send.wantsPriorityOverSystemBehavior = true
        return (super.keyCommands ?? []) + [send]
    }

    @objc private func sendByKey() {
        guard markedTextRange == nil else { return }
        send()
    }

    // What goes out by the field's own menu

    override func copy(_ sender: Any?) {
        guard staysHere() else { return super.copy(sender) }
        copiesHere()
    }

    override func cut(_ sender: Any?) {
        guard staysHere() else { return super.cut(sender) }
        if copiesHere() { deleteBackward() }
    }

    /// False: nothing is selected.
    @discardableResult
    private func copiesHere() -> Bool {
        guard let range = selectedTextRange, let part = self.text(in: range), !part.isEmpty else { return false }
        Clipboard.put(part, staysHere: true)
        return true
    }

    func textDraggableView(
        _ textDraggableView: any UIView & UITextDraggable, itemsForDrag dragRequest: any UITextDragRequest
    ) -> [UIDragItem] { staysHere() ? [] : dragRequest.suggestedItems }

    // Only plain text goes in

    /// The system offers "Paste" in a text view for a text alone, whatever its `pasteConfiguration` accepts. Any other
    /// view answers by that: whether a picture is there, and nothing of it is read.
    private let asked: UIView = {
        let view = UIView()
        view.pasteConfiguration = UIPasteConfiguration(acceptableTypeIdentifiers: [UTType.image.identifier])
        return view
    }()

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(paste(_:)), takesPictures, isFirstResponder,
            asked.canPerformAction(action, withSender: sender)
        {
            return true
        }
        return super.canPerformAction(action, withSender: sender)
    }

    #if DEBUG
        override func paste(_ sender: Any?) {
            PasteNotes.noteBoard("asked")
            super.paste(sender)
        }
    #endif

    func textPasteConfigurationSupporting(
        _ textPasteConfigurationSupporting: any UITextPasteConfigurationSupporting, transform item: any UITextPasteItem
    ) {
        // All parts of one paste are asked for in the same turn.
        parts.loading += 1
        let put: @Sendable (String?, (any Error)?) -> Void = { [weak self] text, error in
            let hasText = text?.isEmpty == false
            // The person has stopped it themselves, as they can while it comes from another device. The provider hands
            // on its own error, with that one in it.
            let errors = error.map { [$0] + ($0 as NSError).underlyingErrors } ?? []
            let isStopped = errors.contains { ($0 as? CocoaError)?.code == .userCancelled }
            Task { @MainActor in
                if hasText, let text { item.setResult(string: text) } else { item.setNoResult() }
                // The system puts it in first.
                Task { self?.partEnded(isFine: hasText || isStopped) }
            }
        }
        let (provider, styled) = (item.itemProvider, UTType.rtf.identifier)
        if provider.canLoadObject(ofClass: NSString.self) {
            provider.loadObject(ofClass: NSString.self) { text, error in
                #if DEBUG
                    PasteNotes.noteLoaded(text as? String, error)
                #endif
                put(text as? String, error)
            }
        } else if provider.hasItemConformingToTypeIdentifier(styled) {
            provider.loadDataRepresentation(forTypeIdentifier: styled) { data, error in
                let words = data.flatMap {
                    try? NSAttributedString(
                        data: $0, options: [.documentType: NSAttributedString.DocumentType.rtf],
                        documentAttributes: nil)
                }
                // Without the signs that stand for pictures.
                put(words?.string.replacingOccurrences(of: "\u{FFFC}", with: ""), error)
            }
        } else if takesPictures, provider.hasItemConformingToTypeIdentifier(UTType.image.identifier) {
            pictures.append(provider)
            item.setNoResult()
            Task { [weak self] in self?.partEnded(isFine: false) }
        } else {
            put(nil, nil)
        }
    }

    private func partEnded(isFine: Bool) {
        parts = (parts.loading - 1, parts.isFine || isFine)
        guard parts.loading == 0 else { return }
        // A text with pictures beside it, as of a web page, stays a text.
        let pictures = pictures
        self.pictures = []
        if !parts.isFine { pictures.isEmpty ? pasteFailed?() : pastedPictures?(pictures) }
        parts.isFine = false
    }

    func textPasteConfigurationSupporting(
        _ textPasteConfigurationSupporting: any UITextPasteConfigurationSupporting,
        shouldAnimatePasteOf attributedString: NSAttributedString, to textRange: UITextRange
    ) -> Bool { false }

    /// Cut here and not by `shouldChangeTextIn`: a paste that is refused there leaves an undo behind, and to undo it ends
    /// the app (NSRangeException; iOS 27.3, any text view). A key that is refused leaves none.
    func textPasteConfigurationSupporting(
        _ textPasteConfigurationSupporting: any UITextPasteConfigurationSupporting,
        performPasteOf attributedString: NSAttributedString, to textRange: UITextRange
    ) -> UITextRange {
        let (text, old) = (attributedString.string, offset(from: textRange.start, to: textRange.end))
        // The letters of a word that is composed go, as in any text view.
        let going = markedTextRange.map { offset(from: $0.start, to: $0.end) } ?? 0
        let left = FieldRules.cut(text, replacing: old, in: textStorage.length - going)
        selectedTextRange = textRange
        // After `replace` the next key would take twice as long.
        if left?.isEmpty != true { insertText(left ?? text) }
        if left != nil { wasCut?() }
        #if DEBUG
            PasteNotes.note("put in \((left ?? text).utf16.count)")
        #endif
        return selectedTextRange ?? textRange
    }

    // Its height

    private var line: CGFloat { (font?.lineHeight ?? 0).rounded(.up) }
    private var edges: CGFloat { textContainerInset.top + textContainerInset.bottom }

    /// Of one whole line.
    var leastHeight: CGFloat { line + edges }

    /// `room`: what is left between the upper bar and the keyboard.
    func height(width: CGFloat, room: CGFloat) -> CGFloat {
        let isLong = textStorage.length > FieldRules.measured
        let content = isLong ? nil : sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height
        return FieldRules.height(content: content, line: line, edges: edges, room: room).rounded(.up)
    }

    /// All of the text is to be seen: it stands at its beginning, wherever it was scrolled to before the field grew.
    override func layoutSubviews() {
        super.layoutSubviews()
        if width != bounds.width {
            width = bounds.width
            widthChanged?()
        }
        let isLower = bounds.height < height
        height = bounds.height
        if !isTracking, contentSize.height <= bounds.height + 1, contentOffset.y != 0 { contentOffset.y = 0 }
        // Who writes goes on seeing where, when a line over the field takes some of its height.
        if isLower, isFirstResponder, !isTracking { showCursor() }
    }
}

extension MessageField {
    private func showCursor() {
        guard let end = selectedTextRange?.end else { return }
        let cursor = caretRect(for: end)
        guard cursor.minY.isFinite, cursor.maxY.isFinite, !cursor.isNull else { return }
        let (upper, lower) = (cursor.minY - textContainerInset.top, cursor.maxY + textContainerInset.bottom)
        if lower > contentOffset.y + bounds.height {
            contentOffset.y = lower - bounds.height
        } else if upper < contentOffset.y {
            contentOffset.y = max(0, upper)
        }
    }

    /// UIKit's own holds the text, and is in every line that the system writes about a view.
    override var description: String { "\(Self.self)" }
}

extension MessageField: CustomReflectable {
    /// `dump` would print what was typed.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

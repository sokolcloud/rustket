import RustketCore
import RustketKit
import UIKit

/// All that rides on the keyboard, from top to bottom: a hairline, the files on their way, who is typing, `composer.line` with the bars of the
/// quotes, the box "Also send to channel", and the row of field and buttons, or in their place a question: what was
/// typed, its words and its button. It decides itself how high each part is; its owner gives it the room.
final class ComposerView: UIView {
    /// What is between the bars and the keyboard.
    struct Room {
        let height: CGFloat
        /// What lies over the upper end of the list. It gives way to line and row.
        let top: CGFloat
        /// Less than this is no list: the typing line gives way to it.
        let list: CGFloat
        /// What lies over the list goes before the list does.
        var isTopOptional = false
        /// Of the page. The files on their way take a third of it at most.
        var page = CGFloat.greatestFiniteMagnitude
    }

    let field = MessageField()
    let sendButton = UIButton(type: .system)
    /// There while the keyboard is on screen: with a list of no height nobody could drag the keyboard down. Its place
    /// is always kept, so that the field does not shift.
    let hideButton = UIButton(type: .system)
    /// Beside the field, or under it at the largest sizes.
    let attachButton = UIButton(type: .system)
    /// A finger has opened its menu, and one of the ways was chosen there.
    var attachOpened: () -> Void = {}
    var attaches: (FileWay) -> Void = { _ in }
    /// Its owner lets it go as far as the screen does.
    let hairline = UIView()

    private(set) var value = ComposerValue()
    /// The list has its row. The one answer to this: were it asked again of the places on screen, which are rounded, the
    /// two could differ, and what lies over the list would come and go with it for ever.
    private(set) var leavesList = false
    /// There is room for `Room.top`.
    private(set) var topFits = true

    private let typing = HostedView()
    /// The files on their way. They scroll where not all of them have room.
    let uploads = HostedView()
    var uploadActs = UploadActs()
    /// When a line there came, went or became another: its buttons, and those of the next one, may stand under a finger
    /// that came for something else.
    private var uploadsChangedAt: ContinuousClock.Instant?
    /// The line over the field and the bars of the quotes.
    let line = HostedLine()
    /// A question without the note behind it, never seen: how high its own words are.
    private let ownWords = HostedView()
    private let answer = HostedView()
    /// The box over the field of a thread.
    let also = HostedView()
    var setsAlso: (Bool) -> Void = { _ in }
    /// For a test.
    var now: () -> ContinuousClock.Instant = { .now }
    /// When the box came. The cross of an edit's bar may have stood where it is.
    private var alsoCameAt: ContinuousClock.Instant?
    /// A finger came down on the button under the question, and it was tapped.
    var answerTouched: () -> Void = {}
    var answered: (UnencryptedReason) -> Void = { _ in }
    /// The button of a quote's bar was tapped, and the one in the line.
    var removes: (_ id: String) -> Void = { _ in }
    var cancels: () -> Void = {}
    /// The one beside why nothing can be written.
    var unlocks: () -> Void = {}
    /// The one in the bar of an edit.
    var endsEdit: () -> Void = {}
    /// That button goes, and VoiceOver, which may stand on it, has to go somewhere.
    private var leaving: Leaving?
    /// The quotes whose bars were on the page, or below one that was.
    private var drawn: Set<String> = []
    /// The quote whose bar "Send" waits for: nothing goes out before it was in sight.
    private var unseen: String?
    var unseenCame: (ComposerValue.Bar) -> Void = { _ in }
    /// The box had no room when "Send" was tapped, and nothing went out for that.
    private var waitsForAlso = false
    var alsoCame: (ComposerValue.Also) -> Void = { _ in }
    /// The keyboard was sent away by its button.
    var hides: () -> Void = {}
    /// "Send" takes no tap now; its key does.
    var isSendResting = false {
        didSet { textChanged() }
    }
    /// The field's name in the empty field.
    private let prompt = UILabel()
    /// It has its size with it: the button draws a symbol without one larger, and forgets what it was told of its size.
    private var arrow: UIImage?
    /// The same of "Save".
    private var tick: UIImage?
    private var symbol: UIImage? { value.edit == nil ? arrow : tick }
    /// Whether what is typed goes out encrypted. By ear it is a part of the field's name.
    let lock = UIImageView()
    private let ring = UIActivityIndicatorView(style: .large)
    private lazy var height = heightAnchor.constraint(equalToConstant: 0)
    /// As the parts were given their room last.
    private var heights = Heights()

    private struct Heights: Equatable {
        var uploads: CGFloat = 0
        var typing: CGFloat = 0
        /// The line and the bars, as far as they are in sight.
        var line: CGFloat = 0
        /// The line is among them.
        var hasLine = false
        var also: CGFloat = 0
        /// 0: there is no row.
        var field: CGFloat = 0
        /// The button under a question.
        var answer: CGFloat = 0
        var isStacked = false
    }

    private enum Leaving {
        case bar(String, index: Int)
        case cancel
    }

    private static let button: CGFloat = 44
    private static let side: CGFloat = 8
    private static let gap: CGFloat = 4
    /// Of the field's text from its edge, without a lock.
    private static let inset: CGFloat = 8

    init() {
        super.init(frame: .zero)
        height.isActive = true
        for part in [
            uploads, typing, line, ownWords, answer, also, field, prompt, lock, hideButton, attachButton, sendButton,
            hairline,
        ] {
            addSubview(part)
        }
        ownWords.isHidden = true
        sendButton.accessibilityIdentifier = "composer.send"
        sendButton.addAction(UIAction { [weak self] _ in self?.tapped() }, for: .primaryActionTriggered)
        sendButton.addSubview(ring)
        ring.isUserInteractionEnabled = false
        ring.color = UIColor(resource: .secondaryText)
        hideButton.accessibilityIdentifier = "composer.keyboard"
        hideButton.isHidden = true
        hideButton.addAction(
            UIAction { [weak self] _ in
                self?.hides()
                self?.field.resignFirstResponder()
            }, for: .primaryActionTriggered)
        attachButton.accessibilityIdentifier = "room.attach"
        attachButton.isHidden = true
        attachButton.showsMenuAsPrimaryAction = true
        attachButton.addAction(UIAction { [weak self] _ in self?.attachOpened() }, for: .menuActionTriggered)
        field.layer.cornerRadius = Self.button / 2
        prompt.font = .preferredFont(forTextStyle: .body)
        prompt.adjustsFontForContentSizeCategory = true
        prompt.textColor = UIColor(resource: .secondaryText)
        prompt.numberOfLines = 0
        lock.contentMode = .center
        lock.tintColor = UIColor(resource: .secondaryText)
        hairline.isUserInteractionEnabled = false
        hairline.translatesAutoresizingMaskIntoConstraints = false
        typing.show(TypingWords(words: nil))
        typing.accessibilityElementsHidden = true
        line.show(nil)
        also.show(AlsoLine(also: nil))
        line.removes = { [weak self] id in
            guard let self else { return }
            if value.edit?.id == id { return endsEdit() }
            guard let index = value.quotes.firstIndex(where: { $0.id == id }) else { return }
            leaving = .bar(id, index: index)
            removes(id)
        }
        line.cancels = { [weak self] in
            self?.leaving = .cancel
            self?.cancels()
        }
        line.unlocks = { [weak self] in self?.unlocks() }
        line.placed = { [weak self] in self?.look(for: self?.line.inSight ?? []) }
        look()
        showRow()
        registerForTraitChanges([
            UITraitUserInterfaceStyle.self, UITraitAccessibilityContrast.self, UITraitPreferredContentSizeCategory.self,
            UITraitLegibilityWeight.self,
        ]) { (self: Self, _) in self.look() }
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { nil }

    // What it shows

    /// Changes only what is another. Afterwards it has to be given its room anew.
    func show(_ new: ComposerValue) {
        let old = value
        value = new
        if new.typing != old.typing {
            typing.show(TypingWords(words: new.typing))
            typing.accessibilityElementsHidden = new.typing == nil
        }
        if new.uploads != old.uploads { showUploads(from: old.uploads) }
        if new.attach != old.attach { showAttach() }
        if new.line != old.line {
            line.show(new.line)
            if var own = new.line, own.more != nil {
                own.more = nil
                ownWords.show(ComposerLineView(line: own))
            }
        }
        if new.also != old.also { also.show(AlsoLine(also: new.also) { [weak self] in self?.setAlso($0) }) }
        if new.bars != old.bars {
            line.show(new.bars)
            drawn.formIntersection(new.quotes.map(\.id))
            if !new.quotes.contains(where: { $0.id == unseen }) { unseen = nil }
            // Also where the height stays the same: the new ones are on the page now.
            setNeedsLayout()
        }
        aim(from: old)
        if new.question != old.question { showAnswer() }
        if new.words != old.words || (new.send, new.rests, new.hasField) != (old.send, old.rests, old.hasField)
            || new.hasRing != old.hasRing
            || new.edit?.id != old.edit?.id || new.mark != old.mark
        {
            showRow()
        }
        if new.mark?.isClosed != old.mark?.isClosed { look() }
        if (new.hasField, new.keepsPlace) != (old.hasField, old.keepsPlace) { look() }
    }

    private func showUploads(from old: [ComposerValue.Upload]) {
        uploadsChangedAt = now()
        var acts = uploadActs
        acts.act = { [weak self] act, id in
            guard let self else { return }
            if let uploadsChangedAt, now() - uploadsChangedAt < QuestionGate.delay { return }
            uploadActs.act(act, id)
        }
        uploads.show(UploadArea(rows: value.uploads, acts: acts), as: UploadRows(rows: value.uploads, acts: acts))
    }

    private func showAttach() {
        setNeedsLayout()
        guard let attach = value.attach else {
            attachButton.menu = nil
            return
        }
        attachButton.accessibilityLabel = attach.name
        func entry(_ title: String, _ symbol: String, _ id: String, _ way: FileWay) -> UIAction {
            let action = UIAction(title: title, image: UIImage(systemName: symbol)) { [weak self] _ in
                self?.attaches(way)
            }
            action.accessibilityIdentifier = id
            return action
        }
        attachButton.menu = UIMenu(
            children: [
                entry(attach.photos, "photo.on.rectangle", "attach.photos", .photos),
                attach.camera.map { entry($0, "camera", "attach.camera", .camera) },
                entry(attach.files, "folder", "attach.files", .files),
            ].compactMap { $0 })
    }

    private func setAlso(_ on: Bool) {
        if let alsoCameAt, now() - alsoCameAt < QuestionGate.delay { return }
        setsAlso(on)
    }

    /// Nothing goes to the room as well unless the person sees that it does.
    var isAlsoSeen: Bool { value.also?.isOn != true || heights.also > 0 }

    /// Why a message came back, or how to stop it, comes into sight, and so does the bar that was chosen. When one is
    /// removed nothing moves but what stood under it.
    private func aim(from old: ComposerValue) {
        let isToBeSeen = value.line?.kind == .error || value.line?.cancel != nil || value.quotes.isEmpty
        if value.line != old.line, isToBeSeen {
            line.aim(at: .line)
        } else if let edit = value.edit {
            if edit.id != old.edit?.id { line.aim(at: .bar(edit.id)) }
        } else if let chosen = value.chosen, chosen != old.chosen {
            line.aim(at: .bar(chosen.id))
        } else if !Set(old.quotes.map(\.id)).isSubset(of: value.quotes.map(\.id)) {
            line.aim(at: nil)
        }
    }

    /// The quotes that the person has had before their eyes, in their order, also those that have to be scrolled to.
    var seenQuotes: [String] { value.quotes.map(\.id).filter(drawn.contains) }

    /// The others can be scrolled to once the first one was there.
    private func look(for inSight: [String]) {
        let quotes = value.quotes.map(\.id)
        guard let first = quotes.first, !inSight.isEmpty else { return }
        if drawn.contains(first) || inSight.contains(first) { drawn.formUnion(quotes) }
        guard let bar = value.quotes.first(where: { $0.id == unseen }), inSight.contains(bar.id) else { return }
        unseen = nil
        unseenCame(bar)
    }

    /// Brings into sight what was not, the box or the first such bar, as soon as there is room for it.
    func showUnseen() {
        waitsForAlso = !isAlsoSeen
        guard let bar = value.quotes.first(where: { !drawn.contains($0.id) }) else { return }
        unseen = bar.id
        line.aim(at: .bar(bar.id))
    }

    /// Where VoiceOver goes once the button that was tapped has gone; nil: nowhere. To be asked after each change. Never
    /// the field: with a closed keyboard nobody has asked for it.
    func stop() -> UIView? {
        switch leaving {
        case .bar(let id, let index)?:
            guard !value.quotes.contains(where: { $0.id == id }) else { return nil }
            leaving = nil
            if !line.isHidden, !line.bars.isEmpty { return line.bars[min(index, line.bars.count - 1)].words }
            if !line.isHidden, line.isLineShown { return line.line }
        case .cancel?:
            guard value.line?.cancel == nil else { return nil }
            leaving = nil
        case nil: return nil
        }
        return sendButton.isHidden ? nil : sendButton
    }

    /// Where VoiceOver goes when the question of an edit has gone, which goes on.
    var editStop: UIView? {
        if !line.isHidden, value.edit != nil, let bar = line.bars.first { return bar.words }
        return sendButton.isHidden ? nil : sendButton
    }

    /// VoiceOver stands on the bar of the edit.
    var isEditHeard: Bool { value.edit != nil && line.bars.contains { Say.stands(on: $0) } }

    private func showAnswer() {
        let question = value.question
        answer.show(
            QuestionButton(question: question) { [weak self] in
                self?.answerTouched()
            } act: { [weak self] in
                if let question { self?.answered(question.why) }
            })
    }

    private func showRow() {
        let words = value.words
        let name = [words.spokenField ?? words.field, value.mark?.words].compactMap(\.self).joined(separator: ", ")
        if field.accessibilityLabel != name { field.accessibilityLabel = name }
        prompt.text = words.field
        sendButton.accessibilityLabel = words.send
        sendButton.accessibilityValue = words.sendState
        hideButton.accessibilityLabel = words.hide
        field.maySend = value.hasField && value.send == .on && !value.rests
        field.keepsSent = value.edit != nil
        if value.hasField != field.isEditable {
            // Before it can be written in again too: whoever has chosen some of it has asked for no keyboard.
            field.closeKeyboard { [weak self] in
                guard let self else { return }
                // A word that is being composed ends with the writing, and the owner of the text hears of it.
                if !value.hasField, field.markedTextRange != nil { field.unmarkText() }
                field.isEditable = value.hasField
            }
        }
        field.accessibilityIdentifier = value.hasField ? "composer.field" : "composer.kept"
        sendButton.setImage(hasRing ? nil : symbol, for: .normal)
        if hasRing != ring.isAnimating { hasRing ? ring.startAnimating() : ring.stopAnimating() }
        textChanged()
    }

    /// Until then the button that waits is only off.
    private var hasRing: Bool { value.send == .waits && value.hasRing }

    private func tapped() {
        if sendButton.isEnabled { field.send() }
    }

    /// The field has another text.
    func textChanged() {
        // Without a text it is asked whether the message is to be deleted.
        sendButton.isEnabled = field.maySend && (value.edit != nil || !field.isBlank) && !isSendResting
        prompt.isHidden = !value.hasField || field.textStorage.length > 0
    }

    var isKeyboardUp = false {
        didSet { if isKeyboardUp != oldValue { hideButton.isHidden = !(isKeyboardUp && value.hasField) } }
    }

    /// Colours of a layer follow nothing by themselves, nor does the size of a symbol keep within its button.
    private func look() {
        let isHigh = traitCollection.accessibilityContrast == .high
        hairline.backgroundColor = isHigh ? UIColor(resource: .fieldBorder) : .separator
        field.backgroundColor = isField ? .secondarySystemBackground : .clear
        field.layer.borderWidth = isField ? 1 : 0
        field.layer.borderColor = UIColor(resource: .fieldBorder).resolvedColor(with: traitCollection).cgColor
        func size(_ usual: CGFloat, _ most: CGFloat) -> UIImage.SymbolConfiguration {
            let grown = UIFontMetrics(forTextStyle: .body).scaledValue(for: usual, compatibleWith: traitCollection)
            return UIImage.SymbolConfiguration(pointSize: min(most, grown), weight: .regular, scale: .medium)
        }
        arrow = UIImage(systemName: "arrow.up.circle.fill", withConfiguration: size(28, 34))
        tick = UIImage(systemName: "checkmark.circle.fill", withConfiguration: size(28, 34))
        sendButton.setImage(hasRing ? nil : symbol, for: .normal)
        hideButton.setImage(UIImage(systemName: "keyboard.chevron.compact.down"), for: .normal)
        hideButton.setPreferredSymbolConfiguration(size(20, 26), forImageIn: .normal)
        attachButton.setImage(UIImage(systemName: "plus.circle"), for: .normal)
        attachButton.setPreferredSymbolConfiguration(size(24, 32), forImageIn: .normal)
        lock.image = value.mark.flatMap {
            UIImage(systemName: $0.isClosed ? "lock.fill" : "lock.open.fill", withConfiguration: size(14, 24))
        }
        let scale = (arrow?.size.height ?? 0) / max(1, ring.intrinsicContentSize.height)
        ring.transform = CGAffineTransform(scaleX: scale, y: scale)
        setNeedsLayout()
    }

    // How high it is

    /// A text has its place and look as in the field also before it is known whether there is one: as a rule there is, and
    /// nothing moves when it comes.
    private var isField: Bool { value.hasField || value.keepsPlace }

    /// At the largest sizes the buttons stand under the field, but not on a turned phone: there is no height for it
    /// above the keyboard, and the field is wide.
    private var isStacked: Bool {
        isField && traitCollection.preferredContentSizeCategory.isAccessibilityCategory
            && traitCollection.verticalSizeClass != .compact
    }

    private var hasRow: Bool { isField || !field.isBlank }

    /// A text without a field stands under the words of the line.
    private var fieldSide: CGFloat {
        isField
            ? Self.side : 16 - field.textContainerInset.left - field.textContainer.lineFragmentPadding
    }

    private func fieldWidth(_ isStacked: Bool) -> CGFloat {
        let buttons = isField && !isStacked ? before(isStacked) + Self.button + Self.gap : 0
        return max(0, bounds.width - 2 * fieldSide - buttons)
    }

    /// What the buttons before the field take of its width. Under it they take none.
    private func before(_ isStacked: Bool) -> CGFloat {
        isField && !isStacked ? (value.attach == nil && !value.keepsAttachPlace ? 1 : 2) * (Self.button + Self.gap) : 0
    }

    /// Of the row, beside the field itself.
    private func rest(_ isStacked: Bool) -> CGFloat { 2 * Self.gap + (isStacked ? Self.gap + Self.button : 0) }

    /// The lock stands within the field, before its text. Where the buttons stand under the field it is among them: there
    /// the text needs the whole width. The field's text, cursor and keyboard know nothing of it.
    private func placeLock(isStacked: Bool) {
        let width = isStacked ? 0 : (lock.image?.size.width ?? 0).rounded(.up)
        let inset = Self.inset + (width > 0 ? width + Self.gap : 0)
        if field.textContainerInset.left != inset { field.textContainerInset.left = inset }
    }

    /// As high as it is to be; its frame gets there with the next layout.
    var fitted: CGFloat { height.constant }

    /// What gives way to nothing: the row, with a field of one line, or the answer to the question and what was typed, if
    /// that has room beside the question's own words; and the line. `lineFits`: it is shown.
    private(set) var least: CGFloat = 0
    var lineFits: Bool { value.line == nil || heights.line > 0 && heights.hasLine }

    /// So many bars are shown at once; the others are scrolled to.
    private var mostBars: Int {
        traitCollection.verticalSizeClass == .compact
            || traitCollection.preferredContentSizeCategory.isAccessibilityCategory ? 1 : 3
    }

    /// The row goes first, then the box over it, which says where the text goes, then the line and 44 points of the
    /// first bar, then what lies over the list, then the list, then the files on their way, then the rest of that bar, which can be scrolled to, then a field of more lines, then more bars, then a line that
    /// gives way, then who is typing. All of it is decided by `least`: a field of more lines, too, leaves the list the
    /// row that it has beside one line. True: something has another height than before.
    func fit(_ room: Room) -> Bool {
        guard bounds.width > 0 else { return false }
        var new = Heights(isStacked: isStacked)
        placeLock(isStacked: new.isStacked)
        let rest = rest(new.isStacked)
        let asks = value.question != nil
        if asks { new.answer = answer.size(width: bounds.width).height.rounded(.up) }
        let hasRow = hasRow
        let row = hasRow ? max(Self.button, field.leastHeight) + rest : 0
        var least = asks ? new.answer : row
        if value.also != nil {
            let height = also.size(width: bounds.width).height.rounded(.up)
            if room.height - least >= height {
                new.also = height
                least += height
            }
        }
        let givesWay = value.line?.givesWay == true
        let hasLine = value.line != nil && !givesWay
        let first = value.bars.isEmpty ? 0 : line.barHeight(0, width: bounds.width)
        let lineHeight = hasLine ? line.lineHeight(width: bounds.width) : 0
        let whole = lineHeight + first
        // Of a question, what has to be read.
        let own = asks && value.line?.more != nil ? ownWords.size(width: bounds.width).height.rounded(.up) : whole
        // The rest of a long one can be scrolled to, but not in a strip where nothing can be read.
        func given(_ height: CGFloat) -> CGFloat {
            let given = min(height, room.height - least)
            return given >= min(own, Self.button) ? max(0, given) : 0
        }
        // What was typed gives way to the question and its answer, and not to the note behind them.
        let isRowShown = hasRow && (!asks || room.height - least - given(own) >= row)
        if asks, isRowShown { least += row }
        // The bars stand under a field alone, and no question gives way to them.
        new.line = given(lineHeight + min(first, Self.button))
        new.hasLine = hasLine
        let bare = least
        least += new.line
        self.least = least
        topFits = room.height - room.top >= least
        // It must not hang on an optional top: the bar over the list comes and goes with the list.
        leavesList = room.height - (topFits && !room.isTopOptional ? room.top : 0) - least >= room.list
        if room.isTopOptional, topFits, room.height - room.top - least < room.list { topFits = !leavesList }
        if !value.uploads.isEmpty {
            let whole = uploads.size(width: bounds.width).height.rounded(.up)
            let free = room.height - (topFits ? room.top : 0) - least - (leavesList ? room.list : 0)
            let given = min(whole, room.page / 3, free).rounded(.down)
            // Less than a button is of no use.
            if given >= min(whole, Self.button) { new.uploads = given }
        }
        if new.line > 0, first > 0 {
            let most = room.height - bare - (topFits ? room.top : 0) - (leavesList ? room.list : 0) - new.uploads
            new.line = max(new.line, min(whole, most.rounded(.down)))
        }
        var left = room.height - (topFits ? room.top : 0) - new.line - new.answer - new.also - new.uploads
        if isRowShown {
            new.field = max(Self.button, field.height(width: fieldWidth(new.isStacked), room: left))
            if leavesList {
                new.field = max(row - rest, min(new.field, (left - rest - room.list).rounded(.down)))
            }
            left -= new.field + rest
        }
        if new.line == whole {
            for index in value.bars.indices.prefix(mostBars).dropFirst() {
                let bar = line.barHeight(index, width: bounds.width)
                guard left - bar >= room.list else { break }
                new.line += bar
                left -= bar
            }
        }
        if givesWay {
            let whole = line.lineHeight(width: bounds.width)
            if left - whole >= room.list {
                new.line += whole
                left -= whole
                new.hasLine = true
            }
        }
        let slot = typing.size(width: bounds.width).height.rounded(.up)
        if left - slot >= room.list { new.typing = slot }
        guard new != heights else { return false }
        if new.also > 0, heights.also == 0 {
            alsoCameAt = now()
            if waitsForAlso, let also = value.also { alsoCame(also) }
            waitsForAlso = false
        }
        heights = new
        height.constant =
            new.uploads + new.typing + new.line + new.answer + new.also + (new.field > 0 ? new.field + rest : 0)
        setNeedsLayout()
        return true
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        let (width, size) = (bounds.width, Self.button)
        uploads.frame = CGRect(x: 0, y: 0, width: width, height: heights.uploads)
        uploads.isHidden = heights.uploads == 0
        typing.frame = CGRect(x: 0, y: heights.uploads, width: width, height: heights.typing)
        (typing.isHidden, line.isHidden) = (heights.typing == 0, heights.line == 0)
        line.isLineShown = heights.hasLine
        answer.isHidden = heights.answer == 0
        // Under a question's typed text, over a field.
        let under = value.question != nil && heights.field > 0 ? heights.field + rest(false) : 0
        line.frame = CGRect(x: 0, y: typing.frame.maxY + under, width: width, height: heights.line)
        answer.frame = CGRect(x: 0, y: line.frame.maxY, width: width, height: heights.answer)
        also.isHidden = heights.also == 0
        also.frame = CGRect(x: 0, y: line.frame.maxY, width: width, height: heights.also)
        let isGone = heights.field == 0 || value.keepsPlace && field.isBlank
        (field.isHidden, sendButton.isHidden) = (isGone, isGone || !value.hasField)
        hideButton.isHidden = !(isKeyboardUp && value.hasField)
        attachButton.isHidden = isGone || !value.hasField || value.attach == nil
        lock.isHidden = lock.image == nil
        guard !isGone else { return }
        let top = typing.frame.maxY + (value.question == nil ? heights.line : 0) + heights.also + Self.gap
        let isStacked = heights.isStacked
        field.frame = CGRect(
            x: fieldSide + before(isStacked), y: top, width: fieldWidth(isStacked), height: heights.field)
        // Beside its last line, or under it.
        let end = top + heights.field + (heights.isStacked ? Self.gap + size : 0)
        // The kept place of the one that is not always there is at the edge, or behind the other one under the field.
        let places = [Self.side, Self.side + size + Self.gap]
        let isFirst = !isStacked || value.attach == nil
        hideButton.frame = CGRect(x: places[isFirst ? 0 : 1], y: end - size, width: size, height: size)
        attachButton.frame = CGRect(x: places[isFirst ? 1 : 0], y: end - size, width: size, height: size)
        sendButton.frame = CGRect(x: width - Self.side - size, y: end - size, width: size, height: size)
        if let image = lock.image?.size {
            let line = (field.font?.lineHeight ?? 0).rounded(.up)
            let place = CGPoint(
                x: isStacked
                    ? sendButton.frame.minX - Self.gap - image.width
                    : field.frame.minX + Self.inset + field.textContainer.lineFragmentPadding,
                y: isStacked ? sendButton.frame.midY : field.frame.minY + field.textContainerInset.top + line / 2)
            lock.frame =
                CGRect(
                    x: place.x, y: place.y - image.height / 2, width: image.width, height: image.height
                ).integral
        }
        ring.center = CGPoint(x: size / 2, y: size / 2)
        let edges = field.textContainerInset
        let inner = field.frame.inset(by: edges).insetBy(dx: field.textContainer.lineFragmentPadding, dy: 0)
        let words = prompt.sizeThatFits(CGSize(width: inner.width, height: .greatestFiniteMagnitude))
        prompt.frame = CGRect(
            origin: inner.origin, size: CGSize(width: inner.width, height: min(inner.height, words.height)))
    }

    // By ear

    /// In the order in which they are read; what is not there is left out.
    override var accessibilityElements: [Any]? {
        get {
            let parts = value.question == nil ? [line, also, field] : [field, line, answer]
            return ([uploads, typing] + parts + [hideButton, attachButton, sendButton]).filter { !$0.isHidden }
        }
        set {}
    }
}

extension ComposerView: CustomReflectable {
    /// `dump` would print what was typed.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

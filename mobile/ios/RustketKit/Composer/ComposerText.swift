/// The text of a composer, together with a field that owns it while somebody types. The field tells its text with
/// the version it was written from last (`base`); what the app has done to the text since is done to that text too, so
/// that neither a key nor a text that came back is lost.
struct ComposerText: Unprinted {
    private(set) var text = ""
    /// Grows whenever the field has to be written again.
    private(set) var version: UInt64 = 0

    private enum Change: Unprinted {
        /// Went out: the field has emptied itself, or still tells of it.
        case took(String, stillTold: Bool?)
        /// Stands in front, whatever is done to the text behind it.
        case front(String)
    }

    /// The version that announced the newest field, or emptied it for good. What is told with an older one comes from a
    /// field before it, whose text the new one has already. One that was never written tells 0, as the new one may.
    private var born: UInt64 = 0

    /// All that stood in the newest field when it told last that a word is being composed there, and the version that it
    /// told with. What the app does to the text goes by the text without the word.
    private var composed: (whole: String, base: UInt64)?

    var isComposing: Bool { composed != nil }

    /// The text with the word that is being composed: what would be lost if the process ended now.
    var whole: String {
        guard let composed else { return text }
        // The field has not heard of anything here.
        var copy = self
        return copy.resolved(composed.whole, composed.base) ?? text
    }

    /// By the version that brought them.
    private var changes: [(version: UInt64, change: Change)] = []

    /// A text comes back in front of what was typed since.
    static func back(_ taken: String, _ typed: String) -> String {
        typed.isEmpty || taken.isEmpty ? taken + typed : taken + "\n" + typed
    }

    /// The person changed the field. `withWord`: all that stands in it, with a word that is still being composed; nil:
    /// there is none. False: the text is what it was.
    mutating func typed(_ told: String, base: UInt64, withWord: String? = nil) -> Bool {
        guard !isOld(base) else { return false }
        let new = resolved(told, base)
        composed = withWord.map { ($0, base) }
        guard let new, new != text else { return false }
        text = new
        // Its next write was made of another text.
        if base < version { version += 1 }
        return true
    }

    /// The field has given `told` away and is empty. Nil: it goes out. Else what the field has to show again: `told`,
    /// with what the person had not seen in front of it. Of an older field nothing goes out, and the text stays as it
    /// is.
    mutating func sent(_ told: String, base: UInt64, mayGo: Bool) -> String? {
        guard !isOld(base) else { return text }
        let whole = resolved(told, base) ?? text
        let goes = mayGo && whole == told
        composed = nil
        version += 1
        // Of the field before nothing counts any more: it is empty.
        changes = [(version, .took(told, stillTold: nil))]
        text = ""
        guard !goes else { return nil }
        putInFront(whole, version)
        return whole
    }

    mutating func comesBack(_ taken: String) {
        guard !taken.isEmpty else { return }
        version += 1
        putInFront(taken, version)
    }

    /// Another field, which is empty and was never written, shows the text from now on. A word that was being composed in
    /// the one before belongs to it.
    mutating func fieldIsNew() {
        let shown = whole
        (text, changes, composed) = ("", [], nil)
        version += 1
        born = version
        putInFront(shown, version)
    }

    /// What the field tells before it has been emptied counts no more.
    mutating func clear() {
        (text, changes, composed) = ("", [], nil)
        version += 1
        born = version
    }

    private func isOld(_ base: UInt64) -> Bool { base != 0 && base < born }

    private mutating func putInFront(_ front: String, _ version: UInt64) {
        guard !front.isEmpty else { return }
        text = Self.back(front, text)
        changes.append((version, .front(front)))
    }

    /// What `told` is with every change since `base`. Nil: an edit within a text that has gone out.
    private mutating func resolved(_ told: String, _ base: UInt64) -> String? {
        var text = told
        for index in changes.indices where changes[index].version > base {
            switch changes[index].change {
            case .front(let front): text = Self.back(front, text)
            case .took(let taken, let known):
                let rest = Self.rest(of: text, behind: taken)
                // A field that tells of something else first has emptied itself: all it tells of was typed since.
                let stillTold = known ?? (rest != nil)
                changes[index].change = .took(taken, stillTold: stillTold)
                guard stillTold else { continue }
                guard let rest else { return nil }
                text = rest
            }
        }
        return text
    }

    /// By scalars: a sign that joins the last letter of what was sent is a sign typed since.
    private static func rest(of text: String, behind taken: String) -> String? {
        let (all, front) = (text.unicodeScalars, taken.unicodeScalars)
        guard all.starts(with: front) else { return nil }
        return String(String.UnicodeScalarView(all.dropFirst(front.count)))
    }
}

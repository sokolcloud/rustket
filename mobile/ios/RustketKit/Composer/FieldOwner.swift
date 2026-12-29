import RustketCore

/// Whose text stands in the field of a room: the composer, or an edit as long as it is open. Each counts its versions
/// by itself (`ComposerText`).
@MainActor
protocol FieldOwner: AnyObject {
    var text: String { get }
    var version: UInt64 { get }
    /// The newest field.
    var link: FieldLink? { get set }
    /// Another field shows the text from now on.
    func fieldIsNew()
    /// The newest field goes, or belongs to somebody else: a word that was being composed there belongs to the text.
    func fieldEnds()
    /// The person changed the text of a field that was written last with the version `base`. `withWord`: that text with
    /// the word that is being composed; nil: there is none.
    func typed(_ text: String, base: UInt64, withWord: String?)
    /// The tap on the button. The field has given its text away and is empty. `seen`: the ids of the quotes whose bars
    /// stand on the page.
    func send(_ text: String, base: UInt64, seen: [String])
}

extension ComposerModel: FieldOwner {}

/// The field on the page of a room, whoever owns its text. A change of owner is a new `FieldLink`, in the same turn.
@MainActor
public final class RoomField {
    public typealias Write = @MainActor (_ text: String, _ version: UInt64) -> Void

    private let composer: ComposerModel
    private let edit: MessageEdit
    private let replace: Write
    private let write: Write
    private var link: FieldLink?

    /// `replace`: the text has another owner. It goes into the field in place of all that stands or waits there, also
    /// of a word that is being composed, whatever version was written before, and nothing is told of that. It runs at
    /// once. `write`: the same owner's text is another one; a version that the field has already changes nothing there.
    public init(_ writing: RoomWriting, replace: @escaping Write, write: @escaping Write) {
        (composer, edit) = (writing.composer, writing.edit)
        (self.replace, self.write) = (replace, write)
        edit.field = self
        follow()
    }

    /// The text has another owner, or the edit is another one.
    func follow() {
        // First: a word that is being composed belongs to the one that it was typed for.
        link?.ends()
        link = FieldLink(edit.isOpen ? edit : composer, replace: replace, write: write)
    }

    /// As of `FieldOwner`.
    public func typed(_ text: String, base: UInt64, withWord: String? = nil) {
        link?.typed(text, base: base, withWord: withWord)
    }

    /// The tap on "Send", or on "Save" of an edit, whose text stands in the field again when this returns.
    public func sent(_ text: String, base: UInt64, seen: [String]) { link?.sent(text, base: base, seen: seen) }

    /// The field goes for good.
    public func ends() {
        link?.ends()
        link = nil
        if edit.field === self { edit.field = nil }
    }
}

extension RoomField: CustomReflectable {
    /// `dump` would print what was typed.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

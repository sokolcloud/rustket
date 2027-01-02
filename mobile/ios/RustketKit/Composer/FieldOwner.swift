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
    /// stand on the page; nil: the tap does not count, and the text only stands there again. `onlyEncrypted`:
    /// it was made under the closed lock.
    func send(_ text: String, base: UInt64, seen: [String]?, onlyEncrypted: Bool)
}

extension ComposerModel: FieldOwner {}

/// What the button beside the field was drawn for, "Send" or "Save" of an edit. A tap brings it along
/// (`RoomWriting.button`): it counts only for the text and the sentence that the person had before their eyes.
public struct FieldTap: Equatable, Sendable, Unprinted {
    /// So long the button takes no tap once it is another one's, and after each failure.
    public static let rest = Duration.milliseconds(800)

    /// Of the message that is edited; nil: the button is the composer's.
    let message: String?
    let failures: Int
    /// The closed lock stood beside the field: what is sent by it goes out encrypted or not at all.
    var onlyEncrypted = false

    /// Meant for the same text and sentence. By the lock the tap itself says what it is for.
    public func isSame(as other: FieldTap) -> Bool { message == other.message && failures == other.failures }
}

/// The field on the page of a room, whoever owns its text. A change of owner is a new `FieldLink`, in the same turn.
@MainActor
public final class RoomField {
    public typealias Write = @MainActor (_ text: String, _ version: UInt64) -> Void

    private weak var writing: RoomWriting?
    private let composer: ComposerModel
    private let edit: MessageEdit
    private let replace: Write
    private let write: Write
    private var link: FieldLink?
    /// What could be undone in the field would bring back a text that was typed in an encrypted room as one that was not:
    /// it is to be forgotten.
    public var forgetsUndo: @MainActor () -> Void = {}
    /// The person has typed for the composer here.
    private(set) var isTyped = false

    /// `replace`: the text has another owner. It goes into the field in place of all that stands or waits there, also
    /// of a word that is being composed, whatever version was written before, and nothing is told of that. It runs at
    /// once. `write`: the same owner's text is another one; a version that the field has already changes nothing there.
    public init(_ writing: RoomWriting, replace: @escaping Write, write: @escaping Write) {
        self.writing = writing
        (composer, edit) = (writing.composer, writing.edit)
        (self.replace, self.write) = (replace, write)
        edit.pageIsNew()
        edit.field = self
        connect()
        // The sentence stands there before the person has seen the page.
        if edit.error != nil { writing.buttonRests() }
    }

    /// The text has another owner, or the edit is another one.
    func follow() {
        // First: a word that is being composed belongs to the one that it was typed for.
        link?.ends()
        connect()
        writing?.buttonRests()
        writing?.looksAtLock()
    }

    private func connect() {
        link = FieldLink(edit.isOpen ? edit : composer, replace: replace, write: write) { [weak self] in
            self?.writing?.buttonRests()
        }
    }

    /// As of `FieldOwner`.
    public func typed(_ text: String, base: UInt64, withWord: String? = nil) {
        if !edit.isOpen { isTyped = true }
        link?.typed(text, base: base, withWord: withWord)
    }

    /// The tap on "Send", or on "Save" of an edit, whose text stands in the field again when this returns, as every text
    /// does whose tap does not count. `tap`: what the button was drawn for; nil: it was not drawn yet.
    public func sent(_ text: String, base: UInt64, seen: [String], for tap: FieldTap?) {
        link?.sent(
            text, base: base, seen: writing?.takes(tap) == true ? seen : nil,
            onlyEncrypted: tap?.onlyEncrypted ?? true)
    }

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

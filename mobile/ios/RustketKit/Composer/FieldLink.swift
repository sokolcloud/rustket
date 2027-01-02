/// One field over the text of one owner, for as long as the text is that one's (`RoomField`). Of two fields, as while
/// one page slides away and another comes, the newer one alone is written to and listened to.
@MainActor
final class FieldLink {
    private let model: any FieldOwner
    private let write: RoomField.Write
    private let failed: @MainActor () -> Void

    /// `replace` puts the owner's text into the field at once, whatever stood there. `write` does it whenever the app
    /// has changed the text, in the same turn. A version that the field has already changes nothing there. `failed`: the
    /// owner says why a tap has done nothing.
    init(
        _ model: any FieldOwner, replace: RoomField.Write, write: @escaping RoomField.Write,
        failed: @escaping @MainActor () -> Void = {}
    ) {
        self.model = model
        self.write = write
        self.failed = failed
        model.fieldIsNew()
        model.link = self
        replace(model.text, model.version)
    }

    private var isNewest: Bool { model.link === self }

    /// The person changed the text of the field, which was written last with the version `base`. `withWord`: that text
    /// with the word that is being composed; nil: there is none.
    func typed(_ text: String, base: UInt64, withWord: String? = nil) {
        if isNewest { model.typed(text, base: base, withWord: withWord) }
    }

    /// The tap on "Send": the field has given its text away and is empty. `seen`: the ids of the quotes whose bars
    /// stand on the page, in their order; nil: the tap does not count. `onlyEncrypted`: as of `FieldTap`.
    func sent(_ text: String, base: UInt64, seen: [String]?, onlyEncrypted: Bool) {
        if isNewest { model.send(text, base: base, seen: seen, onlyEncrypted: onlyEncrypted) }
    }

    /// The field goes for good.
    func ends() {
        guard isNewest else { return }
        model.link = nil
        model.fieldEnds()
    }

    func tell() { write(model.text, model.version) }

    func fails() { failed() }
}

extension FieldLink: CustomReflectable {
    /// `dump` would print what was typed.
    nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

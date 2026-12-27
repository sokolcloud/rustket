/// One field over the text of a room. Of two fields, as while one page slides away and another comes, the newer one
/// alone is written to and listened to.
@MainActor
public final class FieldLink {
    private let model: ComposerModel
    private let write: @MainActor (_ text: String, _ version: UInt64) -> Void

    /// `write` puts the whole text into the field: at once what stands there now, and then whenever the app has changed
    /// it, in the same turn. A version that the field has already changes nothing there.
    public init(_ model: ComposerModel, write: @escaping @MainActor (_ text: String, _ version: UInt64) -> Void) {
        self.model = model
        self.write = write
        model.fieldIsNew()
        model.link = self
        tell()
    }

    private var isNewest: Bool { model.link === self }

    /// The person changed the text of the field, which was written last with the version `base`. `withWord`: that text
    /// with the word that is being composed; nil: there is none.
    public func typed(_ text: String, base: UInt64, withWord: String? = nil) {
        if isNewest { model.typed(text, base: base, withWord: withWord) }
    }

    /// The tap on "Send": the field has given its text away and is empty. `seen`: the ids of the quotes whose bars
    /// stand on the page, in their order.
    public func sent(_ text: String, base: UInt64, seen: [String]) {
        if isNewest { model.send(text, base: base, seen: seen) }
    }

    /// The field goes for good.
    public func ends() {
        guard isNewest else { return }
        model.link = nil
        model.fieldEnds()
    }

    func tell() { write(model.text, model.version) }
}

extension FieldLink: CustomReflectable {
    /// `dump` would print what was typed.
    public nonisolated var customMirror: Mirror { Mirror(self, children: [:]) }
}

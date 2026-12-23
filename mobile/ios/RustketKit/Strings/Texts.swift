import Foundation
import RustketCore

/// Turns the facade's `LocalizedText` and `TextLabel` into the text a person sees, with one
/// language file. What does not fit shows the key instead of failing, and is logged once by key and
/// argument name, never with a value.
public final class Texts: Sendable {
    public let language: TextLanguage

    private let file: LanguageFile
    private let log: @Sendable (String) -> Void
    private let reported = Reported()

    /// The argument that picks a plural form.
    private static let count = "count"
    /// Deeper nesting than the facade ever builds ends the resolution.
    private static let maxDepth = 8

    public init(directory: URL, language: TextLanguage, log: @escaping @Sendable (String) -> Void) {
        self.language = language
        self.log = log
        let name = "\(language.rawValue).json"
        do {
            let data = try Data(contentsOf: directory.appendingPathComponent(name))
            file = try JSONDecoder().decode(LanguageFile.self, from: data)
        } catch {
            file = LanguageFile(plural: .none, texts: [:], plurals: [:])
            log("l10n: cannot read \(name)")
        }
    }

    public func resolve(_ label: TextLabel) -> String {
        switch label {
        case .localized(let text): return resolve(text)
        case .verbatim(let text): return text
        }
    }

    public func resolve(_ text: LocalizedText) -> String {
        resolve(text, depth: 0)
    }

    private func resolve(_ text: LocalizedText, depth: Int) -> String {
        let key = text.key
        let forms = file.plurals[key]
        guard forms != nil || file.texts[key] != nil else {
            report(key, "l10n: unknown key \(key)")
            return key
        }
        guard depth < Self.maxDepth else {
            report(key, "l10n: \(key) nested deeper than \(Self.maxDepth)")
            return key
        }
        guard let forms else { return fill(file.texts[key] ?? key, text, count: nil, depth: depth) }

        let count: Int64
        switch argument(Self.count, of: text) {
        case .count(let value)?:
            count = value
        case nil:
            reportMissing(Self.count, of: key)
            count = 0
        case .text?, .localized?:
            report("\(key)#\(Self.count)", "l10n: \(key): count is not a count")
            return key
        }
        let form = file.plural.form(count)
        guard let template = forms[form.rawValue] else {
            report("\(key)#\(form.rawValue)", "l10n: \(key) lacks the form \(form.rawValue)")
            return key
        }
        return fill(template, text, count: count, depth: depth)
    }

    /// Puts the arguments into `%{name}`; any other `%` is a `%`. One pass over the template: what
    /// is inserted is never read for placeholders. By scalars, not by characters: a combining mark
    /// after the brace (Thai) would hide it.
    private func fill(_ template: String, _ text: LocalizedText, count: Int64?, depth: Int) -> String {
        var result = ""
        var rest = template.unicodeScalars[...]
        while let placeholder = Placeholder(firstIn: rest) {
            result += String(rest[..<placeholder.start])
            if let count, placeholder.name == Self.count {
                result += String(count)
            } else {
                result += value(placeholder.name, of: text, depth: depth)
            }
            rest = rest[placeholder.end...]
        }
        return result + String(rest)
    }

    private func value(_ name: String, of text: LocalizedText, depth: Int) -> String {
        switch argument(name, of: text) {
        case .text(let value)?:
            return value
        case .count(let value)?:
            return String(value)
        case .localized(let value)?:
            return resolve(value, depth: depth + 1)
        case nil:
            reportMissing(name, of: text.key)
            return ""
        }
    }

    /// The first of two arguments with one name counts.
    private func argument(_ name: String, of text: LocalizedText) -> TextValue? {
        text.args.first { $0.name == name }?.value
    }

    private func reportMissing(_ name: String, of key: String) {
        report("\(key)#\(name)", "l10n: \(key) lacks the argument \(name)")
    }

    private func report(_ problem: String, _ line: String) {
        if reported.insert(problem) { log(line) }
    }
}

/// One `%{name}` of a template.
private struct Placeholder {
    let name: String
    let start: String.Index
    let end: String.Index

    /// Nil when there is none.
    init?(firstIn text: Substring.UnicodeScalarView) {
        var from = text.startIndex
        while let percent = text[from...].firstIndex(of: "%") {
            from = text.index(after: percent)
            guard from < text.endIndex, text[from] == "{" else { continue }
            guard let close = text[from...].firstIndex(of: "}") else { return nil }
            name = String(text[text.index(after: from)..<close])
            start = percent
            end = text.index(after: close)
            return
        }
        return nil
    }
}

/// `Strings/<language>.json`, written by crates/rustket-l10n.
struct LanguageFile: Decodable, Sendable {
    let plural: PluralRule
    let texts: [String: String]
    /// The forms of each plural group by the name of the form.
    let plurals: [String: [String: String]]
}

enum PluralForm: String, Sendable {
    case one, few, many
}

/// `PluralRule::variant` of crates/rustket-l10n.
enum PluralRule: String, Decodable, Sendable {
    case oneOther = "one_other"
    case eastSlavic = "east_slavic"
    case none

    /// A negative count goes by its absolute value; `abs` would trap on the smallest one.
    func form(_ count: Int64) -> PluralForm {
        let n = count.magnitude
        switch self {
        case .oneOther:
            return n == 1 ? .one : .many
        case .eastSlavic:
            if n % 10 == 1, n % 100 != 11 { return .one }
            if (2...4).contains(n % 10), !(12...14).contains(n % 100) { return .few }
            return .many
        case .none:
            return .many
        }
    }
}

/// The problems already logged.
private final class Reported: @unchecked Sendable {
    private let lock = NSLock()
    private var problems: Set<String> = []

    /// Whether `problem` is new.
    func insert(_ problem: String) -> Bool {
        lock.withLock { problems.insert(problem).inserted }
    }
}

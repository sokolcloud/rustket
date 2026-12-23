import Foundation
import XCTest

/// What the views' sources must not hold, found in their text.
private enum ViewSourceRules {
    /// The only file that posts notifications to VoiceOver, below `mobile/ios`.
    static let announcer = "Rustket/App/Say.swift"

    /// One "<file>:<line>: <what>" for each breach, in the order of the rules.
    static func breaches(file: String, source: String) -> [String] {
        let code = SwiftText.withoutWords(source)
        var found: [String] = []
        func report(_ index: String.Index, _ what: String) {
            let line = code[..<index].filter(\.isNewline).count + 1
            found.append("\(file):\(line): \(what)")
        }
        // By default no boundary stands at the dot of "SwiftUI.Text".
        func places(_ pattern: Regex<Substring>) -> [String.Index] {
            code.ranges(of: pattern.wordBoundaryKind(.simple)).map(\.lowerBound)
        }
        func forbid(_ pattern: Regex<Substring>, _ what: String) {
            for place in places(pattern) { report(place, what) }
        }

        if file != announcer {
            forbid(
                #/\bAccessibilityNotification\b|\bUIAccessibility\s*\.\s*post\b/#, "a notification outside Say.swift")
        }
        forbid(#/\blineLimit\(\s*(?:\.\.\.\s*)?1\s*[,)]/#, "a limit of one line")
        forbid(#/\.system\(\s*size\s*:|\bfixedSize\s*:|\b[a-zA-Z]*[sS]ystemFont\(\s*ofSize\s*:/#, "a fixed font size")
        // SwiftUI gives the label of a field to nobody: without its own name VoiceOver reads only the prompt.
        for field in places(#/\b(?:TextField|SecureField)\(/#) {
            let expression = code[field..<SwiftText.endOfChain(in: code, from: field)]
            let names = SwiftText.occurrences(of: ".accessibilityLabel(", in: expression)
                .filter { $0.depth == 0 }
                .map { SwiftText.insides(in: code, at: code[$0.0...].firstIndex(of: "(")!) }
            if names.count != 1 || names.first != SwiftText.label(in: code, of: field) {
                report(field, "a text field whose accessibilityLabel is not its label")
            }
        }
        let words =
            #/(?:\b(?:Text|Button|Label|Toggle|Link|Section|Picker|Menu)|\.(?:navigationTitle|alert|confirmationDialog|accessibilityLabel|accessibilityHint|accessibilityValue))\(/#
        for call in places(words) where SwiftText.firstArgumentHoldsLiteral(in: code, of: call) {
            report(call, "a literal shown to a person")
        }
        return found
    }
}

/// As much of Swift's syntax as the rules need.
private enum SwiftText {
    /// The source with its comments and the insides of its string literals blanked, the lines kept:
    /// what is left between brackets is balanced, and a comment breaks no rule.
    static func withoutWords(_ source: String) -> String {
        var scanner = Scanner(source)
        scanner.code(untilBracketCloses: false)
        return String(scanner.out)
    }

    /// The end of the expression at `start`: a name, its brackets, trailing closures and modifiers.
    static func endOfChain(in code: String, from start: String.Index) -> String.Index {
        var end = start
        // A modifier may stand on a line of its own, also after "#if" and the like.
        let link = #/(?:\s*\#(?:if|elseif|else|endif)[^\n]*\n)*\s*\.\s*\w+/#
        let closure = #/\s*(?:\w+\s*:\s*)?\{/#
        if let name = code[end...].prefixMatch(of: #/\w+/#) { end = name.range.upperBound }
        while true {
            if end < code.endIndex, code[end] == "(" {
                end = afterBracket(in: code, at: end)
            } else if let next = code[end...].prefixMatch(of: closure) {
                end = afterBracket(in: code, at: code.index(before: next.range.upperBound))
            } else if let next = code[end...].prefixMatch(of: link) {
                end = next.range.upperBound
            } else {
                return end
            }
        }
    }

    /// What stands between the bracket at `open` and its partner, without white space.
    static func insides(in code: String, at open: String.Index) -> String {
        code[code.index(after: open)..<code.index(before: afterBracket(in: code, at: open))]
            .filter { !$0.isWhitespace }
    }

    /// The closure right behind the brackets of the call at `start`; nil when there is none.
    static func label(in code: String, of start: String.Index) -> String? {
        guard let open = code[start...].firstIndex(of: "("),
            let closure = code[afterBracket(in: code, at: open)...].prefixMatch(of: #/\s*\{/#)
        else { return nil }
        return insides(in: code, at: code.index(before: closure.range.upperBound))
    }

    /// A literal in the first argument of the call at `start` itself, not within brackets in there.
    static func firstArgumentHoldsLiteral(in code: String, of start: String.Index) -> Bool {
        guard let open = code[start...].firstIndex(of: "(") else { return false }
        var depth = 0
        for character in code[open...] {
            if "([{".contains(character) { depth += 1 }
            if ")]}".contains(character) { depth -= 1 }
            if depth == 0 || depth == 1 && character == "," { return false }
            if depth == 1, character == "\"" { return true }
        }
        return false
    }

    /// Where `word` stands in `code`, and within how many brackets.
    static func occurrences(of word: String, in code: Substring) -> [(String.Index, depth: Int)] {
        var (depth, found) = (0, [(String.Index, depth: Int)]())
        for index in code.indices {
            if "([{".contains(code[index]) { depth += 1 }
            if ")]}".contains(code[index]) { depth -= 1 }
            if code[index...].hasPrefix(word) { found.append((index, depth)) }
        }
        return found
    }

    /// Behind the bracket that closes the one at `open`; the end when none does.
    private static func afterBracket(in code: String, at open: String.Index) -> String.Index {
        var depth = 0
        for index in code[open...].indices {
            if "([{".contains(code[index]) { depth += 1 }
            if ")]}".contains(code[index]) { depth -= 1 }
            if depth == 0 { return code.index(after: index) }
        }
        return code.endIndex
    }

    private struct Scanner {
        private let text: [Character]
        private var at = 0
        private(set) var out: [Character] = []

        init(_ source: String) { text = Array(source) }

        private func sees(_ word: String) -> Bool { text[at...].starts(with: word) }

        private mutating func keep(_ count: Int = 1) {
            out += text[at..<min(at + count, text.count)]
            at = min(at + count, text.count)
        }

        private mutating func blank(_ count: Int = 1) {
            out += text[at..<min(at + count, text.count)].map { $0.isNewline ? $0 : " " }
            at = min(at + count, text.count)
        }

        /// To the end, or behind the bracket that closes the one before.
        mutating func code(untilBracketCloses inside: Bool) {
            var depth = 1
            while at < text.count {
                if sees("//") {
                    while at < text.count, !text[at].isNewline { blank() }
                } else if sees("/*") {
                    comment()
                } else if let hashes = literalStart() {
                    literal(hashes)
                } else {
                    if text[at] == "(" { depth += 1 }
                    if text[at] == ")" { depth -= 1 }
                    keep()
                    if inside, depth == 0 { return }
                }
            }
        }

        /// Comments nest.
        private mutating func comment() {
            var depth = 0
            repeat {
                if sees("/*") {
                    depth += 1
                    blank(2)
                } else if sees("*/") {
                    depth -= 1
                    blank(2)
                } else {
                    blank()
                }
            } while depth > 0 && at < text.count
        }

        /// The number of "#" before a literal that begins here.
        private func literalStart() -> Int? {
            let hashes = text[at...].prefix { $0 == "#" }.count
            return at + hashes < text.count && text[at + hashes] == "\"" ? hashes : nil
        }

        private mutating func literal(_ hashes: Int) {
            keep(hashes)
            let marks = String(repeating: "#", count: hashes)
            let quotes = sees("\"\"\"") ? "\"\"\"" : "\""
            keep(quotes.count)
            while at < text.count, !sees(quotes + marks) {
                if sees("\\" + marks + "(") {
                    blank(1 + hashes)
                    keep()
                    code(untilBracketCloses: true)
                } else if sees("\\" + marks) {
                    blank(2 + hashes)
                } else {
                    blank()
                }
            }
            keep(quotes.count + hashes)
        }
    }
}

/// The rules of accessibility and of the texts that every view of the app keeps to, read in the
/// sources: no picture and no tree of the app shows a breach.
final class ViewSourcesTests: XCTestCase {
    private struct Source {
        let file: String
        let text: String
    }

    /// Every Swift file of the app. In Xcode on a simulator the checkout may be out of reach.
    private func sources() throws -> [Source] {
        let ios = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let files: [String]
        do {
            files = try FileManager.default.subpathsOfDirectory(atPath: ios.appendingPathComponent("Rustket").path)
        } catch {
            #if SWIFT_PACKAGE
                throw error
            #else
                throw XCTSkip("the sources of the app cannot be read here")
            #endif
        }
        return try files.filter { $0.hasSuffix(".swift") }.sorted().map { file in
            let file = "Rustket/\(file)"
            return Source(file: file, text: try String(contentsOf: ios.appendingPathComponent(file), encoding: .utf8))
        }
    }

    func testTheViewsKeepTheRules() throws {
        let sources = try sources()
        XCTAssertFalse(sources.isEmpty, "no source file found")
        let breaches = sources.flatMap { ViewSourceRules.breaches(file: $0.file, source: $0.text) }
        XCTAssertEqual(breaches, [], "\n" + breaches.joined(separator: "\n"))
    }

    // The rules themselves, on invented sources

    private func lines(_ source: String, file: String = "Rustket/A.swift") -> [String] {
        ViewSourceRules.breaches(file: file, source: source)
    }

    func testOnlyOneFilePostsNotifications() {
        for post in ["AccessibilityNotification.Announcement(x).post()", "UIAccessibility.post(notification: n)"] {
            let source = "import SwiftUI\n\(post)\n"
            XCTAssertEqual(lines(source), ["Rustket/A.swift:2: a notification outside Say.swift"])
            XCTAssertEqual(lines(source, file: "Rustket/App/Say.swift"), [])
            XCTAssertEqual(lines(source, file: "Rustket/Screens/Say.swift").count, 1)
        }
        XCTAssertEqual(lines("UIAccessibility.isVoiceOverRunning"), [])
    }

    func testNoTextIsHeldToOneLine() {
        XCTAssertEqual(lines("Text(a)\n    .lineLimit(1)"), ["Rustket/A.swift:2: a limit of one line"])
        XCTAssertEqual(lines("Text(a).lineLimit(1, reservesSpace: true)").count, 1)
        XCTAssertEqual(lines("Text(a).lineLimit(...1)").count, 1)
        XCTAssertEqual(lines("Text(a).lineLimit(nil).lineLimit(10)"), [])
    }

    func testNoFontHasAFixedSize() {
        for font in [".system(size: 17)", ".custom(a, fixedSize: 17)", "Font(UIFont.boldSystemFont(ofSize: 17))"] {
            XCTAssertEqual(lines("Text(a).font(\(font))"), ["Rustket/A.swift:1: a fixed font size"], font)
        }
        XCTAssertEqual(lines("Text(a).font(.system(.body, design: .monospaced))"), [])
    }

    func testAFieldIsNamedByItsOwnLabel() {
        let breach = "a text field whose accessibilityLabel is not its label"
        let far = """
            // The address.
            TextField(text: $address, prompt: Text(prompt)) { Text(verbatim: label) }
                .keyboardType(.URL)
                // The name.
                .onSubmit { connect(")") }
                #if DEBUG
                    .accessibilityIdentifier("a")
                #endif
                .accessibilityLabel(
                    Text(verbatim: label))
            """
        XCTAssertEqual(lines(far), [])
        XCTAssertEqual(
            lines(far.replacing("Text(verbatim: label))", with: "Text(verbatim: other))")),
            ["Rustket/A.swift:2: \(breach)"])
        let unnamed = """
            VStack {
                Image(a).accessibilityLabel(Text(label))
                TextField(text: $address) { Text(label) }
                    .overlay { Image(a).accessibilityLabel(Text(label)) }
                    .accessibilityHint(help)
                Image(a).accessibilityLabel(Text(label))
            }
            .accessibilityLabel(Text(label))
            """
        XCTAssertEqual(lines(unnamed), ["Rustket/A.swift:3: \(breach)"])
        // Without a closure there is no label to compare with.
        XCTAssertEqual(
            lines("SwiftUI.SecureField(a, text: $b).accessibilityLabel(a)"), ["Rustket/A.swift:1: \(breach)"])
    }

    func testNoLiteralIsShown() {
        let shown = [
            "Text(\"a\")", "Button(\"a\") {}", "Label(\"a\", systemImage: b)", "Toggle(\"a\", isOn: $b)",
            "list.navigationTitle(\"a\")", "Text(\n\"a\")", "Text(\"\\(a)\")",
            "Text(\"\"\"\na\n\"\"\")", "Text(#\"a\"#)", "SwiftUI.Text(\"a\")",
            "Text(verbatim: \"a\")", "Link(\"a\", destination: b)", "Section(\"a\") {}",
            "a.alert(\"a\", isPresented: $b) {}",
            "Text(b ? \"a\" : c)", "Text(verbatim: b(c) ?? \"a\")", "Button(b ? c : \"a\") {}",
            "a.accessibilityLabel(\"a\")", "a.accessibilityLabel(Text(verbatim: \"a\"))", "a.accessibilityHint(\"a\")",
        ]
        for source in shown {
            XCTAssertEqual(lines(source), ["Rustket/A.swift:1: a literal shown to a person"], source)
        }
        XCTAssertEqual(lines("#if DEBUG\nText(\"a\")\n#endif"), ["Rustket/A.swift:2: a literal shown to a person"])
        let passing = [
            "Text(verbatim: name)", "Text(texts.resolve(L10n.a))", "Button(a) {}", "Image(systemName: \"lock\")",
            "list.navigationTitle(title)", "RichText(\"a\")", "a.accessibilityIdentifier(\"a\")",
            "Link(destination: a) {}", "Label(a, systemImage: \"lock\")", "Text(verbatim: a[\"b\"] ?? b(\"c\"))",
        ]
        for source in passing {
            XCTAssertEqual(lines(source), [], source)
        }
    }

    func testCommentsAndWordsAreNoCode() {
        XCTAssertEqual(lines("// .lineLimit(1)\n/* Text(\"a\") /* b */ .lineLimit(1) */"), [])
        XCTAssertEqual(lines("let a = \"\\\" .lineLimit(1)\""), [])
        XCTAssertEqual(lines("let a = #\"\" .lineLimit(1) \\\"#"), [])
        // What follows a literal, a comment or an interpolation is code again.
        let after = [
            #"let a = "// \(b(")")) (" /* " */"#, #"let c = """"#, #"" ("#, #"""""#, "Text(a).lineLimit(1)",
        ]
        XCTAssertEqual(lines(after.joined(separator: "\n")), ["Rustket/A.swift:5: a limit of one line"])
    }
}

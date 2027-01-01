import Foundation
import XCTest

/// What the views' sources must not hold, found in their text.
private enum ViewSourceRules {
    /// The only file that posts notifications to VoiceOver, below `mobile/ios`.
    static let announcer = "Rustket/App/Say.swift"
    /// The only file that shows the screens of a workspace.
    static let root = "Rustket/App/RootView.swift"

    /// The only file that knows the system's sign-in window.
    static let browser = "Rustket/App/BrowserSession.swift"
    /// The only file of the Kit that looks at a scheme: the one that the core gave for a sign-in.
    static let driver = "RustketKit/App/BrowserDriver.swift"
    /// The only file that shows the panel of a code.
    static let login = "Rustket/Screens/LoginScreen.swift"
    /// The only file that asks whether the account of a link is the person's own.
    static let panels = "Rustket/Screens/BrowserPanels.swift"
    /// The only file that cleans the keychain at the first start.
    static let core = "Rustket/App/CoreFactory.swift"
    /// The only file that tells a room's reading what was seen: another one could mark what nobody saw.
    static let witness = "Rustket/Timeline/TimelineWitness.swift"
    /// The only file with a field of UIKit, and the only one that may open the keyboard. The trial's pages are not looked at.
    static let field = "Rustket/Composer/MessageField.swift"
    /// The only file that knows the system's notifications.
    static let notifications = "Rustket/App/PushCenter.swift"
    /// The only other file that names a registration with Apple: the system answers there.
    static let delegate = "Rustket/App/AppDelegate.swift"
    /// The only file that writes the pasteboard, and asks it for its numbers. None reads what is there.
    static let clipboard = "Rustket/App/Clipboard.swift"
    /// The only other file with a text view of UIKit: one in which nobody types.
    static let textPage = "Rustket/Timeline/TextPage.swift"
    /// The only other field: that of a report. It never opens the keyboard by itself.
    static let reportField = "Rustket/People/ReportField.swift"
    /// The only field of UIKit's for one line: that of a password. A tap on its row opens the keyboard.
    static let secretField = "Rustket/Encryption/SecretField.swift"
    /// The only file with a font that does not grow: an avatar's letter fills a picture of a fixed size.
    static let avatar = "Rustket/Screens/Avatar.swift"

    /// The only file with a stack that has a path.
    static let pageStack = "Rustket/Screens/PageStack.swift"

    /// The only views that read a way to a message. The one with the stack would lose a page by it.
    static let wayLine = "Rustket/Screens/WayLine.swift"

    /// The file with the button whose words are grey while it is disabled.
    static let parts = "Rustket/Screens/Parts.swift"
    /// The texts that do not grow to the largest size, from the top of each file: the bars' titles and buttons,
    /// and a room's marks.
    static let heldSizes = [
        "Rustket/Screens/RoomListScreen.swift": ["...DynamicTypeSize.xxLarge", "...DynamicTypeSize.accessibility1"],
        "Rustket/Screens/RoomScreen.swift": ["...DynamicTypeSize.xxLarge"],
        "Rustket/Screens/ThreadBar.swift": ["...DynamicTypeSize.xxLarge", "...DynamicTypeSize.xxLarge"],
        "Rustket/Screens/WorkspaceMenu.swift": ["...DynamicTypeSize.accessibility1"],
        "Rustket/Screens/RoomLine.swift": ["...DynamicTypeSize.accessibility3"],
        // At most two steps smaller than the person's own, where a word would be broken.
        "Rustket/Encryption/SecretWords.swift": ["size"],
    ]

    /// XCTest on Linux cannot start such a test, and the whole program ends before its first one.
    static func stuckTests(file: String, source: String) -> [String] {
        let code = SwiftText.withoutWords(source)
        let classes = code.ranges(of: #/@MainActor\s+(?:\w+\s+)*class\s[^{]*\{/#).map { found in
            found.lowerBound..<SwiftText.afterBracket(in: code, at: code.index(before: found.upperBound))
        }
        return code.matches(of: #/(@MainActor\s+)?(func\s+test\w*\(\))([^{]*)\{/#).compactMap { test in
            let start = test.output.2.startIndex
            let isOnMain = test.output.1 != nil || classes.contains { $0.contains(start) }
            guard isOnMain, !test.output.3.contains("async") else { return nil }
            let line = code[..<start].filter(\.isNewline).count + 1
            return "\(file):\(line): a test on the main actor that is not async"
        }
    }

    /// One "<file>:<line>: <what>" for each breach, in the order of the rules. The Kit has no views: only
    /// what holds for a link and for what is typed is looked for there.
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

        // Another app could read there what belongs to a sign-in, and what lies there is not for this one; and nothing
        // goes over plain HTTP.
        let writes = #/UIPasteboard\s*\.\s*general\s*\.\s*(?:string\s*=(?!=)|setItems\s*\()/#
        let numbers = #/UIPasteboard\s*\.\s*general\s*\.\s*(?:numberOfItems|changeCount)\b/#
        // The type of what a copy is put there with.
        let options = #/UIPasteboard\s*\.\s*OptionsKey\b/#
        for place in places(#/\bUIPasteboard\b/#)
        where file != clipboard
            || [writes, numbers, options].allSatisfy({ code[place...].prefixMatch(of: $0) == nil })
        {
            report(place, "the pasteboard")
        }
        forbid(#/\bsetAllowCleartext\b/#, "cleartext allowed")
        if file != browser {
            forbid(#/\b(?:print|debugPrint|dump|NSLog|os_log)\s*\(/#, "something printed")
            for call in places(#/\b(?:log|(?:logger|Logger\([^)]*\))\s*\.\s*\w+)\(/#) {
                let open = SwiftText.lastOpenBracket(in: code, of: call)
                let said = SwiftText.insides(in: code, at: open)
                if said.contains(#/(?i)address|url|link|absoluteString/#) { report(call, "an address in the log") }
            }
        }
        // Another one could put the system's question at a wrong time, or register a phone whose switch is off.
        if file != notifications {
            forbid(
                #/\bUserNotifications\b|\bUN(?:User)?Notification\w*/#,
                "the system's notifications outside PushCenter.swift")
            if file != delegate {
                forbid(
                    #/\b\w*[rR]egister\w*ForRemoteNotifications\w*/#,
                    "a registration for notifications outside PushCenter.swift")
            }
        }
        // Only the core reads a link: a second reader could let a stranger's one sign in.
        let read =
            #/\bURLComponents\b|\bURLQueryItem\b|\.\s*(?:host|scheme|query|queryItems|fragment)\b(?!\s*:)/#
        for place in places(read) {
            let before = code[..<place].filter { !$0.isWhitespace }
            let after = code[place...].prefix(40).filter { !$0.isWhitespace }
            let isOurs =
                file == driver && before.hasSuffix("scheme:page") && after.hasPrefix(".scheme,")
                // The address that it opens is the core's own.
                || file == browser && before.hasSuffix(".contains(url") && after.hasPrefix(".scheme?.lowercased())")
            if !isOurs { report(place, "a link read outside the core") }
        }
        if file.hasPrefix("RustketKit/") { return found }

        if file != announcer {
            forbid(
                #/\bAccessibilityNotification\b|\bUIAccessibility\s*\.\s*post\b/#, "a notification outside Say.swift")
        }
        if file != witness {
            forbid(
                #/\.\s*(?:laidOut|listChanged|listGone|moves|moved|menu)\(|\bRoomLayout\(|\bListOnScreen\(/#,
                "a room's reading told outside TimelineWitness.swift")
        }
        if file != field, !file.hasPrefix("Rustket/Debug/") {
            let hasView =
                file == reportField
                || file == textPage && code.contains("isEditable = false") && !code.contains("isEditable = true")
            forbid(
                file == secretField
                    ? #/\bUITextView\b/# : hasView ? #/\bUITextField\b/# : #/\bUITextView\b|\bUITextField\b/#,
                "a field outside MessageField.swift")
            if file != secretField {
                forbid(#/\bbecomeFirstResponder\b/#, "the keyboard opened without a tap")
            }
        }
        // Asked for once, it gives the field the old text system for good.
        forbid(#/\.\s*layoutManager\b/#, "the old text system")
        for limit in places(#/\blineLimit\(|\blines\s*:/#)
        where SwiftText.argument(in: code, of: limit).contains(#/(?:^|\W)1(?!\w|\.\.)|\.\.<2(?!\w)/#) {
            report(limit, "a limit of one line")
        }
        forbid(#/\b(?:numberOfLines|maximumNumberOfLines)\s*=\s*1\b/#, "a limit of one line")
        forbid(#/\badjustsFontSizeToFitWidth\s*=\s*true\b/#, "a text that shrinks")
        // Unlike a text style's it keeps its size.
        forbid(#/\bUIFont\(\s*(?:name|descriptor)\s*:/#, "a fixed font size")
        // The page of a room says so when the system has no app for a link; this says nothing.
        forbid(#/\bUIApplication\s*\.\s*shared\s*\.\s*open\b/#, "a link that leads out beside openURL")
        let greys =
            #/\.(?:(?:secondary|tertiary|quaternary)(?:Label)?|(?:light|dark|system)?[gG]ray\d?|placeholderText)\b/#
        for grey in places(greys) {
            // A disabled button keeps the system's grey.
            let isButton = file == parts && code[..<grey].hasSuffix("(usable ? Color(.onAccent) : Color")
            if !isButton || places(#/\busable \? Color\(/#).count != 1 {
                report(grey, "a grey that is not SecondaryText")
            }
        }
        let sizes = places(#/\.dynamicTypeSize\(/#)
        if sizes.map({ SwiftText.argument(in: code, of: $0) }) != heldSizes[file] ?? [] {
            for size in sizes { report(size, "a text that does not grow to every size") }
        }
        forbid(#/\.environment\(\s*\\\.dynamicTypeSize\b/#, "a text that does not grow to every size")
        if file != pageStack {
            forbid(#/\bNavigationStack\s*\(\s*path\b/#, "a stack that is not asked again for a refused page")
        }
        if file != wayLine, file.hasPrefix("Rustket/") {
            forbid(#/\b(?:isOnTheWay|wayNumber)\b/#, "a view beside the thin line that reads the way")
        }
        // They type the digits of the keyboard's language; a server takes 0 to 9 only.
        forbid(#/\.(?:numberPad|decimalPad|numbersAndPunctuation)\b/#, "a keyboard with other digits")
        let letters = file == avatar ? places(#/\bfunc\s+letterFont\(/#) : []
        for font in places(#/\.system\(\s*size\s*:|\bfixedSize\s*:|\b[a-zA-Z]*[sS]ystemFont\(\s*ofSize\s*:/#) {
            let isLetter =
                letters.count == 1
                && letters.allSatisfy { ($0..<SwiftText.endOfFunction(in: code, from: $0)).contains(font) }
            if !isLetter { report(font, "a fixed font size") }
        }
        if file == browser {
            // Another window must find the session that an earlier one has left.
            forbid(
                #/\bprefersEphemeralWebBrowserSession\s*=(?!\s*false\s*(?:$|[;}]))/#.anchorsMatchLineEndings(),
                "a sign-in window with a session of its own")
            forbid(
                #/(?i)\bimport\s+os\b|\b\w*(?:print|dump|log|logger)\s*\(|\b(?:fatalError|preconditionFailure|assertionFailure|precondition|assert)\s*\(/#,
                "a word printed where the address of a sign-in is known")
            let links = places(#/\babsoluteString\b/#)
            if links.count != 1 || !code.contains("if let url { return .returned(url.absoluteString) }") {
                report(links.first ?? code.startIndex, "a link of the window that does not go on unread")
            }
            if !code.filter({ !$0.isWhitespace }).contains("self.session=sessionwatch()returntrue") {
                report(code.startIndex, "a sign-in window that nobody watches")
            }
        } else {
            forbid(
                #/\bimport\s+AuthenticationServices\b|\bASWeb\w+/#,
                "a sign-in window outside BrowserSession.swift")
        }
        // A view also goes when the person looks at another workspace.
        for place in places(#/\.\s*onDisappear\b/#) {
            guard let open = code[place...].firstIndex(where: { "({".contains($0) }) else { continue }
            let ends = #/\b(?:cancel|cancelLogin|confirm)\b/#.wordBoundaryKind(.simple)
            if SwiftText.insides(in: code, at: open).contains(ends) {
                report(place, "a sign-in ended because its view went away")
            }
        }
        for link in places(#/\.\s*onOpenURL\b/#) {
            let expression = code[link..<SwiftText.endOfChain(in: code, from: code[link...].firstIndex(of: "o")!)]
            let handed = expression.filter { !$0.isWhitespace }
            if file != root || handed != ".onOpenURL{app.handleLink($0.absoluteString)}" {
                report(link, "a link that does not go unread to handleLink")
            }
        }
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
        // Smart Invert would show a photo as its negative.
        for image in places(#/\bImage\(\s*uiImage\s*:/#) {
            let expression = code[image..<SwiftText.endOfChain(in: code, from: image)]
            if SwiftText.occurrences(of: ".accessibilityIgnoresInvertColors()", in: expression).first?.depth != 0 {
                report(image, "a picture that Smart Invert inverts")
            }
        }
        /// Every view that `pattern` finds has this identity, and there is one.
        func demand(_ id: String, _ pattern: Regex<Substring>, _ what: String) {
            let shows = places(pattern)
            if shows.isEmpty { report(code.startIndex, what) }
            for show in shows {
                let expression = code[show..<SwiftText.endOfChain(in: code, from: show)]
                let ids = SwiftText.occurrences(of: ".id(", in: expression)
                    .filter { $0.depth == 0 }
                    .map { SwiftText.insides(in: code, at: code[$0.0...].firstIndex(of: "(")!) }
                if ids != [id] { report(show, what) }
            }
        }
        if file == login {
            // Nothing typed for one code, or as the password, stays for the next one.
            demand("model.round", #/\bCodePanel\(/#, "the panel of a code without .id(model.round)")
            // Else iOS may ask whether to save it over "Sign in as …?", and the gate does not see that.
            let empties = ".onChange(of:model.choice){guardmodel.choice!=nilelse{return}typing=nilpassword=\"\"}"
            if !code.filter({ !$0.isWhitespace }).contains(empties) {
                report(code.startIndex, "a password that stays under a sign-in in the browser")
            }
            // What is typed goes once, not under a question about leaving, and is then gone from the field.
            let guarded = #/func\s+send\([^)]*\)\s*\{\s*guard\s+complete,\s*!busy,\s*leave\.ask\s*==\s*nil\s+else/#
            for send in places(#/\bfunc\s+send\(/#) {
                let body = code[send..<SwiftText.endOfFunction(in: code, from: send)]
                if body.prefixMatch(of: guarded) == nil { report(send, "a send that asks for less than the others") }
                if !body.contains(#/\b(?:password|code)\s*=\s*""/#) {
                    report(send, "a send that leaves the secret in its field")
                }
            }
        }
        // Two taps, or one under a question about leaving, begin nothing. (A sign-in in the browser is begun,
        // continued and opened again only in the closure of a button.)
        let looks = [
            "{guard!locked,leave.ask==nilelse{return}model", "{guard!locked,leave.ask==nilelse{return}Task{awaitmodel",
        ]
        for start in places(#/\.\s*(?:begin|continueFromBrowser|openAgain)\(/#) {
            let before = String(code[..<start].suffix(400).filter { !$0.isWhitespace })
            if !looks.contains(where: before.hasSuffix) {
                report(start, "a browser sign-in begun without a look at the locks")
            }
        }
        if file == panels {
            let start = places(#/\bstruct\s+ConfirmPanel\b/#).first ?? code.startIndex
            let panel = code[start..<SwiftText.endOfFunction(in: code, from: start)].filter { !$0.isWhitespace }
            // The button may have been drawn before the question changed or was covered.
            let accepts =
                "enabled:!answering&&visible&&gate.accepts(confirmation.id,at:now)){"
                + "guardvisible,gate.accepts(confirmation.id,at:.now)else{return}answer(true)}"
            if !panel.contains(accepts) || panel.ranges(of: "answer(true)").count != 1
                || panel.ranges(of: "model.confirm(").count != 1
                || !panel.contains("model.confirm(confirmation.id,accept:accept)")
            {
                report(start, "a stranger's account accepted without the gate")
            }
            let covers = "phase==.active&&!app.browser.isUp&&app.leave.ask==nil&&app.warning==nil"
            if !panel.contains("varvisible:Bool{\(covers)}")
                || !panel.contains("ifshown.visible{gate.shown(shown.id,at:.now)}else{gate.hidden()}")
            {
                report(start, "a question that counts as seen under something else")
            }
            if panel.ranges(of: ".onEveryTouch{gate.touched(at:.now)}").count != 1 {
                report(start, "a question whose wait no touch starts again")
            }
        } else {
            forbid(#/\.\s*confirm\(/#, "a stranger's account accepted outside BrowserPanels.swift")
        }
        // It signs out whoever has the keychain's entries: never for an app with folders of its own.
        if file == core {
            if places(#/\bcleanFirstStart\(/#).count != 1
                || !code.contains(#/\bif\s+ownsKeychain\s*\{\s*rustket\.cleanFirstStart\(\)\s*\}/#)
                || !code.contains(
                    #/#if\s+DEBUG\s+return\s+LaunchOptions\.current\.root\s*==\s*nil\s+#else\s+return\s+true\s/#)
            {
                report(code.startIndex, "a first start cleaned by another rule")
            }
        } else {
            forbid(#/\bcleanFirstStart\(/#, "a first start cleaned outside CoreFactory.swift")
        }
        if file == root {
            // Without an identity of its own per workspace SwiftUI keeps a typed password when the same
            // screen goes on for another one, and "Sign in" sends it there.
            demand("account.id", #/\bWorkspaceScreens\(/#, "the screens of a workspace without .id(account.id)")
            // None of them stands beside it.
            let inside = places(#/\bstruct\s+WorkspaceScreens\b/#).first ?? code.endIndex
            for screen in places(#/\b(?:(?:Removing|Restoring|WaitingForSecrets|Login|Failed)Screen|HomeStack)\(/#)
            where screen < inside {
                report(screen, "a screen of a workspace outside WorkspaceScreens")
            }
        }
        let words =
            #/(?:\b(?:Text|Button|Label|Toggle|Link|Section|Picker|Menu)|\.(?:navigationTitle|alert|confirmationDialog|accessibilityLabel|accessibilityHint|accessibilityValue))\(/#
        for call in places(words) where SwiftText.firstArgumentHoldsLiteral(in: code, of: call) {
            report(call, "a literal shown to a person")
        }
        let unnamed =
            #/\b(?:UIAccessibilityCustomAction|NSAttributedString|NSMutableAttributedString|UIAction|UIMenu|UIAlertController|UIAlertAction)\(|\.\s*setTitle\(/#
        for call in places(unnamed)
        where SwiftText.firstArgumentHoldsLiteral(in: code, of: call) {
            report(call, "a literal shown to a person")
        }
        for value in places(
            #/\.\s*(?:text|secondaryText|title|subtitle|placeholder|accessibility(?:Label|Value|Hint))\s*=(?!=)/#)
        where SwiftText.assignedHoldsLiteral(in: code, at: value) {
            report(value, "a literal shown to a person")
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

    /// The bracket of the arguments of the call at `start`, which may have others before its last name.
    static func lastOpenBracket(in code: String, of start: String.Index) -> String.Index {
        let call = code[start...].prefixMatch(of: #/\w+(?:\([^)]*\))?(?:\s*\.\s*\w+)?\(/#)
        return code.index(before: call?.range.upperBound ?? code.index(after: start))
    }

    /// Behind the body of the function at `start`.
    static func endOfFunction(in code: String, from start: String.Index) -> String.Index {
        code[start...].firstIndex(of: "{").map { afterBracket(in: code, at: $0) } ?? code.endIndex
    }

    /// What stands between the bracket at `open` and its partner, without white space.
    static func insides(in code: String, at open: String.Index) -> String {
        code[code.index(after: open)..<code.index(before: afterBracket(in: code, at: open))]
            .filter { !$0.isWhitespace }
    }

    /// What stands behind the bracket or the colon after the name at `start`, up to the next comma or the end of
    /// the call, without white space. For a property that is declared, up to the end of the declaration.
    static func argument(in code: String, of start: String.Index) -> String {
        guard let begin = code[start...].firstIndex(where: { "(:".contains($0) }) else { return "" }
        let isDeclared = code[begin] == ":" && code[..<start].contains(#/\b(?:let|var)\s+$/#)
        var (depth, found) = (0, "")
        for character in code[code.index(after: begin)...] {
            if "([{".contains(character) { depth += 1 }
            if ")]}".contains(character) { depth -= 1 }
            if depth < 0 || depth == 0 && (character == "," || isDeclared && character.isNewline) { break }
            if !character.isWhitespace { found.append(character) }
        }
        return found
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

    /// A literal in what is assigned at `start`, not within brackets in there. A line that ends with an operator,
    /// or the next one that begins with one, goes on.
    static func assignedHoldsLiteral(in code: String, at start: String.Index) -> Bool {
        guard let equals = code[start...].firstIndex(of: "=") else { return false }
        var (depth, last) = (0, Character("="))
        for index in code[equals...].indices.dropFirst() {
            let character = code[index]
            if "([{".contains(character) { depth += 1 }
            if ")]}".contains(character) { depth -= 1 }
            if depth < 0 || depth == 0 && character == ";" { return false }
            if depth == 0, character == "\"" { return true }
            if depth == 0, character.isNewline, !"=?:+".contains(last) {
                guard let next = code[index...].first(where: { !$0.isWhitespace }), "?:+".contains(next) else {
                    return false
                }
            }
            if !character.isWhitespace { last = character }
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
    static func afterBracket(in code: String, at open: String.Index) -> String.Index {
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

    /// The Swift files of a folder below `mobile/ios`, without the generated texts. In Xcode on a simulator the
    /// checkout may be out of reach.
    private func sources(_ folder: String) throws -> [Source] {
        let ios = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let files: [String]
        do {
            files = try FileManager.default.subpathsOfDirectory(atPath: ios.appendingPathComponent(folder).path)
        } catch {
            #if SWIFT_PACKAGE
                throw error
            #else
                throw XCTSkip("the sources of the app cannot be read here")
            #endif
        }
        return try files.filter { $0.hasSuffix(".swift") && !$0.hasSuffix("/L10n.swift") }.sorted().map {
            let file = "\(folder)/\($0)"
            return Source(file: file, text: try String(contentsOf: ios.appendingPathComponent(file), encoding: .utf8))
        }
    }

    /// The package's tests run on Linux too.
    func testEveryTestCanStartOnLinux() throws {
        let sources = try sources("RustketKitTests")
        XCTAssertTrue(sources.contains { $0.text.contains("@MainActor\nfinal class ") })
        let breaches = sources.flatMap { ViewSourceRules.stuckTests(file: $0.file, source: $0.text) }
        XCTAssertEqual(breaches, [], "\n" + breaches.joined(separator: "\n"))

        func stuck(_ source: String) -> [String] { ViewSourceRules.stuckTests(file: "A.swift", source: source) }
        let breach = "a test on the main actor that is not async"
        XCTAssertEqual(
            stuck("@MainActor\nfinal class A: XCTestCase {\n    func testA() {}\n    func testB() throws {}\n}"),
            ["A.swift:3: \(breach)", "A.swift:4: \(breach)"])
        XCTAssertEqual(
            stuck("final class A: XCTestCase {\n    @MainActor\n    func testA() {}\n}"), ["A.swift:3: \(breach)"])
        let good = "@MainActor class A: XCTestCase { func testA() async throws {} }"
        XCTAssertEqual(stuck("\(good)\nclass B: XCTestCase { func testB() {} }"), [])
    }

    func testTheViewsKeepTheRules() throws {
        let sources = try sources("Rustket") + sources("RustketKit")
        for file in ["Rustket/App/BrowserSession.swift", "RustketKit/App/AppModel.swift"] {
            XCTAssertTrue(sources.contains { $0.file == file }, "\(file) is not looked at")
        }
        let breaches = sources.flatMap { ViewSourceRules.breaches(file: $0.file, source: $0.text) }
        XCTAssertEqual(breaches, [], "\n" + breaches.joined(separator: "\n"))
    }

    /// Its time would run out unseen. The windows of the tests have another root.
    func testAShortMessageWaitsUnderWhatLiesOverTheApp() throws {
        let root = try XCTUnwrap(sources("Rustket").first { $0.file == "Rustket/App/RootView.swift" })
        let code = root.text.filter { !$0.isWhitespace }
        XCTAssertEqual(code.ranges(of: "MessageBar(").count, 1)
        XCTAssertTrue(
            code.contains(".modifier(MessageBar(messages:app.messages,covered:app.browser.isUp||app.isRoomCovered))"))
        XCTAssertTrue(code.contains(".environment(\\.showsMessage){[weakapp]inapp?.show($0)}"))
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

    func testOnlyOneFileKnowsTheSystemsNotifications() {
        let (center, delegate) = ("Rustket/App/PushCenter.swift", "Rustket/App/AppDelegate.swift")
        for source in ["import UserNotifications", "UNUserNotificationCenter.current()", "a as UNNotification"] {
            for file in ["Rustket/A.swift", delegate, "RustketKit/App/AppModel.swift"] {
                XCTAssertEqual(
                    lines(source, file: file), ["\(file):1: the system's notifications outside PushCenter.swift"],
                    source)
            }
            XCTAssertEqual(lines(source, file: center), [], source)
        }
        for source in [
            "UIApplication.shared.registerForRemoteNotifications()",
            "UIApplication.shared.unregisterForRemoteNotifications()",
            "func application(_ a: A, didRegisterForRemoteNotificationsWithDeviceToken b: Data) {}",
            "func application(_ a: A, didFailToRegisterForRemoteNotificationsWithError b: any Error) {}",
        ] {
            XCTAssertEqual(
                lines(source), ["Rustket/A.swift:1: a registration for notifications outside PushCenter.swift"], source)
            XCTAssertEqual(lines(source, file: center) + lines(source, file: delegate), [], source)
        }
        XCTAssertEqual(lines("push.register()\nlet a = UNKNOWN\nPushCenter.shared.unregister()"), [])
    }

    func testOnlyOneFileTellsWhatWasSeen() {
        for call in [
            "reading.laidOut(layout)", "model.reading\n    .listChanged(place)", "a.listGone()", "let n = a.moves()",
            "reading?.moved(3)", "reading?.menu(isOpen: false)", "ListOnScreen(isInKeyWindow: true)",
            "RoomLayout(number: 1)",
        ] {
            XCTAssertEqual(lines(call).count, 1, call)
            XCTAssertEqual(lines(call, file: "Rustket/Timeline/TimelineWitness.swift"), [], call)
        }
        XCTAssertEqual(lines("reading.goToNewest()\nreading.markRead()\ncontroller.witness.goes()"), [])
    }

    func testOnlyOneFileHasAFieldOfUIKit() {
        for source in ["let field = UITextView()", "a.field.becomeFirstResponder()", "class A: UITextField {}"] {
            XCTAssertEqual(lines(source).count, 1, source)
            XCTAssertEqual(lines(source, file: "Rustket/Composer/MessageField.swift"), [], source)
        }
        let page = "Rustket/Timeline/TextPage.swift"
        let text = "final class A: UITextView { init() { isEditable = false } }"
        XCTAssertEqual(lines(text, file: page), [])
        XCTAssertEqual(lines(text).count, 1)
        for source in ["let a = UITextView()", "\(text)\na.isEditable = true", "\(text)\nUITextField()"] {
            XCTAssertEqual(lines(source, file: page).count, 1, source)
        }
        XCTAssertEqual(lines("\(text)\na.becomeFirstResponder()", file: page).count, 1)
        let report = "Rustket/People/ReportField.swift"
        XCTAssertEqual(lines("final class A: UITextView {}", file: report), [])
        for source in ["let field = UITextField()", "a.field.becomeFirstResponder()"] {
            XCTAssertEqual(lines(source, file: report).count, 1, source)
        }
        let old = "field.layoutManager.glyphRange(for: a)"
        XCTAssertEqual(lines(old, file: "Rustket/Composer/MessageField.swift").count, 1)
        XCTAssertEqual(lines("field.resignFirstResponder()\nfield.textLayoutManager?.usageBounds"), [])
    }

    func testNoTextIsHeldToOneLine() {
        XCTAssertEqual(lines("Text(a)\n    .lineLimit(1)"), ["Rustket/A.swift:2: a limit of one line"])
        XCTAssertEqual(lines("Text(a).lineLimit(1, reservesSpace: true)").count, 1)
        XCTAssertEqual(lines("Text(a).lineLimit(...1)").count, 1)
        for limit in [
            ".lineLimit(isLarge ? 3 : 1)", ".lineLimit(0...1)", ".lineLimit(\n        isLarge ? 1 : nil)",
            "RoomName(name: a, lines: 1)", "RoomName(lines: isLarge ? 3 : 1, font: b)", "func name(lines: Int = 1)",
            "var lines: Int? = 1", "private var lines: Int {\n    isLarge ? 3 : 1\n}", ".lineLimit(..<2)",
        ] {
            XCTAssertEqual(lines(limit), ["Rustket/A.swift:1: a limit of one line"], limit)
        }
        XCTAssertEqual(lines("Text(a).lineLimit(nil).lineLimit(10).lineLimit(1...5).lineLimit(1...)"), [])
        XCTAssertEqual(lines("var lines: Int? = 2\nvar others = 1"), [])
        XCTAssertEqual(
            lines("let lines: Int?\nRoomName(lines: isLarge ? 3 : 2, side: 1).lineLimit(lines).padding(1)"), [])
    }

    func testNoLabelOfUIKitIsHeldToOneLineOrOneSize() {
        XCTAssertEqual(lines("let a = UILabel()\na.numberOfLines = 1"), ["Rustket/A.swift:2: a limit of one line"])
        XCTAssertEqual(lines("a.numberOfLines=1").count, 1)
        XCTAssertEqual(lines("a.maximumNumberOfLines = 1"), ["Rustket/A.swift:1: a limit of one line"])
        XCTAssertEqual(lines("a.maximumNumberOfLines = 0\na.adjustsFontSizeToFitWidth = false"), [])
        XCTAssertEqual(lines("a.adjustsFontSizeToFitWidth = true"), ["Rustket/A.swift:1: a text that shrinks"])
        XCTAssertEqual(
            lines("a.font = UIFont(descriptor: b, size: 17)"), ["Rustket/A.swift:1: a fixed font size"])
        XCTAssertEqual(lines("a.numberOfLines = 0\na.numberOfLines = 10\nif a.numberOfLines == 1 {}"), [])
        XCTAssertEqual(
            lines("a.font = UIFont(name: name, size: 17)"), ["Rustket/A.swift:1: a fixed font size"])
        XCTAssertEqual(lines("a.font = UIFont(\n    name: name, size: 17)").count, 1)
        XCTAssertEqual(lines("a.font = .preferredFont(forTextStyle: .body)"), [])
    }

    func testNoLiteralIsShownByUIKit() {
        for source in [
            "a.text = \"Hello\"", "a.text = isLate ? \"Hello\" : nil", "a.text =\n    \"Hello\"",
            "a.text = name\n    + \"!\"", "a?.text = \"\\(count) new\"", "a.accessibilityLabel = \"Hello\"",
            "UIAccessibilityCustomAction(name: \"Open\") { _ in true }",
            "UIAccessibilityCustomAction(\n    name: \"Open\", actionHandler: open)",
            "a.setTitle(\"Open\", for: .normal)", "a.secondaryText = \"Hello\"",
            "a.attributedText = NSAttributedString(string: \"Hello\")", "UIAction(title: \"Open\") { _ in open() }",
            "UIMenu(\n    title: \"Open\", children: b)",
            "UIAlertController(title: \"Hello\", message: b, preferredStyle: .alert)",
        ] {
            XCTAssertEqual(lines(source), ["Rustket/A.swift:1: a literal shown to a person"], source)
        }
        for source in [
            "a.text = texts.resolve(L10n.app_close)\nlet id = \"a\"", "a.text = names[\"a\"]", "a.text == \"Hello\"",
            "UIAccessibilityCustomAction(name: texts.resolve(sentence)) { _ in log(\"open\") }",
            "a.accessibilityIdentifier = \"timeline\"", "a.setTitle(texts.resolve(b), for: .normal)",
            "UIAction(title: texts.resolve(b), identifier: c) { _ in log(\"open\") }",
            "NSAttributedString(string: sentence, attributes: [.link: \"a\"])", "a.secondaryText = b",
            "if b { a.text = nil }; let c = \"a\"",
        ] {
            XCTAssertEqual(lines(source), [], source)
        }
    }

    func testALinkLeadsOutOneWayOnly() {
        for source in ["UIApplication.shared.open(url)", "UIApplication\n    .shared.open(url, options: [:])"] {
            XCTAssertEqual(lines(source), ["Rustket/A.swift:1: a link that leads out beside openURL"], source)
        }
        XCTAssertEqual(lines("openURL(url) { _ in }\nUIApplication.shared.connectedScenes"), [])
    }

    func testGreyWordsHaveTheAppsGrey() {
        let breach = "a grey that is not SecondaryText"
        for grey in [
            ".secondary", "Color.secondary", ".gray", "Color(.systemGray)", "Color(.systemGray2)", ".tertiary",
            "Color(.secondaryLabel)", "Color(UIColor.tertiaryLabel)", "Color(.placeholderText)", "UIColor.darkGray",
        ] {
            XCTAssertEqual(lines("Text(a).foregroundStyle(\(grey))"), ["Rustket/A.swift:1: \(breach)"], grey)
        }
        XCTAssertEqual(lines("Text(a).foregroundStyle(Color(.secondaryText))"), [])
        XCTAssertEqual(lines("a.background(Color(.secondarySystemBackground))"), [])
        // The words of a disabled button, there alone and once.
        let parts = "Rustket/Screens/Parts.swift"
        let button = ".foregroundStyle(usable ? Color(.onAccent) : Color.secondary)"
        XCTAssertEqual(lines(button, file: parts), [])
        XCTAssertEqual(lines(button), ["Rustket/A.swift:1: \(breach)"])
        XCTAssertEqual(lines("\(button)\n\(button)", file: parts).count, 2)
        XCTAssertEqual(lines(".foregroundStyle(.secondary)", file: parts), ["\(parts):1: \(breach)"])
    }

    func testOnlyTheKnownTextsAreHeldToASize() {
        let breach = "a text that does not grow to every size"
        let list = "Rustket/Screens/RoomListScreen.swift"
        let title = ".dynamicTypeSize(...DynamicTypeSize.xxLarge)"
        let button = ".dynamicTypeSize(...DynamicTypeSize.accessibility1)"
        XCTAssertEqual(lines("\(title)\n\(button)", file: list), [])
        // One of them alone is a change of the file that the table does not know.
        XCTAssertEqual(lines(title, file: list), ["\(list):1: \(breach)"])
        XCTAssertEqual(lines(title), ["Rustket/A.swift:1: \(breach)"])
        XCTAssertEqual(lines(".dynamicTypeSize(.large)", file: list), ["\(list):1: \(breach)"])
        XCTAssertEqual(lines("\(title)\n\(title)", file: list).count, 2)
        XCTAssertEqual(lines("\(title)\n\(button)\n\(button)", file: list).count, 3)
        XCTAssertEqual(lines("a.environment(\\.dynamicTypeSize, .large)"), ["Rustket/A.swift:1: \(breach)"])
        XCTAssertEqual(lines("@Environment(\\.dynamicTypeSize) private var textSize"), [])
    }

    func testACodeIsTypedInTheServersDigits() {
        for pad in [".numberPad", "UIKeyboardType.decimalPad", ".numbersAndPunctuation"] {
            let source = "a.keyboardType(b ? \(pad) : .asciiCapable)"
            XCTAssertEqual(lines(source), ["Rustket/A.swift:1: a keyboard with other digits"], pad)
        }
        XCTAssertEqual(lines("a.keyboardType(.asciiCapableNumberPad)"), [])
        let stack = "NavigationStack(\n    path: $path) { a }"
        XCTAssertEqual(lines(stack), ["Rustket/A.swift:1: a stack that is not asked again for a refused page"])
        XCTAssertEqual(lines(stack, file: ViewSourceRules.pageStack), [])
        XCTAssertEqual(lines("NavigationStack { a }"), [])
        let way = "let a = app.isOnTheWay && b"
        XCTAssertEqual(lines(way), ["Rustket/A.swift:1: a view beside the thin line that reads the way"])
        XCTAssertEqual(lines(way, file: ViewSourceRules.wayLine), [])
    }

    func testNoFontHasAFixedSize() {
        for font in [".system(size: 17)", ".custom(a, fixedSize: 17)", "Font(UIFont.boldSystemFont(ofSize: 17))"] {
            XCTAssertEqual(lines("Text(a).font(\(font))"), ["Rustket/A.swift:1: a fixed font size"], font)
        }
        XCTAssertEqual(lines("Text(a).font(.system(.body, design: .monospaced))"), [])
    }

    func testSmartInvertLeavesPicturesAlone() {
        let breach = ["Rustket/A.swift:1: a picture that Smart Invert inverts"]
        let good = "Image(uiImage: image)\n    .resizable()\n    .accessibilityIgnoresInvertColors()"
        XCTAssertEqual(lines(good), [])
        XCTAssertEqual(lines("Image(uiImage: image).resizable()"), breach)
        XCTAssertEqual(lines("Image(uiImage: a).overlay { b.accessibilityIgnoresInvertColors() }"), breach)
        // Signs and letters are inverted as all words are.
        XCTAssertEqual(lines("Image(systemName: name)"), [])
    }

    func testOnlyTheLetterOfAnAvatarDoesNotGrow() {
        let avatar = "Rustket/Screens/Avatar.swift"
        let letter = "func letterFont(_ side: CGFloat) -> Font {\n    .system(size: side / 2)\n}"
        XCTAssertEqual(lines(letter, file: avatar), [])
        XCTAssertEqual(lines(letter), ["Rustket/A.swift:2: a fixed font size"])
        XCTAssertEqual(
            lines("\(letter)\nText(a).font(.system(size: 9))", file: avatar), ["\(avatar):4: a fixed font size"])
        XCTAssertEqual(lines("Text(a).font(.system(size: 9))", file: avatar), ["\(avatar):1: a fixed font size"])
        // Two of the name would be two exceptions.
        XCTAssertEqual(lines("\(letter)\n\(letter)", file: avatar).count, 2)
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

    private let kit = "RustketKit/App/AppModel.swift"

    /// What the window's file must hold.
    private let window = """

        self.session = session
        watch()
        return true
        if let url { return .returned(url.absoluteString) }
        """

    func testOnlyOneFileKnowsTheSignInWindow() {
        let browser = "Rustket/App/BrowserSession.swift"
        let other = "a sign-in window outside BrowserSession.swift"
        for source in ["import AuthenticationServices", "let a: ASWebAuthenticationSession?"] {
            XCTAssertEqual(lines(source), ["Rustket/A.swift:1: \(other)"], source)
            XCTAssertEqual(lines(source + window, file: browser), [], source)
        }
        let own = "a sign-in window with a session of its own"
        for value in ["true", "\n  true", "!shared", "false || own"] {
            let source = "a.prefersEphemeralWebBrowserSession = \(value)"
            XCTAssertEqual(lines(source + window, file: browser), ["\(browser):1: \(own)"], value)
        }
        XCTAssertEqual(lines("a.prefersEphemeralWebBrowserSession = false\na.start()" + window, file: browser), [])
        for (part, other, breach) in [
            ("url.absoluteString", "url.path", "1: a link of the window that does not go on unread"),
            ("{ return", "{ keep(url.absoluteString); return", "5: a link of the window that does not go on unread"),
            ("watch()", "", "1: a sign-in window that nobody watches"),
        ] {
            XCTAssertEqual(lines(window.replacing(part, with: other), file: browser), ["\(browser):\(breach)"], part)
        }
    }

    func testNoAddressIsPrinted() {
        let browser = "Rustket/App/BrowserSession.swift"
        for call in [
            "print(end)", "debugPrint(a)", "dump(a)", "NSLog(a)", "os_log(a)", "log(a)", "Logger(a)", "import os",
            "logger.log(a)", "fatalError(a)", "preconditionFailure()", "precondition(a)", "assert(a)",
        ] {
            XCTAssertEqual(
                lines(call + window, file: browser),
                ["\(browser):1: a word printed where the address of a sign-in is known"], call)
        }
        XCTAssertEqual(lines("session.start()\nlet dialog = shown(a)" + window, file: browser), [])
        for call in ["print(a)", "debugPrint(a)", "dump(a)", "NSLog(a)", "os_log(a)"] {
            XCTAssertEqual(lines(call), ["Rustket/A.swift:1: something printed"], call)
            XCTAssertEqual(lines(call, file: kit), ["\(kit):1: something printed"], call)
        }
        for call in [
            "log(\"opened: \\(address)\")", "log(b.absoluteString)", "logger.info(\"\\(url)\")",
            "logger.error(a, b: request.url)", "Logger(subsystem: a).log(level: b, \"\\(link)\")",
        ] {
            XCTAssertEqual(lines(call), ["Rustket/A.swift:1: an address in the log"], call)
            XCTAssertEqual(lines(call, file: kit), ["\(kit):1: an address in the log"], call)
        }
        XCTAssertEqual(
            lines("log(\"no link: \\(type(of: error))\")\nlogger.log(level: a, \"\\(message)\")\nshow(address)"), [])
    }

    func testABrowserSignInLooksAtTheLocksFirst() {
        let breach = "a browser sign-in begun without a look at the locks"
        let look = "guard !locked, leave.ask == nil else { return }"
        for start in [
            "Task { await model.begin(service) }", "Task { await model.continueFromBrowser() }", "model.openAgain()",
        ] {
            XCTAssertEqual(lines("Button(a) {\n    \(look)\n    \(start)\n}"), [], start)
            for other in [
                "", "guard !locked else { return }", "guard leave.ask == nil else { return }", "\(look)\nwait()",
            ] {
                let line = 3 + other.filter(\.isNewline).count
                XCTAssertEqual(
                    lines("Button(a) {\n\(other)\n\(start)\n}"), ["Rustket/A.swift:\(line): \(breach)"], other)
            }
        }
    }

    func testAStrangersAccountIsAcceptedOnlyThroughTheGate() {
        let panels = "Rustket/Screens/BrowserPanels.swift"
        let panel = """
            struct ConfirmPanel: View {
                var visible: Bool {
                    phase == .active && !app.browser.isUp && app.leave.ask == nil && app.warning == nil
                }
                var body: some View {
                    VStack {
                        SubmitButton(enabled: !answering && visible && gate.accepts(confirmation.id, at: now)) {
                            guard visible, gate.accepts(confirmation.id, at: .now) else { return }
                            answer(true)
                        }
                        SecondaryButton(enabled: !answering) { answer(false) }
                    }
                    .onEveryTouch { gate.touched(at: .now) }
                    .onChange(of: shown) {
                        if shown.visible { gate.shown(shown.id, at: .now) } else { gate.hidden() }
                    }
                }
                func answer(_ accept: Bool) { Task { await model.confirm(confirmation.id, accept: accept) } }
            }
            """
        XCTAssertEqual(lines(panel, file: panels), [])
        let gate = "a stranger's account accepted without the gate"
        let seen = "a question that counts as seen under something else"
        let touch = "a question whose wait no touch starts again"
        for (part, other, breach) in [
            ("guard visible, gate.accepts(confirmation.id, at: .now) else { return }", "", gate),
            ("guard visible, gate", "guard gate", gate),
            ("at: .now) else", "at: now) else", gate),
            (" && gate.accepts(confirmation.id, at: now)", "", gate),
            ("answer(false)", "answer(true)", gate), ("accept: accept", "accept: true", gate),
            ("phase == .active && ", "", seen), ("!app.browser.isUp && ", "", seen),
            ("app.leave.ask == nil && ", "", seen), (" && app.warning == nil", "", seen),
            ("else { gate.hidden() }", "", seen),
            (".onEveryTouch { gate.touched(at: .now) }", "", touch), ("gate.touched(at: .now)", "", touch),
        ] {
            let changed = panel.replacing(part, with: other)
            XCTAssertNotEqual(changed, panel, part)
            XCTAssertEqual(lines(changed, file: panels), ["\(panels):1: \(breach)"], "\(part) -> \(other)")
        }
        XCTAssertEqual(lines("", file: panels).count, 3)
        XCTAssertEqual(
            lines("model.confirm(id, accept: true)"),
            ["Rustket/A.swift:1: a stranger's account accepted outside BrowserPanels.swift"])
    }

    func testNoLinkIsReadInTheViews() {
        let read = "a link read outside the core"
        let (browser, driver) = ("Rustket/App/BrowserSession.swift", "RustketKit/App/BrowserDriver.swift")
        for source in [
            "URLComponents(string: a)", "url.host", "url.host()", "url?.scheme == a", "url\n.query", "a.fragment",
        ] {
            for (file, rest) in [("Rustket/A.swift", ""), (kit, ""), (driver, ""), (browser, window)] {
                XCTAssertEqual(
                    lines(source + rest, file: file).map { $0.suffix(read.count) }, [read[...]], "\(file) \(source)")
            }
        }
        // The two addresses of the core that are looked at.
        let opens = "guard a, [b, c].contains(url.scheme?.lowercased()) else { return false }"
        XCTAssertEqual(lines(opens + window, file: browser), [])
        XCTAssertEqual(lines(opens), ["Rustket/A.swift:1: \(read)"])
        let hands = "open(page.address, scheme: page.scheme, a)"
        XCTAssertEqual(lines(hands, file: driver), [])
        XCTAssertEqual(lines(hands, file: kit), ["\(kit):1: \(read)"])
        XCTAssertEqual(lines("open(a, scheme: b)\ncallback(.customScheme(c))\nfolder.path"), [])
        let root = "Rustket/App/RootView.swift"
        let unread = "a link that does not go unread to handleLink"
        let screens = "WorkspaceScreens().id(account.id)\nstruct WorkspaceScreens {}"
        let right = "a.onOpenURL { app.handleLink($0.absoluteString) }"
        XCTAssertEqual(lines("\(right)\n\(screens)", file: root), [])
        XCTAssertEqual(lines(right), ["Rustket/A.swift:1: \(unread)"])
        for wrong in [
            "a.onOpenURL { keep($0.absoluteString) }", "a.onOpenURL { if b { app.handleLink($0.absoluteString) } }",
            "a.onOpenURL(perform: open)",
        ] {
            XCTAssertEqual(lines("\(wrong)\n\(screens)", file: root), ["\(root):1: \(unread)"], wrong)
        }
    }

    func testOneFileWritesThePasteboardAndNoneReadsIt() {
        let clipboard = "Rustket/App/Clipboard.swift"
        let writes = [
            "UIPasteboard.general.string = a", "UIPasteboard.general.setItems([[b: a]], options: [.localOnly: true])",
        ]
        XCTAssertEqual(lines(writes.joined(separator: "\n"), file: clipboard), [])
        for source in writes {
            for file in ["Rustket/A.swift", "Rustket/Timeline/TextPage.swift", kit] {
                XCTAssertEqual(lines(source, file: file), ["\(file):1: the pasteboard"], source)
            }
        }
        let numbers = "let a = (UIPasteboard.general.numberOfItems, UIPasteboard.general.changeCount)"
        XCTAssertEqual(lines(numbers, file: clipboard), [])
        XCTAssertEqual(lines(numbers, file: "Rustket/A.swift").count, 2)
        let options = "let a: [UIPasteboard.OptionsKey: Any] = [:]"
        XCTAssertEqual(lines(options, file: clipboard), [])
        XCTAssertEqual(lines(options, file: "Rustket/A.swift").count, 1)
        for source in [
            "let a = UIPasteboard.general.string", "let a = UIPasteboard.general",
            "if UIPasteboard.general.hasStrings {}",
            "UIPasteboard.general.string == a", "UIPasteboard.general.items", "UIPasteboard(name: a, create: true)",
            "UIPasteboard.general.addItems(a)",
        ] {
            XCTAssertEqual(lines(source, file: clipboard), ["\(clipboard):1: the pasteboard"], source)
        }
        XCTAssertEqual(lines("\(writes[0])\nb = UIPasteboard.general.string", file: clipboard).count, 1)
    }

    func testNothingGoesToThePasteboardOrOverPlainHTTP() {
        for (source, breach) in [
            ("UIPasteboard.general.string = a", "the pasteboard"),
            ("rustket.setAllowCleartext(true)", "cleartext allowed"),
        ] {
            for file in ["Rustket/A.swift", kit] {
                XCTAssertEqual(lines(source, file: file), ["\(file):1: \(breach)"])
            }
        }
    }

    func testNoViewEndsASignInWhenItGoes() {
        let breach = "Rustket/A.swift:1: a sign-in ended because its view went away"
        for source in [
            "a.onDisappear { model.cancel() }", "a.onDisappear {\n gate.hidden()\n calls.cancelLogin()\n}",
            "a.onDisappear(perform: model.cancel)",
        ] {
            XCTAssertEqual(lines(source), [breach], source)
        }
        XCTAssertEqual(lines("a.onDisappear { gate.hidden() }\nb { model.cancel() }"), [])
    }

    func testTheScreensOfAWorkspaceHaveItsIdentity() {
        let root = "Rustket/App/RootView.swift"
        let missing = "the screens of a workspace without .id(account.id)"
        let screens = "struct WorkspaceScreens: View { let a = LoginScreen(title: title) }"
        let show = "WorkspaceScreens(screen: screen, account: account)"
        XCTAssertEqual(lines("\(show)\n    // Why.\n    .id(account.id)\n\(screens)", file: root), [])
        let breaches = [
            show, "\(show).id(screen)", "\(show).id(0)", "\(show).overlay { a.id(account.id) }",
            "\(show) // .id(account.id)", "\(show).id(account.id).id(a)",
        ]
        for breach in breaches {
            XCTAssertEqual(lines("\(breach)\n\(screens)", file: root), ["\(root):1: \(missing)"], breach)
        }
        XCTAssertEqual(lines(screens, file: root), ["\(root):1: \(missing)"])
        XCTAssertEqual(
            lines("\(show).id(account.id)\nLoginScreen(title: title)\n\(screens)", file: root),
            ["\(root):2: a screen of a workspace outside WorkspaceScreens"])
        XCTAssertEqual(
            lines("HomeStack(app: app)\n\(show).id(account.id)\n\(screens)", file: root),
            ["\(root):1: a screen of a workspace outside WorkspaceScreens"])
        XCTAssertEqual(lines(show), [])
    }

    /// The form lets go of a half-typed password when a sign-in in the browser begins.
    private let form = """
        a.onChange(of: model.choice) {
            guard model.choice != nil else { return }
            typing = nil
            password = ""
        }
        """

    func testAPasswordDoesNotStayUnderTheBrowser() {
        let login = "Rustket/Screens/LoginScreen.swift"
        let panel = "CodePanel(prompt: prompt).id(model.round)"
        XCTAssertEqual(lines("\(panel)\n\(form)", file: login), [])
        for wrong in ["", form.replacing("password = \"\"", with: ""), form.replacing("!=", with: "==")] {
            XCTAssertEqual(
                lines("\(panel)\n\(wrong)", file: login),
                ["\(login):1: a password that stays under a sign-in in the browser"])
        }
    }

    func testThePanelOfACodeHasItsRoundsIdentity() {
        let login = "Rustket/Screens/LoginScreen.swift"
        let missing = "the panel of a code without .id(model.round)"
        let panel = "struct CodePanel: View {}"
        let show = "CodePanel(prompt: prompt, model: model)"
        XCTAssertEqual(lines("\(show)\n    // Why.\n    .id(model.round)\n\(panel)\n\(form)", file: login), [])
        for breach in [show, "\(show).id(prompt.method)", "\(show) // .id(model.round)", "a {}\n.id(model.round)"] {
            XCTAssertEqual(lines("\(breach)\n\(panel)\n\(form)", file: login), ["\(login):1: \(missing)"], breach)
        }
        XCTAssertEqual(lines(show), [])
    }

    func testWhatIsTypedIsSentOnce() {
        let login = "Rustket/Screens/LoginScreen.swift"
        let panel = "CodePanel(prompt: prompt).id(model.round)"
        let send = """
            private func send(byReturnKey: Bool) {
                guard complete, !busy, leave.ask == nil else { return }
                let secret = password
                password = ""
            }
            """
        XCTAssertEqual(lines("\(panel)\n\(send)\n\(form)", file: login), [])
        for part in ["complete, ", "!busy, ", ", leave.ask == nil"] {
            XCTAssertEqual(
                lines("\(panel)\n\(send.replacing(part, with: ""))\n\(form)", file: login),
                ["\(login):2: a send that asks for less than the others"], part)
        }
        XCTAssertEqual(
            lines("\(panel)\n\(send.replacing("password = \"\"", with: ""))\npassword = \"\"\n\(form)", file: login),
            ["\(login):2: a send that leaves the secret in its field"])
        XCTAssertEqual(lines("func send() {}"), [])
    }

    func testOnlyTheRealAppCleansItsFirstStart() {
        let core = "Rustket/App/CoreFactory.swift"
        let breach = "\(core):1: a first start cleaned by another rule"
        let make = """
            { rustket in
                if ownsKeychain { rustket.cleanFirstStart() }
            }
            var ownsKeychain: Bool {
                #if DEBUG
                    return LaunchOptions.current.root == nil
                #else
                    return true
                #endif
            }
            """
        XCTAssertEqual(lines(make, file: core), [])
        for (part, other) in [
            ("if ownsKeychain { rustket.cleanFirstStart() }", ""),
            ("if ownsKeychain { rustket.cleanFirstStart() }", "rustket.cleanFirstStart()"),
            ("if ownsKeychain", "if !ownsKeychain"), ("== nil", "!= nil"), ("return true", "return false"),
            ("rustket in", "rustket in rustket.cleanFirstStart()"),
        ] {
            XCTAssertEqual(lines(make.replacing(part, with: other), file: core), [breach], other)
        }
        XCTAssertEqual(
            lines("rustket.cleanFirstStart()"), ["Rustket/A.swift:1: a first start cleaned outside CoreFactory.swift"])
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

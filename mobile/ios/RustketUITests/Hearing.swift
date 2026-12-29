import XCTest

// XCTest has these calls since Xcode 27; GitHub builds with an older one.
#if compiler(>=6.4)
    /// VoiceOver, moved by fingers on the screen, as somebody does who cannot see it. Since iOS 27. It does no action
    /// here: after two taps of XCTest, beside each other or with a time between, VoiceOver still stands on it.
    @available(iOS 27, *)
    extension Walk {
        /// It is off again afterwards, whatever happened: other tests share the simulator.
        func byEar<T>(_ steps: () async throws -> T) async throws -> T {
            let voice = XCUIDevice.shared.voiceOverService
            try voice.enable()
            do {
                let result = try await steps()
                try voice.disable()
                return result
            } catch {
                try? voice.disable()
                throw error
            }
        }

        /// What it says of the element or the action where it is; nil: nothing.
        private var said: String? { try? XCUIDevice.shared.voiceOverService.currentSpeech().utterance }

        /// A finger on the row brings it there.
        func hear(_ id: String) async throws {
            let row = element("row.\(id)")
            let beginning = String(row.label.prefix { $0 != "," })
            row.tap()
            try await need("VoiceOver does not go to \(id)") { said?.hasPrefix(beginning) == true }
        }

        /// The next action of the element, by a flick down.
        func nextAction() async throws -> String {
            let last = said
            app.windows.firstMatch.swipeDown(velocity: 3000)
            try await need("VoiceOver finds no other action") { said != nil && said != last }
            return said ?? ""
        }
    }
#endif

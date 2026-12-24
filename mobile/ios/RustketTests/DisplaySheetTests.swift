import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// "Room list display" over the real core's preferences.
@MainActor
final class DisplaySheetTests: XCTestCase {
    private var window: UIWindow?

    override func tearDown() async throws {
        window?.rootViewController = nil
        window?.isHidden = true
        window = nil
    }

    private func find<Found: UIView>(_ type: Found.Type, in view: UIView) -> Found? {
        view as? Found ?? view.subviews.lazy.compactMap { self.find(type, in: $0) }.first
    }

    func testEachChoiceHasARowAndHolds() async throws {
        let rustket = try Rustket.withMemorySecrets(dirs: try makeTestDirs(self))
        _ = try await rustket.start()
        let tracker = CallTracker()
        let prefs = RoomPrefsModel(calls: FacadeCore(rustket), tracker: tracker)
        prefs.read()
        try await waitUntil("the choices are read") { prefs.prefs != nil }

        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        let window = UIWindow(windowScene: try XCTUnwrap(scene))
        self.window = window
        window.rootViewController = UIHostingController(rootView: DisplaySheet(prefs: prefs))
        window.isHidden = false
        try await waitUntil("the form") { self.find(UICollectionView.self, in: window)?.numberOfSections == 3 }
        let form = try XCTUnwrap(find(UICollectionView.self, in: window))
        XCTAssertEqual(
            (0..<3).map(form.numberOfItems), [2, PrefsRules.sorts.count, PrefsRules.names.count])

        // Each press changes its own choice and no other one.
        var wanted = try XCTUnwrap(prefs.prefs)
        func press(_ item: Int, _ section: Int, _ change: (inout RoomListPrefs) -> Void) async throws {
            let path = IndexPath(item: item, section: section)
            form.scrollToItem(at: path, at: .centeredVertically, animated: false)
            form.layoutIfNeeded()
            change(&wanted)
            if section == 0 {
                let row = try XCTUnwrap(form.cellForItem(at: path))
                let control = try XCTUnwrap(find(UISwitch.self, in: row))
                control.setOn(!control.isOn, animated: false)
                control.sendActions(for: .valueChanged)
            } else {
                // As UIKit tells of a tap.
                let act = try XCTUnwrap(form.delegate?.collectionView(_:performPrimaryActionForItemAt:))
                act(form, path)
            }
            try await waitUntil("the choice \(section), \(item)") { prefs.prefs == wanted }
        }
        for _ in 0..<2 {
            try await press(0, 0) { $0.groupsByType.toggle() }
            try await press(1, 0) { $0.unreadFirst.toggle() }
        }
        for (item, sort) in PrefsRules.sorts.enumerated().reversed() {
            try await press(item, 1) { $0.order = sort }
        }
        for (item, names) in PrefsRules.names.enumerated().reversed() {
            try await press(item, 2) { $0.names = names }
        }
        let ids = PrefsRules.sorts.map { DisplaySheet.id($0) } + PrefsRules.names.map { DisplaySheet.id($0) }
        XCTAssertEqual(Set(ids).count, 6)
        await tracker.idle()
        prefs.close()
    }
}

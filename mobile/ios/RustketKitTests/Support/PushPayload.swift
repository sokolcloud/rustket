import Foundation
import XCTest

/// The payload of a notification, as the mock server's gateway writes it.
enum PushPayload {
    /// With other members; the names of those of the `ejson` begin with a dot.
    static func changed(_ userInfo: String, _ values: [String: String]) throws -> String {
        var info = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(userInfo.utf8)) as? [String: Any])
        let text = try XCTUnwrap(info["ejson"] as? String)
        var inner = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any])
        for (name, value) in values {
            if name.hasPrefix(".") { inner[String(name.dropFirst())] = value } else { info[name] = value }
        }
        info["ejson"] = String(decoding: try JSONSerialization.data(withJSONObject: inner), as: UTF8.self)
        return String(decoding: try JSONSerialization.data(withJSONObject: info), as: UTF8.self)
    }
}

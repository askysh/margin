import EventKit
import Foundation

// The invited addresses of the events near a time, for the folder rules (calendar_people.rs).
// Core's `calendar-events` helper gives only the names of the attendees. This only reads, and
// it never raises a prompt: without full access it answers nothing.

/// A JSON list of `{title, start, end, emails}`, or null. The caller frees it with
/// `margin_free_events`.
@_cdecl("margin_events_near")
public func marginEventsNear(_ epoch: Double) -> UnsafeMutablePointer<CChar>? {
    guard EKEventStore.authorizationStatus(for: .event) == .fullAccess else { return nil }
    let store = EKEventStore()
    let at = Date(timeIntervalSince1970: epoch)
    // The same 2 hours on each side that core looks at.
    let near = store.predicateForEvents(withStart: at.addingTimeInterval(-7200), end: at.addingTimeInterval(7200), calendars: nil)
    let events: [[String: Any]] = store.events(matching: near).filter { !$0.isAllDay }.map { event -> [String: Any] in
        var people = event.attendees ?? []
        if let organizer = event.organizer { people.append(organizer) }
        return [
            "title": event.title ?? "Untitled",
            "start": event.startDate.timeIntervalSince1970,
            "end": event.endDate.timeIntervalSince1970,
            "emails": people.compactMap { address(of: $0) },
        ]
    }
    guard let data = try? JSONSerialization.data(withJSONObject: events), let text = String(data: data, encoding: .utf8) else { return nil }
    return strdup(text)
}

@_cdecl("margin_free_events")
public func marginFreeEvents(_ text: UnsafeMutablePointer<CChar>?) {
    free(text)
}

/// `mailto:maya@example.com` → `maya@example.com`. Other links have no address.
private func address(of person: EKParticipant) -> String? {
    let link = person.url.absoluteString
    guard link.lowercased().hasPrefix("mailto:") else { return nil }
    let text = String(link.dropFirst("mailto:".count))
    let plain = text.removingPercentEncoding ?? text
    return plain.contains("@") ? plain : nil
}

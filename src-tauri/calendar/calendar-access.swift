import EventKit
import Foundation

// Margin asks for Calendars access here, inside its own process, so that the macOS prompt
// names Margin. The pinned minutes-core helper (`calendar-events`) never asks: it only reads.
// The call comes from calendar_access.rs on the main thread.

private var pendingCalendarRequest: EKEventStore?

/// Starts the macOS prompt for full Calendars access.
/// Returns false when the answer is already decided, so no prompt will show.
/// The store stays alive until macOS answers, or the prompt closes at once.
@_cdecl("margin_request_calendar_access")
public func marginRequestCalendarAccess() -> Bool {
    guard EKEventStore.authorizationStatus(for: .event) == .notDetermined else {
        return false
    }
    guard pendingCalendarRequest == nil else { return true }

    let store = EKEventStore()
    pendingCalendarRequest = store
    store.requestFullAccessToEvents { _, _ in
        DispatchQueue.main.async {
            pendingCalendarRequest = nil
        }
    }
    return true
}

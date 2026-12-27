// The first part of the `calendar-events` helper. `build.rs` puts it before the helper of the
// pinned minutes-core and compiles both as one script (DECISIONS.md D118).
//
// Core's part gives the names of the attendees and the name of the calendar. Margin also needs
// their addresses, the id of the calendar, and the answer of the owner. So this part answers
// the questions of Margin (`src/calendar/system.rs`) and ends. Core's own calls go on to core's
// part. It only reads, and it never raises a prompt: without full access it ends with code 2.
//
//   calendar-events --margin calendars              {"id", "name", "account"} for each calendar
//   calendar-events --margin events <from> <until>  the events between two times (seconds since
//                                                   1970), without whole days, cancelled events
//                                                   and events that the owner declined

import EventKit
import Foundation

func answerMargin() {
    let arguments = CommandLine.arguments
    guard arguments.count > 2, arguments[1] == "--margin" else { return }
    guard EKEventStore.authorizationStatus(for: .event) == .fullAccess else { exit(2) }
    let store = EKEventStore()
    switch arguments[2] {
    case "calendars":
        for calendar in store.calendars(for: .event) {
            show(["id": calendar.calendarIdentifier, "name": calendar.title, "account": calendar.source?.title ?? ""])
        }
    case "events":
        guard arguments.count == 5, let from = Double(arguments[3]), let until = Double(arguments[4]) else { exit(1) }
        let days = store.predicateForEvents(withStart: Date(timeIntervalSince1970: from), end: Date(timeIntervalSince1970: until), calendars: nil)
        for event in store.events(matching: days) where isMeeting(event) {
            show(fields(of: event))
        }
    default:
        exit(1)
    }
    exit(0)
}

func isMeeting(_ event: EKEvent) -> Bool {
    let declined = (event.attendees ?? []).contains { $0.isCurrentUser && $0.participantStatus == .declined }
    return !event.isAllDay && event.status != .canceled && !declined
}

func fields(of event: EKEvent) -> [String: Any] {
    let people = (event.attendees ?? []).filter { $0.participantType != .room && $0.participantType != .resource }
    var fields: [String: Any] = [
        "title": event.title ?? "",
        "start": event.startDate.timeIntervalSince1970,
        "end": event.endDate.timeIntervalSince1970,
        "calendar": event.calendar?.calendarIdentifier ?? "",
        "free": event.availability == .free,
        "waiting": (event.attendees ?? []).contains { $0.isCurrentUser && $0.participantStatus == .pending },
        "people": people.map { ["name": $0.name ?? "", "email": address(of: $0) ?? ""] },
    ]
    fields["uid"] = event.calendarItemExternalIdentifier
    fields["place"] = event.location
    fields["link"] = event.url?.absoluteString
    // Only to find the link of the call. The notes can be long.
    fields["notes"] = event.notes.map { String($0.prefix(20000)) }
    fields["organizer"] = event.organizer.flatMap { address(of: $0) }
    return fields
}

/// `mailto:maya@example.com` → `maya@example.com`. Other links have no address.
func address(of person: EKParticipant) -> String? {
    let link = person.url.absoluteString
    guard link.lowercased().hasPrefix("mailto:") else { return nil }
    let text = String(link.dropFirst("mailto:".count))
    return text.removingPercentEncoding ?? text
}

func show(_ fields: [String: Any]) {
    guard let data = try? JSONSerialization.data(withJSONObject: fields) else { return }
    FileHandle.standardOutput.write(data + Data("\n".utf8))
}

answerMargin()


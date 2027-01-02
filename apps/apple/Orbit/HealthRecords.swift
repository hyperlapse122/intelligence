import Foundation

enum HealthRecords {
    static func timestamp(_ date: Date, formatter: ISO8601DateFormatter) -> String {
        // Keep the local offset while preserving samples within the same second.
        let seconds = date.timeIntervalSinceReferenceDate
        let whole = floor(seconds)
        let nanos = Int((seconds - whole) * 1_000_000_000)
        let instant = formatter.string(from: Date(timeIntervalSinceReferenceDate: whole))
        guard nanos != 0 else { return instant }
        return String(instant.prefix(19)) + String(format: ".%09d", nanos) + instant.dropFirst(19)
    }

    static func weight(_ uuid: UUID, day: String, kilograms: Double) -> Object? {
        guard kilograms.isFinite, kilograms > 0 else { return nil }
        return ["id":"hk_" + uuid.uuidString.lowercased(),"date":day,"kind":"health",
                "metric":"체중","value":kilograms,"unit":"kg"]
    }

    static func workout(_ uuid: UUID, day: String, duration: Double) -> Object? {
        let minutes = (duration / 60).rounded()
        guard (1...1440).contains(minutes) else { return nil }
        return ["id":"hk_" + uuid.uuidString.lowercased(),"date":day,"kind":"exercise",
                "activity":"운동","minutes":Int(minutes)]
    }
}

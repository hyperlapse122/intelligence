import Foundation

enum HealthRecords {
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

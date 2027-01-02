#if os(iOS)
import SwiftUI
import HealthKit

struct HealthPreview: View {
    let store: Store
    let saved: ([Object], [String:Int]) -> Void
    @State private var preview: [Object] = []
    @State private var chosen = Set<String>()
    @State private var version: String?
    @State private var reading = false
    @State private var message = ""
    @State private var health = HKHealthStore()

    var body: some View {
        Section {
            Text("최근 7일의 체중과 운동 기록을 최대 500개까지 읽습니다. 선택한 기록만 개인 공간으로 전송합니다.")
            Button("건강 데이터 읽기 권한 요청 및 미리보기") { read() }
                .disabled(reading || !HKHealthStore.isHealthDataAvailable())
            if !HKHealthStore.isHealthDataAvailable() { Text("이 기기에서는 건강 데이터를 사용할 수 없습니다.") }
            if reading { ProgressView() }
            if !message.isEmpty { Text(message) }
            ForEach(preview.indices,id: \.self) { i in
                let item = preview[i]
                let id = item["id"] as? String ?? ""
                let date = (item["measured_at"] as? String) ?? (item["date"] as? String) ?? ""
                let info = item["minutes"].map { "운동 \($0)분" } ?? "체중 \(item["value"] as? Double ?? 0) kg"
                Toggle(date + " · " + info,isOn:Binding(get:{ chosen.contains(id) },set:{ value in
                    version = nil
                    message = ""
                    if value { chosen.insert(id) } else { chosen.remove(id) }
                }))
            }
            if !preview.isEmpty {
                Button(version == nil ? "선택한 기록 \(chosen.count)개 변경 확인" : "확인한 기록 \(chosen.count)개 저장") { upload() }.disabled(chosen.isEmpty)
                Button("미리보기 닫기") { preview = []; chosen = [] }
            }
        } header: { Text("Apple 건강") }
    }
    private func read() {
        let generation = store.generation
        guard store.online, store.team == nil else { return }
        version = nil
        reading = true
        message = ""
        preview = []
        chosen = []
        Task { @MainActor in
            defer { reading = false }
            do {
                let mass = HKQuantityType(.bodyMass)
                let workout = HKObjectType.workoutType()
                try await health.requestAuthorization(toShare:[],read:[mass,workout])
                let now = Date()
                let range = HKQuery.predicateForSamples(withStart:now.addingTimeInterval(-7*86400),end:now,options:.strictStartDate)
                let descriptor = HKSampleQueryDescriptor(predicates:[.sample(type:mass,predicate:range),.sample(type:workout,predicate:range)],sortDescriptors:[SortDescriptor(\HKSample.startDate,order:.reverse)],limit:500)
                let samples = try await descriptor.result(for:health)
                guard store.online, store.team == nil, store.generation == generation else { return }
                let formatter = ISO8601DateFormatter()
                formatter.timeZone = .current
                preview = samples.compactMap { sample -> Object? in
                    let day = insightDate(sample.startDate)
                    if let value = sample as? HKQuantitySample {
                        guard var row = HealthRecords.weight(value.uuid,day:day,kilograms:value.quantity.doubleValue(for:.gramUnit(with:.kilo))) else { return nil }
                        row["measured_at"] = HealthRecords.timestamp(sample.startDate, formatter:formatter)
                        return row
                    }
                    if let value = sample as? HKWorkout {
                        return HealthRecords.workout(value.uuid,day:day,duration:value.duration)
                    }
                    return nil
                }
                if preview.isEmpty { message = "읽을 수 있는 기록이 없습니다. 건강 앱에서 접근 권한을 확인해 주세요." }
            } catch { message = "건강 기록을 읽지 못했습니다. 건강 앱에서 접근 권한을 확인해 주세요." }
        }
    }
    private func upload() {
        let generation = store.generation
        let records = preview.filter { chosen.contains($0["id"] as? String ?? "") }
        Task { @MainActor in
            guard store.online, store.team == nil, store.generation == generation, !records.isEmpty else { return }
            await store.perform {
                guard let version else {
                    let selection = chosen
                    let batch = try await store.call("personal_insights",["op":"preview_health","records":records])
                    guard generation == store.generation, selection == chosen,
                          let token = batch["version"] as? String, let existing = batch["existing"] as? [Bool],
                          existing.count == records.count else { throw Problem.invalid }
                    let count = existing.filter { $0 }.count
                    message = "새 기록 \(records.count - count)개를 추가하고 기존 기록 \(count)개를 선택한 값으로 저장합니다."
                    self.version = token
                    return
                }
                self.version = nil
                let result = try await store.call("personal_insights",["op":"import_health","records":records,"version":version])
                guard let rows = result["items"] as? [Object], rows.count == records.count else { throw Problem.invalid }
                saved(rows, result["generations"] as? [String:Int] ?? [:])
                preview = []
                chosen = []
                message = "기록 \(rows.count)개를 저장했습니다."
            }
        }
    }
}
#endif

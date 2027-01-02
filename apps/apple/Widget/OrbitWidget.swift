import SwiftUI
import WidgetKit

struct Entry: TimelineEntry { let date: Date }
struct Provider: TimelineProvider {
    func placeholder(in context: Context) -> Entry { Entry(date:.now) }
    func getSnapshot(in context: Context, completion: @escaping (Entry) -> Void) { completion(placeholder(in:context)) }
    func getTimeline(in context: Context, completion: @escaping (Timeline<Entry>) -> Void) {
        completion(Timeline(entries:[placeholder(in:context)],policy:.never))
    }
}

@main struct OrbitWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind:"OrbitShortcuts",provider:Provider()) { _ in
            VStack(alignment:.leading,spacing:14) {
                Label("Intelligence Orbit",systemImage:"circle.hexagongrid.circle.fill").font(.headline)
                HStack {
                    shortcut("일정","calendar","agenda")
                    shortcut("목표","scope","goals")
                    shortcut("초안","square.and.pencil","draft")
                    shortcut("검색","magnifyingglass","search")
                }
            }.containerBackground(.indigo.gradient,for:.widget).foregroundStyle(.white)
        }
        .configurationDisplayName("Orbit 바로가기")
        .description("일정, 목표, 초안, 검색을 바로 엽니다.")
        .supportedFamilies([.systemMedium])
    }
    func shortcut(_ title: String, _ icon: String, _ path: String) -> some View {
        Link(destination:URL(string:"intelligence-orbit://" + path)!) {
            VStack { Image(systemName:icon).font(.title2); Text(title).font(.caption) }
                .frame(maxWidth:.infinity,minHeight:48)
        }
    }
}

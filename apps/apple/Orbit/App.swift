import SwiftUI
#if os(iOS)
import BackgroundTasks

@MainActor final class Delegate: NSObject, UIApplicationDelegate {
    static let refreshID = "io.intelligence.orbit.refresh"
    func application(_ app: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        BGTaskScheduler.shared.register(forTaskWithIdentifier:Self.refreshID, using:.main) { job in
            let work = Task { @MainActor in
                Self.schedule()
                await Store.shared.refresh()
                job.setTaskCompleted(success: !Task.isCancelled && Store.shared.online)
            }
            job.expirationHandler = { work.cancel() }
        }
        return true
    }
    static func schedule() {
        guard Store.shared.account != nil else { return }
        let request = BGAppRefreshTaskRequest(identifier:refreshID)
        request.earliestBeginDate = Date().addingTimeInterval(900)
        try? BGTaskScheduler.shared.submit(request)
    }
    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        register(token)
    }
    func application(_ application: UIApplication, didReceiveRemoteNotification info: [AnyHashable:Any],
                     fetchCompletionHandler completion: @escaping (UIBackgroundFetchResult) -> Void) {
        Task {
            await Store.shared.refresh()
            completion(Store.shared.online ? .newData : .failed)
        }
    }
}
#else
@MainActor final class Delegate: NSObject, NSApplicationDelegate {
    func application(_ application: NSApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        register(token)
    }
    func application(_ application: NSApplication, didReceiveRemoteNotification userInfo: [String: Any]) {
        Task { await Store.shared.refresh() }
    }
}
#endif

@MainActor private func register(_ token: Data) {
    Store.shared.pushToken = token.map { String(format:"%02x",$0) }.joined()
    Task { await Store.shared.refresh() }
}

@main struct OrbitApp: App {
    #if os(iOS)
    @UIApplicationDelegateAdaptor(Delegate.self) var delegate
    #else
    @NSApplicationDelegateAdaptor(Delegate.self) var delegate
    #endif
    @Environment(\.scenePhase) private var phase
    @State private var store = Store.shared

    var body: some Scene {
        WindowGroup {
            Group {
                if store.account == nil { PairView(store:store) }
                else { Workspace(store:store).id(store.generation) }
            }
            .tint(.indigo)
            .environment(\.locale,Locale(identifier:"ko_KR"))
            #if os(macOS)
            .frame(minWidth:620,minHeight:480)
            #endif
            .task(id:store.account?.device) {
                guard store.account != nil else { return }
                #if os(iOS)
                UIApplication.shared.registerForRemoteNotifications()
                #else
                NSApplication.shared.registerForRemoteNotifications()
                #endif
                await store.refresh()
                #if os(macOS)
                while !Task.isCancelled {
                    do { try await Task.sleep(for:.seconds(900)) } catch { break }
                    await store.refresh()
                }
                #endif
            }
            .onContinueUserActivity("io.intelligence.orbit.route") { activity in
                guard let value = activity.userInfo?["page"] as? String, let page = Page(rawValue:value) else { return }
                open(page)
            }
            .onOpenURL { url in
                guard url.scheme == "intelligence-orbit", let host = url.host,
                      let page = ["agenda":Page.agenda,"goals":.goals,"search":.search,"draft":.draft][host] else { return }
                open(page)
            }
            .task(id:store.searchValidation) {
                guard let start = store.searchValidation else { return }
                do { try await Task.sleep(for:.seconds(max(0,min(86400,start + 86400 - Date().timeIntervalSince1970)))) }
                catch { return }
                store.expire()
            }
            .task(id:store.snapshot?["validated"] as? Double) {
                guard let start = store.snapshot?["validated"] as? Double else { return }
                do { try await Task.sleep(for:.seconds(max(0,min(86400,start + 86400 - Date().timeIntervalSince1970)))) }
                catch { return }
                store.expire()
            }
            .onChange(of:phase) { _, value in
                if value == .active { store.expire(); Task { await store.refresh() } }
                #if os(iOS)
                if value == .background { Delegate.schedule() }
                #endif
            }
        }
    }

    private func open(_ page: Page) {
        guard store.account != nil else { return }
        store.requested = store.team != nil && [.agenda,.pending].contains(page) ? .goals : page
        Task { await store.refresh() }
    }
}

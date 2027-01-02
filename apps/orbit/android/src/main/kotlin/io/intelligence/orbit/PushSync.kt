package io.intelligence.orbit

import android.content.Context
import androidx.core.content.edit
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import com.google.android.gms.tasks.Tasks
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import java.io.IOException
import java.util.concurrent.ExecutionException
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException

internal object PushSync {
    private const val REGISTRATION = "orbit-fcm-registration"
    private const val INVALIDATION = "orbit-fcm-invalidation"
    private val network = Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build()

    fun available(context: Context) = FirebaseApp.getApps(context).any { it.name == FirebaseApp.DEFAULT_APP_NAME }

    fun scheduleRegistration(context: Context, replace: Boolean = false) {
        if (!available(context)) return
        val work = OneTimeWorkRequestBuilder<PushRegistration>().setConstraints(network).build()
        val policy = if (replace) ExistingWorkPolicy.REPLACE else ExistingWorkPolicy.KEEP
        WorkManager.getInstance(context).enqueueUniqueWork(REGISTRATION, policy, work)
    }

    fun scheduleInvalidation(context: Context) {
        val work = OneTimeWorkRequestBuilder<PushRefresh>().setConstraints(network).build()
        WorkManager.getInstance(context).enqueueUniqueWork(INVALIDATION, ExistingWorkPolicy.APPEND_OR_REPLACE, work)
    }
}

internal fun handleRefresh(data: Map<String, String>, schedule: () -> Unit) {
    if (data["refresh"] == "1") schedule()
}

class OrbitMessagingService : FirebaseMessagingService() {
    @Suppress("OVERRIDE_DEPRECATION")
    override fun onNewToken(token: String) {
        PushSync.scheduleRegistration(applicationContext)
    }

    override fun onMessageReceived(message: RemoteMessage) {
        handleRefresh(message.data) { PushSync.scheduleInvalidation(applicationContext) }
    }
}

class PushRegistration(context: Context, parameters: WorkerParameters) : CoroutineWorker(context, parameters) {
    @Suppress("DEPRECATION")
    override suspend fun doWork(): Result {
        if (!PushSync.available(applicationContext)) return Result.success()
        return try {
            Orbit(applicationContext).transaction { root ->
                val messaging = FirebaseMessaging.getInstance()
                val registration = applicationContext.getSharedPreferences("orbit-fcm", Context.MODE_PRIVATE)
                val enabled = root.has("token") && root.optBoolean("fcm_enabled") &&
                    call(root, "", "activity").getBoolean("notify")
                if (enabled) {
                    registration.edit { putBoolean("has_token", true) }
                    val token = Tasks.await(messaging.token, 10, TimeUnit.SECONDS)
                    call(root, "", "fcm", obj("token" to token))
                    messaging.isAutoInitEnabled = true
                } else if (messaging.isAutoInitEnabled || registration.getBoolean("has_token", false)) {
                    messaging.isAutoInitEnabled = false
                    Tasks.await(messaging.deleteToken(), 10, TimeUnit.SECONDS)
                    registration.edit { remove("has_token") }
                }
            }
            Result.success()
        } catch (error: Rejected) {
            if (error.status >= 500) Result.retry() else Result.success()
        } catch (_: IOException) {
            Result.retry()
        } catch (_: ExecutionException) {
            Result.retry()
        } catch (_: TimeoutException) {
            Result.retry()
        }
    }
}

class PushRefresh(context: Context, parameters: WorkerParameters) : CoroutineWorker(context, parameters) {
    override suspend fun doWork(): Result = try {
        Orbit(applicationContext).transaction { root ->
            if (root.optBoolean("fcm_enabled")) refreshPairedScopes(root)
        }
        Result.success()
    } catch (_: IOException) {
        Result.retry()
    } catch (error: Rejected) {
        if (error.status >= 500) Result.retry() else Result.success()
    }
}

package app.jeser.devforge.notify

import android.content.Context
import android.app.ActivityManager
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import androidx.work.workDataOf
import app.jeser.devforge.AppGraph
import app.jeser.devforge.data.UnauthorizedException
import java.io.IOException
import java.util.concurrent.TimeUnit

/** Synchro périodique (15 min, réseau requis) : pas de service push en v1. */
class InboxWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result {
        val graph = AppGraph.get(applicationContext)
        if (graph.store.load() == null) return Result.success()
        return try {
            val forceNotify = inputData.getBoolean(FORCE_NOTIFY, false)
            graph.syncInbox(notify = forceNotify || !appInForeground(applicationContext))
            // Si un déploiement tourne, démarrer le suivi de progression (notif barre système).
            runCatching { graph.syncDeployProgress() }
            Result.success()
        } catch (e: UnauthorizedException) {
            Result.success()
        } catch (e: IOException) {
            Result.retry()
        }
    }

    companion object {
        private const val NAME = "devforge-inbox"
        private const val NOW = "devforge-inbox-now"
        const val FORCE_NOTIFY = "force_notify"

        fun schedule(context: Context) {
            val req = PeriodicWorkRequestBuilder<InboxWorker>(15, TimeUnit.MINUTES)
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
                .build()
            WorkManager.getInstance(context).enqueueUniquePeriodicWork(NAME, ExistingPeriodicWorkPolicy.KEEP, req)
        }

        /** Vérification tout de suite, par exemple quand l'app passe en arrière-plan. */
        fun kickNow(context: Context) {
            val req = OneTimeWorkRequestBuilder<InboxWorker>()
                .setInputData(workDataOf(FORCE_NOTIFY to true))
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
                .build()
            WorkManager.getInstance(context).enqueueUniqueWork(NOW, ExistingWorkPolicy.REPLACE, req)
        }

        fun cancel(context: Context) {
            WorkManager.getInstance(context).cancelUniqueWork(NAME)
            WorkManager.getInstance(context).cancelUniqueWork(NOW)
        }
    }
}

/** Vrai si DevForge est au premier plan : on ne pose pas de notification système dans ce cas. */
internal fun appInForeground(context: Context): Boolean {
    val am = context.getSystemService(ActivityManager::class.java) ?: return false
    val pkg = context.packageName
    return am.runningAppProcesses?.any {
        it.processName == pkg && it.importance == ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND
    } == true
}

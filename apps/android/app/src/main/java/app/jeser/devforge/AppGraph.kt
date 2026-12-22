package app.jeser.devforge

import android.content.Context
import app.jeser.devforge.auth.OAuthHttp
import app.jeser.devforge.data.ApiClient
import app.jeser.devforge.data.EncryptedSessionStore
import app.jeser.devforge.data.InboxEvent
import app.jeser.devforge.data.SessionStore
import app.jeser.devforge.data.TokenManager
import app.jeser.devforge.notify.AssistantUnreadDiff
import app.jeser.devforge.notify.DeployWatchWorker
import app.jeser.devforge.notify.InboxDiff
import app.jeser.devforge.notify.NotifKind
import app.jeser.devforge.notify.Notifier
import app.jeser.devforge.notify.PrefsAssistantNotifyMemory
import app.jeser.devforge.notify.PrefsInboxMemory
import app.jeser.devforge.notify.PrefsNotifSettings
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import okhttp3.OkHttpClient
import java.util.concurrent.TimeUnit

/** Dépendances de l'app (petit conteneur manuel, sans framework d'injection). */
class AppGraph private constructor(private val context: Context) {
    val appContext: Context get() = context
    val store: SessionStore = EncryptedSessionStore(context)
    val http: OkHttpClient = OkHttpClient.Builder()
        .connectTimeout(15, TimeUnit.SECONDS)
        .readTimeout(30, TimeUnit.SECONDS)
        .build()
    val oauth = OAuthHttp(http)

    private val _signedIn = MutableStateFlow(store.load() != null)
    val signedIn: StateFlow<Boolean> = _signedIn

    val tokens = TokenManager(store, { oauth }, onSignedOut = { _signedIn.value = false })
    val api = ApiClient({ store.load()?.instanceUrl }, tokens, http)
    val inboxMemory = PrefsInboxMemory(context)
    val assistantNotifyMemory = PrefsAssistantNotifyMemory(context)

    /** Dernière boîte de réception (affichée dans « À traiter »). */
    private val _inbox = MutableStateFlow<List<InboxEvent>>(emptyList())
    val inbox: StateFlow<List<InboxEvent>> = _inbox

    fun markSignedIn() {
        _signedIn.value = true
    }

    fun signOut() {
        store.clear()
        inboxMemory.reset()
        assistantNotifyMemory.clear()
        _inbox.value = emptyList()
        _signedIn.value = false
        DeployWatchWorker.cancel(context)
    }

    /** Arrière-plan : notifie les nouveautés. Premier plan : met à jour sans notifier (déjà à l'écran). */
    suspend fun syncInbox(notify: Boolean, probe: Boolean = true): List<InboxEvent> {
        val inbox = api.inbox(since = null, probe = probe)
        val diff = InboxDiff.compute(inbox.events, inboxMemory.seen(), notify)
        inboxMemory.saveSeen(diff.seen)
        _inbox.value = inbox.events
        if (notify) Notifier.show(context, diff.toNotify)
        syncAssistantMessages(inbox.events, notify)
        return inbox.events
    }

    /**
     * Messages non lus des bots. En premier plan on mémorise sans notifier.
     * En arrière-plan, un message déjà signalé n'est jamais renvoyé.
     */
    private fun syncAssistantMessages(events: List<InboxEvent>, notify: Boolean) {
        val unread = AssistantUnreadDiff.fromEvents(events)
        val settings = PrefsNotifSettings(context)
        val enabled = settings.enabled(NotifKind.Assistant.key)
        val seeded = assistantNotifyMemory.seeded()
        if (!notify) {
            // Premier plan : pas de notification système. On mémorise seulement au premier passage,
            // pour qu'un message encore non lu puisse être signalé dès que l'app passe en arrière-plan.
            if (!seeded) {
                val seed = AssistantUnreadDiff.compute(unread, assistantNotifyMemory.lastNotified(), enabled, seeded = false)
                assistantNotifyMemory.save(seed.lastNotified)
            }
            return
        }
        val result = AssistantUnreadDiff.compute(unread, assistantNotifyMemory.lastNotified(), enabled, seeded)
        assistantNotifyMemory.save(result.lastNotified)
        if (enabled) Notifier.showAssistant(context, result.toNotify)
    }

    /**
     * Met à jour les notifs de progression des déploiements.
     * @return true s'il reste un déploiement actif.
     */
    suspend fun syncDeployProgress(): Boolean {
        val projects = api.projects()
        return applyDeployProgress(projects)
    }

    /** Applique une liste déjà chargée (évite un 2e GET) et démarre le worker si besoin. */
    fun applyDeployProgress(projects: List<app.jeser.devforge.data.Project>): Boolean {
        val still = Notifier.syncDeployProgress(context, projects)
        if (still) DeployWatchWorker.kick(context)
        return still
    }

    companion object {
        @Volatile private var instance: AppGraph? = null
        fun get(context: Context): AppGraph =
            instance ?: synchronized(this) { instance ?: AppGraph(context.applicationContext).also { instance = it } }
    }
}

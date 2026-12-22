package app.jeser.devforge.notify

import android.content.Context
import app.jeser.devforge.data.InboxEvent

/** Message non lu d'un bot, prêt à être notifié. */
data class AssistantUnread(
    val botId: String,
    val botName: String,
    val messageId: String,
    val preview: String,
    val createdAt: String,
)

/**
 * Détecte les nouveaux messages non lus et évite de re-notifier le même message.
 *
 * [lastNotified] mémorise, par bot, l'identifiant du dernier message déjà signalé.
 */
object AssistantUnreadDiff {
    data class Result(val toNotify: List<AssistantUnread>, val lastNotified: Map<String, String>)

    fun fromEvents(events: List<InboxEvent>): List<AssistantUnread> =
        events.filter { it.kind == "assistant_message" && it.botId.isNotBlank() && it.id.isNotBlank() }
            .map {
                AssistantUnread(
                    botId = it.botId,
                    botName = it.title.ifBlank { it.projectName }.ifBlank { "Assistant" },
                    messageId = it.id.removePrefix("assistant-msg:"),
                    preview = it.body,
                    createdAt = it.createdAt,
                )
            }

    fun compute(
        unread: List<AssistantUnread>,
        lastNotified: Map<String, String>,
        notificationsEnabled: Boolean,
        seeded: Boolean,
    ): Result {
        val latestByBot = unread
            .groupBy { it.botId }
            .mapValues { (_, rows) -> rows.maxBy { it.createdAt } }
        val next = lastNotified.toMutableMap()
        if (!seeded || !notificationsEnabled) {
            for ((bot, msg) in latestByBot) next[bot] = msg.messageId
            return Result(emptyList(), next)
        }
        val fresh = latestByBot.values.filter { msg -> lastNotified[msg.botId] != msg.messageId }
            .sortedBy { it.createdAt }
        for (msg in fresh) next[msg.botId] = msg.messageId
        return Result(fresh, next)
    }
}

interface AssistantNotifyMemory {
    fun seeded(): Boolean
    fun lastNotified(): Map<String, String>
    fun save(lastNotified: Map<String, String>)
    fun clear()
}

class PrefsAssistantNotifyMemory(context: Context) : AssistantNotifyMemory {
    private val prefs = context.getSharedPreferences("devforge_assistant_notify", Context.MODE_PRIVATE)

    override fun seeded(): Boolean = prefs.getBoolean("seeded", false)

    override fun lastNotified(): Map<String, String> {
        val raw = prefs.getString("last", "") ?: ""
        if (raw.isBlank()) return emptyMap()
        return raw.split('\n').mapNotNull { line ->
            val i = line.indexOf('=')
            if (i <= 0) null else line.substring(0, i) to line.substring(i + 1)
        }.toMap()
    }

    override fun save(lastNotified: Map<String, String>) {
        val raw = lastNotified.entries.joinToString("\n") { "${it.key}=${it.value}" }
        prefs.edit().putBoolean("seeded", true).putString("last", raw).apply()
    }

    override fun clear() {
        prefs.edit().clear().apply()
    }
}

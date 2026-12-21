package app.jeser.devforge.ui.assistant

import android.content.Context
import app.jeser.devforge.notify.NotifKind
import app.jeser.devforge.notify.PrefsNotifSettings

data class AssistantPrefs(
    val notifications: Boolean = true,
    val appearance: String = "system",
    val language: String = "system",
    val haptic: Boolean = true,
    val voiceRate: Float = 1f,
)

class AssistantPrefsStore(context: Context) {
    private val app = context.applicationContext
    private val prefs = app.getSharedPreferences("assistant_prefs", Context.MODE_PRIVATE)
    private val notifs = PrefsNotifSettings(app)

    fun load(): AssistantPrefs = AssistantPrefs(
        notifications = notifs.enabled(NotifKind.Assistant.key),
        appearance = prefs.getString("appearance", "system") ?: "system",
        language = prefs.getString("language", "system") ?: "system",
        haptic = prefs.getBoolean("haptic", true),
        voiceRate = prefs.getFloat("voice_rate", 1f),
    )

    fun save(next: AssistantPrefs) {
        prefs.edit()
            .putString("appearance", next.appearance)
            .putString("language", next.language)
            .putBoolean("haptic", next.haptic)
            .putFloat("voice_rate", next.voiceRate)
            .apply()
        notifs.set(NotifKind.Assistant.key, next.notifications)
    }
}

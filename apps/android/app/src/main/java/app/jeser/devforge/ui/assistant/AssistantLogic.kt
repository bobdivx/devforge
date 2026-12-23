package app.jeser.devforge.ui.assistant

import app.jeser.devforge.data.AssistantBot
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

internal fun filterBots(bots: List<AssistantBot>, query: String): List<AssistantBot> {
    val q = query.trim().lowercase()
    if (q.isEmpty()) return bots
    return bots.filter { bot ->
        bot.name.lowercase().contains(q) ||
            bot.preview.lowercase().contains(q) ||
            bot.projectName.orEmpty().lowercase().contains(q)
    }
}

internal fun clockLabel(
    iso: String,
    now: Instant = Instant.now(),
    zone: ZoneId = ZoneId.systemDefault(),
): String {
    val instant = runCatching { Instant.parse(iso) }.getOrNull() ?: return ""
    val whenLocal = instant.atZone(zone)
    val today = now.atZone(zone).toLocalDate()
    return if (whenLocal.toLocalDate() == today) {
        whenLocal.format(DateTimeFormatter.ofPattern("HH:mm"))
    } else {
        whenLocal.format(DateTimeFormatter.ofPattern("d MMM", Locale.FRENCH))
    }
}

internal fun accountInitials(name: String, email: String): String {
    val source = name.trim().ifBlank { email.substringBefore('@').trim() }
    if (source.isBlank()) return "DF"
    val parts = source.split(' ', '.', '_', '-').filter { it.isNotBlank() }
    val letters = if (parts.size >= 2) "${parts[0].first()}${parts[1].first()}" else source.take(2)
    return letters.uppercase(Locale.FRENCH)
}

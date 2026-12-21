package app.jeser.devforge.ui.assistant

import app.jeser.devforge.data.AssistantMessage

internal const val MAX_ASSISTANT_FILE = 4 * 1024 * 1024

internal fun composerSends(draft: String): Boolean = draft.isNotBlank()

internal fun filterThread(messages: List<AssistantMessage>, query: String): List<AssistantMessage> {
    val q = query.trim().lowercase()
    if (q.isEmpty()) return messages
    return messages.filter { message ->
        message.content.lowercase().contains(q) ||
            message.attachments.any { it.name.lowercase().contains(q) } ||
            message.cards.any { card ->
                card.prompt.lowercase().contains(q) || card.options.any { it.label.lowercase().contains(q) }
            }
    }
}

/** Texte lu à voix haute : le message, sinon la question à choix. */
internal fun speechText(message: AssistantMessage): String {
    val card = message.cards.firstOrNull { it.kind == "choice" }?.prompt.orEmpty()
    return message.content.ifBlank { card }.take(500)
}

internal fun levelFromRms(rmsdB: Float): Float = ((rmsdB + 2f) / 12f).coerceIn(0f, 1f)

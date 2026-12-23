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
                card.prompt.lowercase().contains(q) ||
                    card.options.any { it.label.lowercase().contains(q) } ||
                    card.label.lowercase().contains(q) ||
                    card.service.lowercase().contains(q)
            }
    }
}

/** Texte lu à voix haute : le message, sinon la question à choix. */
internal fun speechText(message: AssistantMessage): String {
    val choice = message.cards.firstOrNull { it.kind == "choice" }?.prompt.orEmpty()
    val connect = message.cards.firstOrNull { it.kind == "connect_mcp" }?.let { it.label.ifBlank { it.service } }.orEmpty()
    return message.content.ifBlank { choice.ifBlank { connect } }.take(500)
}

internal fun levelFromRms(rmsdB: Float): Float = ((rmsdB + 2f) / 12f).coerceIn(0f, 1f)

/** Marge sous le dernier message : le compositeur flottant ne doit pas le couper. */
internal fun threadBottomClearanceDp(): Int = 176

/** Dégradé bas plus court que la marge : la dernière bulle reste nette. */
internal fun threadBottomFadeDp(): Int = 112

/** Marge au-dessus du premier message : l'en-tête flottant ne doit pas le couper. */
internal fun threadTopClearanceDp(): Int = 112

internal enum class AssistantOverlay { None, Modal, Screen }

/**
 * confirm / rename : modale à scrim opaque.
 * Profil, bibliothèque, recherche, partage et le reste : écran plein à la place du fil.
 */
internal fun assistantOverlay(sheet: String?): AssistantOverlay = when (sheet) {
    null, "" -> AssistantOverlay.None
    "confirm", "rename" -> AssistantOverlay.Modal
    else -> AssistantOverlay.Screen
}

internal sealed class MdBlock {
    data class Paragraph(val spans: List<MdSpan>) : MdBlock()
    data class Bullet(val spans: List<MdSpan>) : MdBlock()
    data class Numbered(val n: Int, val spans: List<MdSpan>) : MdBlock()
    data class Code(val text: String) : MdBlock()
}

internal sealed class MdSpan {
    data class Plain(val text: String) : MdSpan()
    data class Bold(val text: String) : MdSpan()
    data class Italic(val text: String) : MdSpan()
    data class Code(val text: String) : MdSpan()
    data class Link(val label: String, val url: String) : MdSpan()
}

internal fun parseAssistantMarkdown(src: String): List<MdBlock> {
    val lines = src.replace("\r\n", "\n").split('\n')
    val blocks = mutableListOf<MdBlock>()
    var i = 0
    val prose = mutableListOf<String>()
    fun flushProse() {
        if (prose.isEmpty()) return
        parseProse(prose, blocks)
        prose.clear()
    }
    while (i < lines.size) {
        val line = lines[i]
        if (line.trimStart().startsWith("```")) {
            flushProse()
            val buf = mutableListOf<String>()
            i++
            while (i < lines.size && !lines[i].trimStart().startsWith("```")) {
                buf += lines[i]
                i++
            }
            if (i < lines.size) i++
            blocks += MdBlock.Code(buf.joinToString("\n").trimEnd())
            continue
        }
        if (line.isBlank()) {
            flushProse()
            i++
            continue
        }
        prose += line
        i++
    }
    flushProse()
    return blocks
}

private fun parseProse(lines: List<String>, blocks: MutableList<MdBlock>) {
    var para = mutableListOf<String>()
    fun flushPara() {
        if (para.isEmpty()) return
        val spans = parseInline(para.joinToString(" "))
        if (spans.isNotEmpty()) blocks += MdBlock.Paragraph(spans)
        para = mutableListOf()
    }
    for (line in lines) {
        val bullet = Regex("""^\s*[-*]\s+(.+)$""").find(line)
        val numbered = Regex("""^\s*(\d+)\.\s+(.+)$""").find(line)
        when {
            bullet != null -> {
                flushPara()
                blocks += MdBlock.Bullet(parseInline(bullet.groupValues[1]))
            }
            numbered != null -> {
                flushPara()
                blocks += MdBlock.Numbered(numbered.groupValues[1].toIntOrNull() ?: 1, parseInline(numbered.groupValues[2]))
            }
            else -> para += line.trim()
        }
    }
    flushPara()
}

internal fun parseInline(text: String): List<MdSpan> {
    val out = mutableListOf<MdSpan>()
    val buf = StringBuilder()
    fun flush() {
        if (buf.isNotEmpty()) {
            out += MdSpan.Plain(buf.toString())
            buf.clear()
        }
    }
    var i = 0
    while (i < text.length) {
        if (text.startsWith("**", i)) {
            val end = text.indexOf("**", i + 2)
            if (end > i + 2) {
                flush()
                out += MdSpan.Bold(text.substring(i + 2, end))
                i = end + 2
                continue
            }
        }
        if (text[i] == '`') {
            val end = text.indexOf('`', i + 1)
            if (end > i) {
                flush()
                out += MdSpan.Code(text.substring(i + 1, end))
                i = end + 1
                continue
            }
        }
        if (text[i] == '[') {
            val mid = text.indexOf("](", i + 1)
            val end = if (mid > i) text.indexOf(')', mid + 2) else -1
            if (mid > i + 1 && end > mid + 2) {
                val label = text.substring(i + 1, mid)
                val url = text.substring(mid + 2, end)
                if (url.startsWith("https://") || url.startsWith("http://")) {
                    flush()
                    out += MdSpan.Link(label, url)
                    i = end + 1
                    continue
                }
            }
        }
        if (text[i] == '*' && !text.startsWith("**", i)) {
            val end = text.indexOf('*', i + 1)
            if (end > i + 1) {
                flush()
                out += MdSpan.Italic(text.substring(i + 1, end))
                i = end + 1
                continue
            }
        }
        buf.append(text[i])
        i++
    }
    flush()
    return out
}

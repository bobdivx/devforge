package app.jeser.devforge.ui.assistant

import app.jeser.devforge.data.AssistantCard
import app.jeser.devforge.data.AssistantChoice
import app.jeser.devforge.data.AssistantFile
import app.jeser.devforge.data.AssistantMessage
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AssistantChatTest {
    private fun message(role: String, content: String, name: String = "", choice: Boolean = false) = AssistantMessage(
        id = content.ifBlank { name.ifBlank { role } },
        role = role,
        content = content,
        attachments = if (name.isBlank()) emptyList() else listOf(AssistantFile(name = name)),
        cards = if (!choice) emptyList() else listOf(
            AssistantCard(
                kind = "choice",
                prompt = "On continue ?",
                options = listOf(AssistantChoice("a", "Oui"), AssistantChoice("b", "Non")),
            ),
        ),
    )

    @Test
    fun composerSwitchesToSendWhenThereIsText() {
        assertFalse(composerSends(""))
        assertFalse(composerSends("   "))
        assertTrue(composerSends("Salut"))
    }

    @Test
    fun searchFiltersContentFilesAndChoices() {
        val thread = listOf(
            message("user", "Bonjour"),
            message("assistant", "Photo du salon", name = "salon.jpg"),
            message("assistant", "", choice = true),
        )
        assertEquals(3, filterThread(thread, "").size)
        assertEquals(listOf("Bonjour"), filterThread(thread, "bonjour").map { it.content })
        assertEquals(listOf("Photo du salon"), filterThread(thread, "salon.jpg").map { it.content })
        assertEquals(1, filterThread(thread, "continue").size)
        assertTrue(filterThread(thread, "absent").isEmpty())
    }

    @Test
    fun speechUsesTheChoiceWhenTheBubbleIsEmpty() {
        val empty = message("assistant", "", choice = true)
        assertEquals("On continue ?", speechText(empty))
        val connect = AssistantMessage(
            id = "c",
            role = "assistant",
            content = "",
            cards = listOf(AssistantCard(kind = "connect_mcp", service = "X", label = "Connecter X")),
        )
        assertEquals("Connecter X", speechText(connect))
        assertEquals(1, filterThread(listOf(connect), "connecter x").size)
        val long = message("assistant", "a".repeat(800))
        assertEquals(500, speechText(long).length)
    }

    @Test
    fun markdownRendersBoldListsLinksAndCodeWithoutAsterisks() {
        val blocks = parseAssistantMarkdown(
            "1. **Que signifie TAD ?**\n\nVoir [Tesla](https://example.com/t) et `fsd`.\n\n```\n0 9 * * *\n```",
        )
        val numbered = blocks[0] as MdBlock.Numbered
        assertEquals(1, numbered.n)
        assertTrue(numbered.spans.any { it is MdSpan.Bold && (it as MdSpan.Bold).text.contains("TAD") })
        val para = blocks[1] as MdBlock.Paragraph
        assertTrue(para.spans.any { it is MdSpan.Link && (it as MdSpan.Link).url.startsWith("https://") })
        assertTrue(para.spans.any { it is MdSpan.Code && (it as MdSpan.Code).text == "fsd" })
        assertTrue(blocks.any { it is MdBlock.Code && (it as MdBlock.Code).text.contains("0 9") })
        val flat = blocks.joinToString(" ") { it.toString() }
        assertFalse(flat.contains("**"))
        assertTrue(threadBottomClearanceDp() >= 140)
        assertTrue(threadBottomClearanceDp() > threadBottomFadeDp())
    }

    @Test
    fun overlaysCoverTheThreadAndTheFirstMessageClearsTheHeader() {
        assertTrue(threadTopClearanceDp() >= 104)
        assertEquals(AssistantOverlay.None, assistantOverlay(null))
        assertEquals(AssistantOverlay.None, assistantOverlay(""))
        assertEquals(AssistantOverlay.Modal, assistantOverlay("confirm"))
        assertEquals(AssistantOverlay.Modal, assistantOverlay("rename"))
        listOf("profile", "routines", "policies", "library", "search", "share", "memory").forEach { sheet ->
            assertEquals(sheet, AssistantOverlay.Screen, assistantOverlay(sheet))
        }
    }

    @Test
    fun rmsMapsToALevelBetweenZeroAndOne() {
        assertEquals(0f, levelFromRms(-8f))
        assertEquals(1f, levelFromRms(20f))
        assertTrue(levelFromRms(4f) in 0.4f..0.6f)
    }
}

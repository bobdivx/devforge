package app.jeser.devforge

import app.jeser.devforge.data.InboxEvent
import app.jeser.devforge.notify.AssistantUnread
import app.jeser.devforge.notify.AssistantUnreadDiff
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class AssistantUnreadTest {
    private fun msg(bot: String, id: String, at: String, preview: String = "Nouveau") = AssistantUnread(
        botId = bot,
        botName = "Tesla",
        messageId = id,
        preview = preview,
        createdAt = at,
    )

    @Test
    fun first_pass_seeds_without_notifying() {
        val result = AssistantUnreadDiff.compute(
            listOf(msg("b1", "m1", "2026-12-22T08:00:00Z")),
            lastNotified = emptyMap(),
            notificationsEnabled = true,
            seeded = false,
        )
        assertTrue(result.toNotify.isEmpty())
        assertEquals("m1", result.lastNotified["b1"])
    }

    @Test
    fun new_unread_message_is_notified_once() {
        val first = AssistantUnreadDiff.compute(
            listOf(msg("b1", "m2", "2026-12-22T09:10:00Z", "Le prix a baissé.")),
            lastNotified = mapOf("b1" to "m1"),
            notificationsEnabled = true,
            seeded = true,
        )
        assertEquals(listOf("m2"), first.toNotify.map { it.messageId })
        assertEquals("Tesla", first.toNotify.single().botName)
        val again = AssistantUnreadDiff.compute(
            listOf(msg("b1", "m2", "2026-12-22T09:10:00Z")),
            lastNotified = first.lastNotified,
            notificationsEnabled = true,
            seeded = true,
        )
        assertTrue(again.toNotify.isEmpty())
    }

    @Test
    fun disabled_setting_never_notifies() {
        val result = AssistantUnreadDiff.compute(
            listOf(msg("b1", "m3", "2026-12-22T09:20:00Z")),
            lastNotified = mapOf("b1" to "m1"),
            notificationsEnabled = false,
            seeded = true,
        )
        assertTrue(result.toNotify.isEmpty())
        assertEquals("m3", result.lastNotified["b1"])
    }

    @Test
    fun inbox_events_keep_the_bot_and_the_preview() {
        val events = listOf(
            InboxEvent(
                id = "assistant-msg:m9",
                kind = "assistant_message",
                projectUuid = "",
                projectName = "Tesla",
                title = "Tesla",
                body = "Le prix a baissé.",
                createdAt = "2026-12-22T09:10:00Z",
                botId = "b-tesla",
            ),
        )
        val unread = AssistantUnreadDiff.fromEvents(events)
        assertEquals("b-tesla", unread.single().botId)
        assertEquals("m9", unread.single().messageId)
        assertEquals("Le prix a baissé.", unread.single().preview)
    }
}

package app.jeser.devforge

import app.jeser.devforge.data.AssistantBot
import app.jeser.devforge.ui.assistant.accountInitials
import app.jeser.devforge.ui.assistant.clockLabel
import app.jeser.devforge.ui.assistant.filterBots
import org.junit.Assert.assertEquals
import org.junit.Test
import java.time.Instant
import java.time.ZoneId

class AssistantLobbyTest {
    private val zone = ZoneId.of("Europe/Paris")
    private val now = Instant.parse("2026-12-21T18:00:00Z")

    private fun bot(name: String, preview: String = "") = AssistantBot(id = name, name = name, preview = preview)

    @Test fun search_matches_name_or_preview() {
        val bots = listOf(bot("Recettes", "sous vide"), bot("Fiances", "bitcoin"))
        assertEquals(listOf("Recettes"), filterBots(bots, "sous").map { it.name })
        assertEquals(listOf("Fiances"), filterBots(bots, "FIAN").map { it.name })
        assertEquals(2, filterBots(bots, "  ").size)
    }

    @Test fun search_matches_the_app_badge() {
        val bots = listOf(
            AssistantBot(id = "app", name = "Nova", projectId = "p-vigie", projectName = "Vigie"),
            bot("Recettes"),
        )
        assertEquals(listOf("Nova"), filterBots(bots, "vigie").map { it.name })
    }

    @Test fun clock_is_the_hour_today_and_the_day_otherwise() {
        assertEquals("19:00", clockLabel("2026-12-21T18:00:00Z", now, zone))
        assertEquals("20 déc.", clockLabel("2026-12-20T18:00:00Z", now, zone))
        assertEquals("", clockLabel("pas une date", now, zone))
    }

    @Test fun initials_come_from_the_name_then_the_mailbox() {
        assertEquals("MJ", accountInitials("Mathieu Jeser", "bobdivx@example.com"))
        assertEquals("BO", accountInitials("", "bobdivx@example.com"))
        assertEquals("DF", accountInitials("  ", ""))
    }
}

package app.jeser.devforge.ui.assistant

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextReplacement
import app.jeser.devforge.data.AssistantBot
import app.jeser.devforge.data.AssistantHome
import app.jeser.devforge.data.AssistantLobby
import app.jeser.devforge.data.AssistantThread
import app.jeser.devforge.ui.theme.DevForgeTheme
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class)
class AssistantDeleteUiTest {
    @get:Rule val compose = createComposeRule()

    private val bot = AssistantBot(id = "bot-1", name = "TAD tesla", shape = "pebble", color = "teal")
    private val other = AssistantBot(id = "bot-2", name = "Recettes", shape = "heart", color = "green")
    private val lobby = AssistantLobby(featured = bot, bots = listOf(other))
    private val home = AssistantHome(thread = AssistantThread(id = "th-1", botId = bot.id), bot = bot)

    @Test
    fun deleteClosesTheModalAndReturnsToTheLobby() {
        var state by mutableStateOf(
            AssistantUiState(pane = AssistantPane.Chat, loading = false, lobby = lobby, home = home),
        )
        compose.setContent {
            DevForgeTheme {
                Screen(state, onDeleteBot = {
                    state = state.copy(
                        pane = AssistantPane.Lobby,
                        home = null,
                        lobby = AssistantLobby(featured = other, bots = emptyList()),
                    )
                })
            }
        }
        compose.onNodeWithTag("assistant-Menu").performClick()
        compose.onNodeWithTag("menu-Supprimer").performClick()
        compose.onNodeWithText("Supprimer TAD tesla ?").assertIsDisplayed()
        compose.onNodeWithTag("pill-Supprimer").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("assistant-lobby").assertIsDisplayed()
        compose.onNodeWithText("Recettes").assertIsDisplayed()
        compose.onNodeWithText("Supprimer TAD tesla ?").assertIsNotDisplayed()
    }

    @Test
    fun deleteButtonLocksWhileTheCallIsRunning() {
        var state by mutableStateOf(
            AssistantUiState(pane = AssistantPane.Chat, loading = false, lobby = lobby, home = home),
        )
        compose.setContent {
            DevForgeTheme {
                Screen(state, onDeleteBot = { state = state.copy(busy = true) })
            }
        }
        compose.onNodeWithTag("assistant-Menu").performClick()
        compose.onNodeWithTag("menu-Supprimer").performClick()
        compose.onNodeWithTag("pill-Supprimer").performClick()
        compose.waitForIdle()
        compose.onNodeWithText("Suppression…").assertIsDisplayed()
    }

    @Test
    fun defaultBotCannotBeDeleted() {
        val main = bot.copy(name = "DevForge", isDefault = true)
        val state = AssistantUiState(
            pane = AssistantPane.Chat,
            loading = false,
            lobby = lobby.copy(featured = main),
            home = home.copy(bot = main),
        )
        compose.setContent {
            DevForgeTheme { Screen(state) }
        }
        compose.onNodeWithTag("assistant-Menu").performClick()
        compose.onNodeWithText("Renommer").assertIsDisplayed()
        compose.onNodeWithTag("menu-Supprimer").assertIsNotDisplayed()
    }

    @Test
    fun renameClosesTheModalAndUpdatesThePill() {
        var state by mutableStateOf(
            AssistantUiState(pane = AssistantPane.Chat, loading = false, lobby = lobby, home = home),
        )
        compose.setContent {
            DevForgeTheme {
                Screen(state, onRename = { name ->
                    state = state.copy(
                        home = home.copy(bot = bot.copy(name = name)),
                        renameStamp = state.renameStamp + 1,
                    )
                })
            }
        }
        compose.onNodeWithTag("assistant-Menu").performClick()
        compose.onNodeWithTag("menu-Renommer").performClick()
        compose.onNodeWithTag("assistant-rename").performTextReplacement("Tesla")
        compose.onNodeWithTag("pill-OK").performClick()
        compose.waitForIdle()
        compose.onNodeWithText("Tesla").assertIsDisplayed()
        compose.onNodeWithTag("assistant-rename").assertIsNotDisplayed()
    }

    @androidx.compose.runtime.Composable
    private fun Screen(
        state: AssistantUiState,
        onDeleteBot: () -> Unit = {},
        onRename: (String) -> Unit = {},
    ) {
        AssistantScreen(
            state = state,
            onSend = {},
            onDecide = { _, _ -> },
            onNewThread = {},
            onSaveRoutine = { _, _, _, _, _ -> },
            onEnabled = { _, _ -> },
            onTrigger = {},
            onRotate = {},
            onDelete = {},
            onRuns = {},
            onPolicy = { _, _ -> },
            onOpenMemory = {},
            onRetry = {},
            onOpen = {},
            onPin = {},
            onCreate = {},
            onSettings = {},
            onBack = {},
            onSubmitBot = { _, _, _ -> },
            onPrefs = {},
            onDeleteBot = onDeleteBot,
            onRename = onRename,
        )
    }
}

package app.jeser.devforge

import app.jeser.devforge.auth.OAuthHttp
import app.jeser.devforge.data.ApiClient
import app.jeser.devforge.data.AssistantBot
import app.jeser.devforge.data.AssistantLobby
import app.jeser.devforge.data.AuthKind
import app.jeser.devforge.data.InMemorySessionStore
import app.jeser.devforge.data.Session
import app.jeser.devforge.data.TokenManager
import app.jeser.devforge.data.lobbyWithoutBot
import app.jeser.devforge.data.parseAssistantDeleteBody
import kotlinx.coroutines.test.runTest
import okhttp3.OkHttpClient
import okhttp3.mockwebserver.MockResponse
import okhttp3.mockwebserver.MockWebServer
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Before
import org.junit.Test

class AssistantDeleteTest {
    private lateinit var server: MockWebServer
    private val http = OkHttpClient()

    @Before fun setUp() {
        server = MockWebServer()
        server.start()
    }

    @After fun tearDown() = server.shutdown()

    private fun client(): ApiClient {
        val store = InMemorySessionStore(
            Session(server.url("/").toString().trimEnd('/'), AuthKind.ApiToken, "dfat_test"),
        )
        val tm = TokenManager(store, { OAuthHttp(http) })
        return ApiClient({ store.load()?.instanceUrl }, tm, http)
    }

    @Test fun empty_204_body_is_accepted() {
        assertNull(parseAssistantDeleteBody(""))
        assertNull(parseAssistantDeleteBody("   "))
    }

    @Test fun json_lobby_is_parsed() {
        val lobby = parseAssistantDeleteBody(
            """{"data":{"account":{"name":"Ada","email":"a@b.c"},"featured":null,"bots":[]}}""",
        )
        assertEquals("Ada", lobby?.account?.name)
        assertEquals(0, lobby?.bots?.size)
    }

    @Test fun unreadable_success_body_does_not_crash() {
        assertNull(parseAssistantDeleteBody("pas du json"))
    }

    @Test fun local_lobby_drops_the_deleted_featured_bot() {
        val lobby = AssistantLobby(
            featured = AssistantBot(id = "bot-1", name = "TAD tesla"),
            bots = listOf(AssistantBot(id = "bot-2", name = "Recettes")),
        )
        val next = lobbyWithoutBot(lobby, "bot-1")
        assertEquals("bot-2", next?.featured?.id)
        assertEquals(emptyList<AssistantBot>(), next?.bots)
    }

    @Test fun delete_accepts_204_without_body() = runTest {
        server.enqueue(MockResponse().setResponseCode(204))
        assertNull(client().assistantDeleteBot("bot-1"))
        assertEquals("DELETE", server.takeRequest().method)
    }

    @Test fun delete_accepts_200_lobby() = runTest {
        server.enqueue(
            MockResponse().setBody(
                """{"data":{"account":{"name":"Ada","email":"a@b.c"},"featured":{"id":"bot-2","name":"Recettes"},"bots":[]}}""",
            ),
        )
        val lobby = client().assistantDeleteBot("bot-1")
        assertEquals("Recettes", lobby?.featured?.name)
    }

    @Test fun delete_treats_404_as_already_gone() = runTest {
        server.enqueue(MockResponse().setResponseCode(404).setBody("""{"error":"Bot introuvable."}"""))
        assertNull(client().assistantDeleteBot("bot-1"))
    }
}

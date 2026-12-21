package app.jeser.devforge

import app.jeser.devforge.data.ApiException
import app.jeser.devforge.ui.assistant.assistantErrorMessage
import org.junit.Assert.assertEquals
import org.junit.Test
import java.io.IOException
import java.net.SocketTimeoutException
import java.net.UnknownHostException

class AssistantErrorTest {
    @Test fun okhttp_timeout_is_french() {
        assertEquals(
            "Le serveur met trop de temps à répondre.",
            assistantErrorMessage(SocketTimeoutException("timeout")),
        )
    }

    @Test fun dns_failure_is_french() {
        assertEquals(
            "Impossible de joindre l'instance.",
            assistantErrorMessage(
                UnknownHostException("Unable to resolve host \"web.jeser.app\": No address associated with hostname"),
            ),
        )
    }

    @Test fun other_io_is_offline() {
        assertEquals("Pas de connexion à l'instance.", assistantErrorMessage(IOException("stream closed")))
    }

    @Test fun api_message_is_kept() {
        assertEquals("Accès refusé.", assistantErrorMessage(ApiException(403, "Accès refusé.")))
    }

    @Test fun blank_uses_fallback() {
        assertEquals("Message non envoyé.", assistantErrorMessage(IllegalStateException("  "), "Message non envoyé."))
    }
}

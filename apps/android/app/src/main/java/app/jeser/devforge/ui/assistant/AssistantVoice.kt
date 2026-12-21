package app.jeser.devforge.ui.assistant

import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import java.util.Locale

/**
 * Boucle vocale française : dictée via le reconnaisseur du système, lecture via la synthèse.
 * Aucun choix de modèle : seul le débit est réglable.
 */
internal class AssistantVoice(context: Context) {
    private val app = context.applicationContext
    private var recognizer: SpeechRecognizer? = null
    private var tts: TextToSpeech? = null
    private var ttsReady = false
    var rate: Float = 1f
    var muted: Boolean = false
    var onLevel: (Float) -> Unit = {}
    var onFinal: (String) -> Unit = {}
    var onUnavailable: () -> Unit = {}

    fun prepare(onReady: () -> Unit = {}) {
        if (tts != null) {
            if (ttsReady) onReady()
            return
        }
        tts = TextToSpeech(app) { status ->
            ttsReady = status == TextToSpeech.SUCCESS
            if (ttsReady) {
                tts?.language = Locale.FRENCH
                onReady()
            } else {
                onUnavailable()
            }
        }
    }

    fun listen() {
        if (muted) return
        if (!SpeechRecognizer.isRecognitionAvailable(app)) {
            onUnavailable()
            return
        }
        stopListening()
        val engine = SpeechRecognizer.createSpeechRecognizer(app)
        engine.setRecognitionListener(object : RecognitionListener {
            override fun onReadyForSpeech(params: Bundle?) = Unit
            override fun onBeginningOfSpeech() = Unit
            override fun onRmsChanged(rmsdB: Float) { onLevel(levelFromRms(rmsdB)) }
            override fun onBufferReceived(buffer: ByteArray?) = Unit
            override fun onEndOfSpeech() { onLevel(0f) }
            override fun onError(error: Int) {
                onLevel(0f)
                if (error == SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS || error == SpeechRecognizer.ERROR_CLIENT) {
                    onUnavailable()
                }
            }
            override fun onResults(results: Bundle?) {
                val text = results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull().orEmpty().trim()
                onLevel(0f)
                if (text.isNotEmpty()) onFinal(text)
            }
            override fun onPartialResults(partialResults: Bundle?) = Unit
            override fun onEvent(eventType: Int, params: Bundle?) = Unit
        })
        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH).apply {
            putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            putExtra(RecognizerIntent.EXTRA_LANGUAGE, "fr-FR")
            putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
        }
        recognizer = engine
        engine.startListening(intent)
    }

    fun speak(text: String, onDone: () -> Unit) {
        val spoken = text.trim().take(500)
        val engine = tts
        if (muted || spoken.isEmpty() || engine == null || !ttsReady) {
            onDone()
            return
        }
        stopListening()
        engine.setSpeechRate(rate.coerceIn(0.6f, 1.4f))
        engine.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
            override fun onStart(utteranceId: String?) = Unit
            override fun onDone(utteranceId: String?) { onDone() }
            @Deprecated("Deprecated in Java")
            override fun onError(utteranceId: String?) { onDone() }
            override fun onError(utteranceId: String?, errorCode: Int) { onDone() }
        })
        engine.speak(spoken, TextToSpeech.QUEUE_FLUSH, null, "df-assistant")
    }

    fun stopListening() {
        recognizer?.stopListening()
        recognizer?.destroy()
        recognizer = null
        onLevel(0f)
    }

    fun shutdown() {
        stopListening()
        tts?.stop()
        tts?.shutdown()
        tts = null
        ttsReady = false
    }
}

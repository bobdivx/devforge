package app.jeser.devforge.ui.assistant

import android.content.Context
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import app.jeser.devforge.AppGraph
import app.jeser.devforge.data.ApiException
import android.content.ClipData
import android.content.ClipboardManager
import android.util.Base64
import app.jeser.devforge.data.AssistantFile
import app.jeser.devforge.data.AssistantHome
import app.jeser.devforge.data.AssistantLobby
import app.jeser.devforge.data.lobbyWithoutBot
import app.jeser.devforge.data.AssistantMessage
import app.jeser.devforge.data.AssistantPolicy
import app.jeser.devforge.data.AssistantRoutine
import app.jeser.devforge.data.AssistantRun
import app.jeser.devforge.data.AssistantTemplate
import app.jeser.devforge.data.DevForgeJson
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import java.util.concurrent.atomic.AtomicInteger
import app.jeser.devforge.ui.components.Persona
import app.jeser.devforge.ui.components.PersonaMessage
import app.jeser.devforge.ui.theme.DfColors
import kotlinx.coroutines.flow.MutableStateFlow
import java.io.IOException
import java.net.SocketTimeoutException
import java.net.UnknownHostException
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

data class AssistantUiState(
    val pane: AssistantPane = AssistantPane.Lobby,
    val loading: Boolean = true,
    val busy: Boolean = false,
    val error: String? = null,
    val lobby: AssistantLobby? = null,
    val home: AssistantHome? = null,
    val prefs: AssistantPrefs = AssistantPrefs(),
    val webhookOnce: String? = null,
    val runs: List<AssistantRun> = emptyList(),
    val runsFor: String? = null,
    val notice: String? = null,
    val pending: List<AssistantFile> = emptyList(),
    val library: List<AssistantFile> = emptyList(),
    val renameStamp: Int = 0,
)

class AssistantViewModel(private val graph: AppGraph) : ViewModel() {
    private val sends = AtomicInteger(0)
    private val chatEpoch = AtomicInteger(0)
    private var watch: Job? = null
    private val cache = graph.appContext.getSharedPreferences("assistant_lobby", Context.MODE_PRIVATE)
    private val prefsStore = AssistantPrefsStore(graph.appContext)
    private val cachedLobby = cache.getString("json", null)?.let {
        runCatching { DevForgeJson.decodeFromString(AssistantLobby.serializer(), it) }.getOrNull()
    }
    private val _state = MutableStateFlow(
        AssistantUiState(
            loading = cachedLobby == null,
            lobby = cachedLobby,
            prefs = prefsStore.load(),
        ),
    )
    val state: StateFlow<AssistantUiState> = _state

    fun load() {
        viewModelScope.launch {
            _state.update { it.copy(loading = it.lobby == null, error = null) }
            runCatching { graph.api.assistantHome() }
                .onSuccess { lobby ->
                    cache.edit().putString("json", DevForgeJson.encodeToString(AssistantLobby.serializer(), lobby)).apply()
                    _state.update { it.copy(loading = false, lobby = lobby, error = null) }
                }
                .onFailure { e ->
                    _state.update { cur ->
                        if (cur.lobby == null) cur.copy(loading = false, error = assistantErrorMessage(e))
                        else cur.copy(loading = false)
                    }
                }
        }
    }

    fun openProjectBot(projectUuid: String) {
        val epoch = chatEpoch.incrementAndGet()
        _state.update { cur ->
            cur.copy(
                pane = AssistantPane.Chat,
                busy = true,
                pending = emptyList(),
                library = emptyList(),
                notice = null,
            )
        }
        viewModelScope.launch {
            runCatching { graph.api.assistantOpenProjectBot(projectUuid) }
                .onSuccess { home ->
                    if (epoch != chatEpoch.get()) return@onSuccess
                    rememberHome(home)
                    _state.update { it.copy(home = home, error = null, busy = false) }
                    if (home.activity.running) watch(home.thread.id)
                }
                .onFailure { e ->
                    if (epoch != chatEpoch.get()) return@onFailure
                    _state.update { it.copy(pane = AssistantPane.Lobby, busy = false, notice = assistantErrorMessage(e)) }
                }
            load()
        }
    }

    fun openBot(id: String) {
        val epoch = chatEpoch.incrementAndGet()
        val cached = cache.getString("chat-$id", null)?.let {
            runCatching { DevForgeJson.decodeFromString(AssistantHome.serializer(), it) }.getOrNull()
        }
        _state.update { cur ->
            cur.copy(
                pane = AssistantPane.Chat,
                busy = false,
                home = cached ?: cur.home?.takeIf { it.bot?.id == id },
                pending = emptyList(),
                library = emptyList(),
                notice = null,
            )
        }
        viewModelScope.launch {
            runCatching { graph.api.assistantOpenBot(id) }
                .onSuccess { home ->
                    if (epoch != chatEpoch.get()) return@onSuccess
                    rememberHome(home)
                    _state.update { it.copy(home = home, error = null) }
                    if (home.activity.running) watch(home.thread.id)
                }
                .onFailure { e ->
                    if (epoch != chatEpoch.get()) return@onFailure
                    if (_state.value.home?.bot?.id != id) {
                        _state.update { it.copy(pane = AssistantPane.Lobby, notice = assistantErrorMessage(e)) }
                    }
                }
            load()
        }
    }

    fun openCreate() { _state.update { it.copy(pane = AssistantPane.Create) } }
    fun openSettings() { _state.update { it.copy(pane = AssistantPane.Settings, prefs = prefsStore.load()) } }
    fun back() {
        chatEpoch.incrementAndGet()
        watch?.cancel()
        watch = null
        _state.update { it.copy(pane = AssistantPane.Lobby, busy = false) }
    }

    fun createBot(name: String, shape: String, color: String) {
        viewModelScope.launch {
            _state.update { it.copy(busy = true, notice = null) }
            runCatching { graph.api.assistantCreateBot(name, shape, color) }
                .onSuccess { lobby ->
                    cache.edit().putString("json", DevForgeJson.encodeToString(AssistantLobby.serializer(), lobby)).apply()
                    val opened = lobby.opened
                    if (opened != null) {
                        val waiting = opened.messages.none { it.role == "assistant" }
                        val home = if (waiting && !opened.activity.running) {
                            opened.copy(activity = opened.activity.copy(running = true))
                        } else {
                            opened
                        }
                        rememberHome(home)
                        _state.update { it.copy(busy = false, lobby = lobby, pane = AssistantPane.Chat, home = home, pending = emptyList()) }
                        if (home.activity.running) watch(home.thread.id)
                    } else {
                        _state.update { it.copy(busy = false, lobby = lobby, pane = AssistantPane.Lobby) }
                    }
                }
                .onFailure { e -> _state.update { it.copy(busy = false, notice = assistantErrorMessage(e, "Création impossible.")) } }
        }
    }

    fun pin(id: String) {
        viewModelScope.launch {
            runCatching { graph.api.assistantPinBot(id) }
                .onSuccess { lobby ->
                    cache.edit().putString("json", DevForgeJson.encodeToString(AssistantLobby.serializer(), lobby)).apply()
                    _state.update { it.copy(lobby = lobby) }
                }
                .onFailure { e -> _state.update { it.copy(notice = assistantErrorMessage(e)) } }
        }
    }

    fun setPrefs(next: AssistantPrefs) {
        prefsStore.save(next)
        _state.update { it.copy(prefs = next) }
    }

    fun send(text: String) {
        val snapshot = _state.value
        val thread = snapshot.home?.thread?.id ?: return
        val files = snapshot.pending
        val body = text.trim()
        if (body.isEmpty() && files.isEmpty()) return
        val localId = "local-${System.nanoTime()}"
        val optimistic = AssistantMessage(id = localId, role = "user", content = body, attachments = files)
        sends.incrementAndGet()
        _state.update { cur ->
            val home = cur.home ?: return@update cur
            cur.copy(
                pending = emptyList(),
                notice = null,
                home = home.copy(
                    messages = home.messages + optimistic,
                    activity = home.activity.copy(running = true),
                ),
            )
        }
        viewModelScope.launch {
            runCatching { graph.api.assistantSend(thread, body, files.map { it.id }) }
                .onSuccess { next ->
                    sends.decrementAndGet()
                    adopt(next)
                    if (next.activity.running) watch(thread)
                }
                .onFailure { e ->
                    sends.decrementAndGet()
                    _state.update { cur ->
                        val home = cur.home
                        cur.copy(
                            notice = assistantErrorMessage(e, "Message non envoyé."),
                            pending = files,
                            home = home?.copy(
                                messages = home.messages.filter { it.id != localId },
                                activity = home.activity.copy(
                                    running = home.activity.turns.any { turn -> turn.status == "queued" || turn.status == "running" },
                                ),
                            ),
                        )
                    }
                }
        }
    }

    fun upload(name: String, mime: String, bytes: ByteArray) {
        val thread = _state.value.home?.thread?.id ?: return
        if (bytes.size > MAX_ASSISTANT_FILE) {
            _state.update { it.copy(notice = "Trop lourd") }
            return
        }
        viewModelScope.launch {
            val encoded = Base64.encodeToString(bytes, Base64.NO_WRAP)
            runCatching { graph.api.assistantUpload(thread, name, mime, encoded) }
                .onSuccess { file -> _state.update { it.copy(pending = it.pending + file, notice = null) } }
                .onFailure { e -> _state.update { it.copy(notice = assistantErrorMessage(e, "Fichier refusé.")) } }
        }
    }

    fun removePending(id: String) {
        _state.update { it.copy(pending = it.pending.filter { file -> file.id != id }) }
    }

    fun loadLibrary() {
        val bot = _state.value.home?.bot?.id ?: return
        viewModelScope.launch {
            runCatching { graph.api.assistantLibrary(bot) }
                .onSuccess { files -> _state.update { it.copy(library = files) } }
                .onFailure { e -> _state.update { it.copy(notice = assistantErrorMessage(e, "Bibliothèque indisponible.")) } }
        }
    }

    fun shareTemplate() {
        val bot = _state.value.home?.bot?.id ?: return
        viewModelScope.launch {
            runCatching { graph.api.assistantTemplate(bot) }
                .onSuccess { template ->
                    val json = DevForgeJson.encodeToString(AssistantTemplate.serializer(), template)
                    val clipboard = graph.appContext.getSystemService(ClipboardManager::class.java)
                    clipboard?.setPrimaryClip(ClipData.newPlainText("modèle", json))
                    _state.update { it.copy(notice = "Copié") }
                }
                .onFailure { e -> _state.update { it.copy(notice = assistantErrorMessage(e, "Modèle indisponible.")) } }
        }
    }

    fun renameBot(name: String) {
        val bot = _state.value.home?.bot ?: return
        val next = name.trim()
        if (next.isEmpty() || _state.value.busy) return
        viewModelScope.launch {
            _state.update { it.copy(busy = true, notice = null) }
            runCatching { graph.api.assistantRenameBot(bot.id, next) }
                .onSuccess { lobby ->
                    cache.edit().putString("json", DevForgeJson.encodeToString(AssistantLobby.serializer(), lobby)).apply()
                    val renamed = _state.value.home?.copy(bot = _state.value.home?.bot?.copy(name = next))
                    if (renamed != null) rememberHome(renamed)
                    _state.update { cur ->
                        cur.copy(
                            busy = false,
                            lobby = lobby,
                            home = cur.home?.copy(bot = cur.home.bot?.copy(name = next)),
                            renameStamp = cur.renameStamp + 1,
                        )
                    }
                }
                .onFailure { e -> _state.update { it.copy(busy = false, notice = assistantErrorMessage(e, "Nom refusé.")) } }
        }
    }

    fun deleteBot() {
        val bot = _state.value.home?.bot?.id ?: return
        if (_state.value.busy) return
        chatEpoch.incrementAndGet()
        watch?.cancel()
        watch = null
        viewModelScope.launch {
            _state.update { it.copy(busy = true, notice = null) }
            val result = runCatching {
                graph.api.assistantDeleteBot(bot)
                    ?: runCatching { graph.api.assistantHome() }.getOrNull()
                    ?: lobbyWithoutBot(_state.value.lobby, bot)
            }
            result.onSuccess { lobby ->
                val nextLobby = lobby ?: lobbyWithoutBot(_state.value.lobby, bot)
                val editor = cache.edit().remove("chat-$bot")
                if (nextLobby != null) {
                    editor.putString("json", DevForgeJson.encodeToString(AssistantLobby.serializer(), nextLobby))
                } else {
                    editor.remove("json")
                }
                editor.apply()
                _state.update {
                    it.copy(
                        busy = false,
                        lobby = nextLobby ?: it.lobby,
                        pane = AssistantPane.Lobby,
                        home = null,
                        pending = emptyList(),
                        library = emptyList(),
                        notice = null,
                    )
                }
                if (nextLobby == null) load()
            }.onFailure { e ->
                _state.update { it.copy(busy = false, notice = assistantErrorMessage(e, "Suppression impossible.")) }
                val home = _state.value.home
                if (home?.activity?.running == true) watch(home.thread.id)
            }
        }
    }

    fun setVoiceRate(rate: Float) {
        setPrefs(_state.value.prefs.copy(voiceRate = rate))
    }

    suspend fun fileBytes(id: String): ByteArray = graph.api.assistantFile(id)

    fun submitSecret(ticket: String, token: String) {
        viewModelScope.launch {
            runCatching { graph.api.submitMcpSecret(ticket, token) }
                .onFailure { e -> _state.update { it.copy(notice = assistantErrorMessage(e, "Secret refusé.")) } }
        }
    }

    fun decide(id: String, approve: Boolean) {
        val thread = _state.value.home?.thread?.id
        viewModelScope.launch {
            runCatching { graph.api.assistantDecide(id, if (approve) "approve" else "deny") }
                .onSuccess { next ->
                    adopt(next)
                    if (thread != null && next.activity.running) watch(thread)
                }
                .onFailure { e -> _state.update { it.copy(notice = assistantErrorMessage(e, "Accord impossible.")) } }
        }
    }

    fun newThread() {
        viewModelScope.launch {
            _state.update { it.copy(busy = true, notice = null) }
            val botId = _state.value.home?.bot?.id.orEmpty()
            runCatching { graph.api.assistantNewThread(botId) }
                .onSuccess { next -> _state.update { it.copy(busy = false, home = next, error = null) } }
                .onFailure { e -> _state.update { it.copy(busy = false, notice = assistantErrorMessage(e, "Nouvelle discussion impossible.")) } }
        }
    }

    fun saveRoutine(id: String?, name: String, prompt: String, cron: String, zone: String) {
        viewModelScope.launch {
            _state.update { it.copy(busy = true, notice = null) }
            val result = runCatching {
                val botId = _state.value.home?.bot?.id.orEmpty()
                if (id == null) graph.api.assistantCreateRoutine(name, prompt, cron, zone, botId)
                else graph.api.assistantUpdateRoutine(id, routineBody(name, prompt, cron, zone))
            }
            result.onSuccess { hook ->
                val once = hook.webhookUrl ?: hook.webhookPath
                _state.update { it.copy(webhookOnce = once ?: it.webhookOnce) }
                refresh()
            }.onFailure { e -> _state.update { it.copy(busy = false, notice = assistantErrorMessage(e, "Routine refusée.")) } }
        }
    }

    fun setEnabled(routine: AssistantRoutine, enabled: Boolean) {
        viewModelScope.launch {
            _state.update { it.copy(busy = true) }
            runCatching { graph.api.assistantUpdateRoutine(routine.id, buildJsonObject { put("enabled", enabled) }) }
                .onFailure { e -> _state.update { it.copy(notice = assistantErrorMessage(e, "Changement impossible.")) } }
            refresh()
        }
    }

    fun trigger(id: String) {
        viewModelScope.launch {
            _state.update { it.copy(busy = true, notice = null) }
            runCatching { graph.api.assistantTrigger(id) }
                .onSuccess { end -> _state.update { it.copy(notice = end.summary.ifBlank { end.status }) } }
                .onFailure { e -> _state.update { it.copy(notice = assistantErrorMessage(e, "Lancement impossible.")) } }
            refresh()
        }
    }

    fun rotate(routine: AssistantRoutine) {
        viewModelScope.launch {
            _state.update { it.copy(busy = true) }
            runCatching {
                graph.api.assistantUpdateRoutine(
                    routine.id,
                    routineBody(routine.name, routine.prompt, routine.cron, routine.timezone, rotate = true),
                )
            }.onSuccess { hook ->
                _state.update { it.copy(webhookOnce = hook.webhookUrl ?: hook.webhookPath) }
            }.onFailure { e -> _state.update { it.copy(notice = assistantErrorMessage(e, "Rotation impossible.")) } }
            refresh()
        }
    }

    fun remove(id: String) {
        viewModelScope.launch {
            _state.update { it.copy(busy = true) }
            runCatching { graph.api.assistantDeleteRoutine(id) }
                .onFailure { e -> _state.update { it.copy(notice = assistantErrorMessage(e, "Suppression impossible.")) } }
            refresh()
        }
    }

    fun loadRuns(id: String) {
        viewModelScope.launch {
            runCatching { graph.api.assistantRuns(id) }
                .onSuccess { runs -> _state.update { it.copy(runs = runs, runsFor = id) } }
                .onFailure { e -> _state.update { it.copy(notice = assistantErrorMessage(e, "Historique indisponible.")) } }
        }
    }

    fun setPolicy(key: String, requires: Boolean) {
        viewModelScope.launch {
            _state.update { it.copy(busy = true) }
            runCatching { graph.api.assistantSetPolicy(key, requires) }
                .onSuccess { policies ->
                    _state.update { cur -> cur.copy(home = cur.home?.copy(policies = policies)) }
                }
                .onFailure { e -> _state.update { it.copy(notice = assistantErrorMessage(e, "Accord non enregistré.")) } }
            _state.update { it.copy(busy = false) }
        }
    }

    fun noticeShown() { _state.update { it.copy(notice = null) } }

    private fun rememberHome(home: AssistantHome) {
        val bot = home.bot?.id ?: return
        cache.edit().putString("chat-$bot", DevForgeJson.encodeToString(AssistantHome.serializer(), home)).apply()
    }

    /** Garde les bulles locales encore en vol quand une réponse plus ancienne arrive. */
    private fun adopt(next: AssistantHome) {
        rememberHome(next)
        _state.update { cur ->
            val local = if (sends.get() > 0) {
                cur.home?.messages?.filter { it.id.startsWith("local-") }.orEmpty()
            } else {
                emptyList()
            }
            val known = next.messages.map { it.id }.toSet()
            cur.copy(home = next.copy(messages = next.messages + local.filter { it.id !in known }), error = null)
        }
    }

    private fun watch(threadId: String) {
        if (watch?.isActive == true) return
        watch = viewModelScope.launch {
            while (isActive) {
                val current = _state.value.home
                if (current?.thread?.id != threadId || !current.activity.running) break
                runCatching { graph.api.assistantThread(threadId) }
                    .onSuccess { next ->
                        adopt(next)
                        if (!next.activity.running) return@launch
                    }
                delay(1200)
            }
            watch = null
        }
    }

    private suspend fun refresh() {
        val botId = _state.value.home?.bot?.id
        val refresh = if (botId.isNullOrBlank()) null else runCatching { graph.api.assistantOpenBot(botId) }.getOrNull()
        if (refresh != null) {
            rememberHome(refresh)
            _state.update { it.copy(busy = false, home = refresh, loading = false) }
        } else {
            _state.update { it.copy(busy = false) }
        }
    }

    private fun routineBody(name: String, prompt: String, cron: String, zone: String, rotate: Boolean = false) =
        buildJsonObject {
            put("name", name)
            put("prompt", prompt)
            put("cron", cron)
            put("timezone", zone)
            if (rotate) put("rotate_webhook", true)
        }
}

/**
 * Message affiché quand l'assistant ne charge pas. OkHttp rend un délai dépassé
 * par le mot brut « timeout » ; on le remplace par une phrase actionnable.
 */
internal fun assistantErrorMessage(error: Throwable, fallback: String = "Assistant indisponible."): String {
    val raw = error.message?.trim().orEmpty()
    val lower = raw.lowercase()
    val timedOut = error is SocketTimeoutException || lower == "timeout" || lower.contains("timed out")
    if (timedOut) return "Le serveur met trop de temps à répondre."
    val dns = error is UnknownHostException ||
        lower.contains("unable to resolve host") ||
        lower.contains("no address associated")
    if (dns) return "Impossible de joindre l'instance."
    if (error is ApiException) return raw.ifBlank { fallback }
    if (error is IOException) return "Pas de connexion à l'instance."
    return raw.ifBlank { fallback }
}

@Composable
fun AssistantScreen(
    state: AssistantUiState,
    onSend: (String) -> Unit,
    onDecide: (String, Boolean) -> Unit,
    onSecret: (String, String) -> Unit = { _, _ -> },
    onNewThread: () -> Unit,
    onSaveRoutine: (String?, String, String, String, String) -> Unit,
    onEnabled: (AssistantRoutine, Boolean) -> Unit,
    onTrigger: (String) -> Unit,
    onRotate: (AssistantRoutine) -> Unit,
    onDelete: (String) -> Unit,
    onRuns: (String) -> Unit,
    onPolicy: (String, Boolean) -> Unit,
    onOpenMemory: () -> Unit,
    onRetry: () -> Unit,
    onOpen: (String) -> Unit,
    onPin: (String) -> Unit,
    onCreate: () -> Unit,
    onSettings: () -> Unit,
    onBack: () -> Unit,
    onSubmitBot: (String, String, String) -> Unit,
    onPrefs: (AssistantPrefs) -> Unit,
    onUpload: (String, String, ByteArray) -> Unit = { _, _, _ -> },
    onRemovePending: (String) -> Unit = {},
    onRename: (String) -> Unit = {},
    onDeleteBot: () -> Unit = {},
    onLibrary: () -> Unit = {},
    onShare: () -> Unit = {},
    onVoiceRate: (Float) -> Unit = {},
    onFile: suspend (String) -> ByteArray = { ByteArray(0) },
    modifier: Modifier = Modifier,
) {
    AssistantShell(state.prefs.appearance, state.pane, modifier) { pane ->
        when (pane) {
            AssistantPane.Lobby -> {
                if (state.loading && state.lobby == null) {
                    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                        CircularProgressIndicator(color = DfColors.Accent)
                    }
                } else if (state.error != null && state.lobby == null) {
                    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                        PersonaMessage(
                            Persona.Phare,
                            "Injoignable",
                            state.error.orEmpty(),
                            action = "Réessayer",
                            onAction = onRetry,
                        )
                    }
                } else {
                    Column(Modifier.fillMaxSize()) {
                        state.notice?.let { Text(it, color = DfColors.Warn, fontSize = 13.sp, modifier = Modifier.padding(horizontal = 16.dp)) }
                        AssistantLobbyView(
                            lobby = state.lobby,
                            haptic = state.prefs.haptic,
                            onOpen = onOpen,
                            onPin = onPin,
                            onCreate = onCreate,
                            onSettings = onSettings,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
            AssistantPane.Create -> AssistantCreateView(
                busy = state.busy,
                haptic = state.prefs.haptic,
                onClose = onBack,
                onCreate = onSubmitBot,
            )
            AssistantPane.Settings -> AssistantSettingsView(
                name = state.lobby?.account?.name.orEmpty(),
                email = state.lobby?.account?.email.orEmpty(),
                prefs = state.prefs,
                onClose = onBack,
                onChange = onPrefs,
            )
            AssistantPane.Chat -> AssistantConversation(
                state = state,
                onSend = onSend,
                onDecide = onDecide,
                onSecret = onSecret,
                onUpload = onUpload,
                onRemovePending = onRemovePending,
                onRename = onRename,
                onDeleteBot = onDeleteBot,
                onLibrary = onLibrary,
                onShare = onShare,
                onVoiceRate = onVoiceRate,
                onFile = onFile,
                routines = {
                    RoutinesPane(state, onSaveRoutine, onEnabled, onTrigger, onRotate, onDelete, onRuns, Modifier.fillMaxSize())
                },
                policies = {
                    PoliciesPane(state.home?.policies.orEmpty(), state.busy, onPolicy, onOpenMemory, Modifier.fillMaxSize())
                },
                onOpenMemory = onOpenMemory,
                onNewThread = onNewThread,
                onBack = onBack,
            )
        }
    }
}

@Composable
private fun RoutinesPane(
    state: AssistantUiState,
    onSave: (String?, String, String, String, String) -> Unit,
    onEnabled: (AssistantRoutine, Boolean) -> Unit,
    onTrigger: (String) -> Unit,
    onRotate: (AssistantRoutine) -> Unit,
    onDelete: (String) -> Unit,
    onRuns: (String) -> Unit,
    modifier: Modifier,
) {
    var name by rememberSaveable { mutableStateOf("") }
    var prompt by rememberSaveable { mutableStateOf("") }
    var cron by rememberSaveable { mutableStateOf("0 8 * * *") }
    var zone by rememberSaveable { mutableStateOf("Europe/Paris") }
    var editing by rememberSaveable { mutableStateOf<String?>(null) }
    LazyColumn(modifier, verticalArrangement = Arrangement.spacedBy(10.dp), contentPadding = PaddingValues(bottom = 24.dp)) {
        item {
            Text("Cron à cinq champs, au moins 5 minutes d’écart. Le silence est le défaut.", color = DfColors.InkMuted, fontSize = 13.sp)
            state.webhookOnce?.let { Text(it, color = DfColors.Warn, fontSize = 12.sp, modifier = Modifier.padding(top = 6.dp)) }
            state.notice?.let { Text(it, color = DfColors.Warn, fontSize = 12.sp, modifier = Modifier.padding(top = 6.dp)) }
        }
        item {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(name, { name = it }, label = { Text("Nom") }, modifier = Modifier.fillMaxWidth(), singleLine = true)
                OutlinedTextField(prompt, { prompt = it }, label = { Text("Consigne") }, modifier = Modifier.fillMaxWidth())
                OutlinedTextField(cron, { cron = it }, label = { Text("Cron") }, modifier = Modifier.fillMaxWidth(), singleLine = true)
                OutlinedTextField(zone, { zone = it }, label = { Text("Fuseau") }, modifier = Modifier.fillMaxWidth(), singleLine = true)
                Button(
                    onClick = {
                        onSave(editing, name.trim(), prompt.trim(), cron.trim(), zone.trim().ifBlank { "Europe/Paris" })
                        if (editing == null) {
                            name = ""
                            prompt = ""
                        }
                        editing = null
                    },
                    enabled = !state.busy && name.isNotBlank() && prompt.isNotBlank() && cron.isNotBlank(),
                ) { Text(if (editing == null) "Créer la routine" else "Enregistrer") }
            }
        }
        if (state.home?.routines.isNullOrEmpty()) {
            item { Text("Aucune routine.", color = DfColors.InkMuted) }
        }
        items(state.home?.routines.orEmpty(), key = { it.id }) { routine ->
            Surface(color = DfColors.Surface, shape = RoundedCornerShape(16.dp), modifier = Modifier.fillMaxWidth()) {
                Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text(routine.name, color = DfColors.Ink, fontWeight = FontWeight.Medium)
                    Text(
                        "${routine.cron} · ${routine.timezone} · ${if (routine.enabled) "Active" else "En pause"}",
                        color = DfColors.InkFaint,
                        fontSize = 12.sp,
                    )
                    routine.lastSummary?.takeIf { it.isNotBlank() }?.let { Text(it, color = DfColors.InkMuted, fontSize = 13.sp) }
                    Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        TextButton(onClick = {
                            editing = routine.id
                            name = routine.name
                            prompt = routine.prompt
                            cron = routine.cron
                            zone = routine.timezone
                        }) { Text("Modifier") }
                        TextButton(onClick = { onEnabled(routine, !routine.enabled) }, enabled = !state.busy) {
                            Text(if (routine.enabled) "Pause" else "Reprendre")
                        }
                        TextButton(onClick = { onTrigger(routine.id) }, enabled = !state.busy) { Text("Lancer") }
                    }
                    Row {
                        TextButton(onClick = { onRotate(routine) }, enabled = !state.busy) { Text("Nouveau lien") }
                        TextButton(onClick = { onRuns(routine.id) }) { Text("Historique") }
                        TextButton(onClick = { onDelete(routine.id) }, enabled = !state.busy) { Text("Supprimer", color = DfColors.Danger) }
                    }
                    if (state.runsFor == routine.id) {
                        if (state.runs.isEmpty()) Text("Aucun passage.", color = DfColors.InkFaint, fontSize = 12.sp)
                        for (run in state.runs) {
                            Text("${run.status} · ${run.trigger}${if (run.notified) " · notifié" else ""} — ${run.summary}", color = DfColors.InkMuted, fontSize = 12.sp)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun PoliciesPane(
    policies: List<AssistantPolicy>,
    busy: Boolean,
    onPolicy: (String, Boolean) -> Unit,
    onOpenMemory: () -> Unit,
    modifier: Modifier,
) {
    var key by rememberSaveable { mutableStateOf("") }
    LazyColumn(modifier, verticalArrangement = Arrangement.spacedBy(8.dp)) {
        item {
            TextButton(onClick = onOpenMemory) { Text("Mémoire") }
        }
        items(policies, key = { it.key }) { policy ->
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(policy.tool, color = DfColors.Ink, fontSize = 14.sp)
                    Text(policy.key, color = DfColors.InkFaint, fontSize = 11.sp)
                }
                Switch(checked = policy.requiresApproval, onCheckedChange = { onPolicy(policy.key, it) }, enabled = !busy)
            }
        }
        item {
            Row(verticalAlignment = Alignment.CenterVertically) {
                OutlinedTextField(key, { key = it }, label = { Text("Clé") }, modifier = Modifier.weight(1f), singleLine = true)
                TextButton(
                    onClick = {
                        if (key.contains(':')) {
                            onPolicy(key.trim(), true)
                            key = ""
                        }
                    },
                    enabled = !busy,
                ) { Text("Ajouter") }
            }
        }
    }
}

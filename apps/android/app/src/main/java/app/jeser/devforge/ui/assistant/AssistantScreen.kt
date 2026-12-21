package app.jeser.devforge.ui.assistant

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import app.jeser.devforge.AppGraph
import app.jeser.devforge.data.ApiException
import app.jeser.devforge.data.AssistantHome
import app.jeser.devforge.data.AssistantMessage
import app.jeser.devforge.data.AssistantPolicy
import app.jeser.devforge.data.AssistantRoutine
import app.jeser.devforge.data.AssistantRun
import app.jeser.devforge.data.pendingApproval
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

enum class AssistantSection { Chat, Routines, Policies }

data class AssistantUiState(
    val loading: Boolean = true,
    val busy: Boolean = false,
    val error: String? = null,
    val home: AssistantHome? = null,
    val webhookOnce: String? = null,
    val runs: List<AssistantRun> = emptyList(),
    val runsFor: String? = null,
    val notice: String? = null,
)

class AssistantViewModel(private val graph: AppGraph) : ViewModel() {
    private val _state = MutableStateFlow(AssistantUiState())
    val state: StateFlow<AssistantUiState> = _state

    fun load() {
        viewModelScope.launch {
            _state.update { it.copy(loading = it.home == null, error = null) }
            runCatching { graph.api.assistantHome() }
                .onSuccess { home -> _state.update { it.copy(loading = false, home = home) } }
                .onFailure { e -> _state.update { it.copy(loading = false, error = assistantErrorMessage(e)) } }
        }
    }

    fun send(text: String) {
        viewModelScope.launch {
            _state.update { it.copy(busy = true, notice = null) }
            val thread = _state.value.home?.thread?.id
            runCatching {
                val id = thread ?: graph.api.assistantHome().thread.id
                graph.api.assistantSend(id, text)
            }.onSuccess { next -> _state.update { it.copy(busy = false, home = next, error = null) } }
                .onFailure { e -> _state.update { it.copy(busy = false, notice = assistantErrorMessage(e, "Message non envoyé.")) } }
        }
    }

    fun decide(id: String, approve: Boolean) {
        viewModelScope.launch {
            _state.update { it.copy(busy = true, notice = null) }
            runCatching { graph.api.assistantDecide(id, if (approve) "approve" else "deny") }
                .onSuccess { next -> _state.update { it.copy(busy = false, home = next, error = null) } }
                .onFailure { e -> _state.update { it.copy(busy = false, notice = assistantErrorMessage(e, "Accord impossible.")) } }
        }
    }

    fun newThread() {
        viewModelScope.launch {
            _state.update { it.copy(busy = true, notice = null) }
            runCatching { graph.api.assistantNewThread() }
                .onSuccess { next -> _state.update { it.copy(busy = false, home = next, error = null) } }
                .onFailure { e -> _state.update { it.copy(busy = false, notice = assistantErrorMessage(e, "Nouvelle discussion impossible.")) } }
        }
    }

    fun saveRoutine(id: String?, name: String, prompt: String, cron: String, zone: String) {
        viewModelScope.launch {
            _state.update { it.copy(busy = true, notice = null) }
            val result = runCatching {
                if (id == null) graph.api.assistantCreateRoutine(name, prompt, cron, zone)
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

    private suspend fun refresh() {
        runCatching { graph.api.assistantHome() }
            .onSuccess { home -> _state.update { it.copy(busy = false, home = home, loading = false) } }
            .onFailure { _state.update { it.copy(busy = false) } }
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

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AssistantScreen(
    state: AssistantUiState,
    onSend: (String) -> Unit,
    onDecide: (String, Boolean) -> Unit,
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
    modifier: Modifier = Modifier,
) {
    var section by rememberSaveable { mutableStateOf(AssistantSection.Chat) }
    // Même coque que Braise et Réglages : la TopAppBar réserve la barre d'état.
    // Le contenu ne réserve pas la barre du bas une deuxième fois quand la navigation
    // l'a déjà consommée (téléphone) ; sur tablette, l'inset bas reste appliqué.
    Scaffold(
        modifier = modifier,
        containerColor = DfColors.Bg,
        topBar = {
            TopAppBar(
                title = { Text("Assistant") },
                actions = {
                    TextButton(onClick = onNewThread, enabled = !state.busy) { Text("Nouveau") }
                },
                colors = TopAppBarDefaults.topAppBarColors(containerColor = DfColors.Bg),
            )
        },
        contentWindowInsets = WindowInsets(0, 0, 0, 0),
    ) { padding ->
        Column(
            Modifier
                .fillMaxSize()
                .padding(padding)
                .padding(horizontal = 16.dp)
                .windowInsetsPadding(WindowInsets.ime.union(WindowInsets.navigationBars.only(WindowInsetsSides.Bottom)))
                .testTag("assistant-screen"),
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(bottom = 8.dp)) {
                FilterChip(selected = section == AssistantSection.Chat, onClick = { section = AssistantSection.Chat }, label = { Text("Discussion") })
                FilterChip(selected = section == AssistantSection.Routines, onClick = { section = AssistantSection.Routines }, label = { Text("Routines") })
                FilterChip(selected = section == AssistantSection.Policies, onClick = { section = AssistantSection.Policies }, label = { Text("Accords") })
            }
            state.notice?.let { msg ->
                Text(msg, color = DfColors.Warn, fontSize = 13.sp, modifier = Modifier.padding(bottom = 8.dp))
            }
            state.webhookOnce?.let { link ->
                Text(
                    "Lien affiché une seule fois. Conserve-le, il n’est pas stocké en clair.\n$link",
                    color = DfColors.Warn,
                    fontSize = 12.sp,
                    modifier = Modifier.padding(bottom = 8.dp),
                )
            }
            when {
                state.loading && state.home == null -> Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(color = DfColors.Accent)
                }
                state.error != null && state.home == null -> Box(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                    PersonaMessage(
                        Persona.Phare,
                        "Assistant injoignable",
                        state.error.orEmpty(),
                        action = "Réessayer",
                        onAction = onRetry,
                    )
                }
                section == AssistantSection.Chat -> ChatPane(state, onSend, onDecide, Modifier.weight(1f))
                section == AssistantSection.Routines -> RoutinesPane(
                    state, onSaveRoutine, onEnabled, onTrigger, onRotate, onDelete, onRuns, Modifier.weight(1f),
                )
                else -> PoliciesPane(state.home?.policies.orEmpty(), state.busy, onPolicy, onOpenMemory, Modifier.weight(1f))
            }
        }
    }
}

@Composable
private fun ChatPane(
    state: AssistantUiState,
    onSend: (String) -> Unit,
    onDecide: (String, Boolean) -> Unit,
    modifier: Modifier,
) {
    val messages = state.home?.messages.orEmpty()
    val list = rememberLazyListState()
    LaunchedEffect(messages.size, state.busy) {
        if (messages.isNotEmpty()) list.animateScrollToItem(messages.lastIndex)
    }
    var draft by rememberSaveable { mutableStateOf("") }
    Column(modifier) {
        LazyColumn(state = list, modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp), contentPadding = PaddingValues(bottom = 8.dp)) {
            if (messages.isEmpty()) {
                item {
                    Text(
                        "Aucun message. Ollama se règle dans Paramètres → Agents / LLM (adresse locale, sans clé). Les serveurs MCP se branchent puis se testent depuis le site.",
                        color = DfColors.InkMuted,
                        fontSize = 14.sp,
                    )
                }
            }
            items(messages, key = { it.id }) { message -> MessageBubble(message) }
            val pending = messages.lastOrNull()?.takeIf { it.role == "assistant" }?.let { pendingApproval(it.toolCalls) }
            if (pending != null) {
                item {
                    Surface(color = DfColors.Surface, shape = RoundedCornerShape(16.dp), modifier = Modifier.fillMaxWidth()) {
                        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text("Ton accord est nécessaire", color = DfColors.Ink, fontWeight = FontWeight.Medium)
                            Text(pending.result?.messageFr ?: "Cette action attend ton accord.", color = DfColors.InkMuted, fontSize = 14.sp)
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                Button(onClick = { pending.result?.approvalId?.let { onDecide(it, true) } }, enabled = !state.busy) { Text("Approuver") }
                                OutlinedButton(onClick = { pending.result?.approvalId?.let { onDecide(it, false) } }, enabled = !state.busy) { Text("Refuser") }
                            }
                        }
                    }
                }
            }
            if (state.busy) item { Text("L’assistant réfléchit…", color = DfColors.InkFaint, fontSize = 12.sp) }
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            OutlinedTextField(
                value = draft,
                onValueChange = { draft = it },
                modifier = Modifier.weight(1f),
                placeholder = { Text("Écris à l’assistant") },
                enabled = !state.busy,
                singleLine = true,
            )
            Button(
                onClick = {
                    val text = draft.trim()
                    if (text.isNotEmpty()) {
                        draft = ""
                        onSend(text)
                    }
                },
                enabled = !state.busy && draft.isNotBlank(),
                modifier = Modifier.padding(start = 8.dp),
            ) { Text("Envoyer") }
        }
    }
}

@Composable
private fun MessageBubble(message: AssistantMessage) {
    val mine = message.role == "user"
    Column(Modifier.fillMaxWidth(), horizontalAlignment = if (mine) Alignment.End else Alignment.Start) {
        Surface(
            color = if (mine) DfColors.Accent else DfColors.Surface,
            shape = RoundedCornerShape(16.dp),
            modifier = Modifier.fillMaxWidth(0.92f),
        ) {
            Text(
                message.content,
                color = if (mine) DfColors.OnAccent else DfColors.Ink,
                modifier = Modifier.padding(12.dp),
                fontSize = 14.sp,
            )
        }
        for (call in message.toolCalls) {
            if (call.result?.kind == "tool_approval" && call.result.needsUserAction) continue
            val summary = call.result?.summary.orEmpty()
            Text(
                "${if (call.result?.ok == false) "Échec" else "Fait"} · ${call.name}${if (summary.isBlank()) "" else " — $summary"}",
                color = DfColors.InkFaint,
                fontSize = 11.sp,
                modifier = Modifier.padding(top = 2.dp),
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
            Text(
                "Les lectures passent. Écritures, suppressions, commandes et envois attendent Approuver ou Refuser.",
                color = DfColors.InkMuted,
                fontSize = 13.sp,
            )
        }
        item { TextButton(onClick = onOpenMemory) { Text("Ouvrir la mémoire") } }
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
                OutlinedTextField(key, { key = it }, label = { Text("serveur:outil") }, modifier = Modifier.weight(1f), singleLine = true)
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

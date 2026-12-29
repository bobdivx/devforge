package app.jeser.devforge.ui.assistant

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.CallEnd
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MicOff
import androidx.compose.material.icons.filled.MoreHoriz
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.foundation.Image
import androidx.compose.foundation.text.BasicTextField
import app.jeser.devforge.data.AssistantFile
import app.jeser.devforge.data.AssistantMessage
import app.jeser.devforge.data.pendingApproval
import java.io.ByteArrayOutputStream

private enum class Sheet { Profile, Routines, Policies, Library, Rename, Search, Confirm, Share }

private val Sheet.key: String
    get() = when (this) {
        Sheet.Profile -> "profile"
        Sheet.Routines -> "routines"
        Sheet.Policies -> "policies"
        Sheet.Library -> "library"
        Sheet.Rename -> "rename"
        Sheet.Search -> "search"
        Sheet.Confirm -> "confirm"
        Sheet.Share -> "share"
    }

private val Sheet.title: String
    get() = when (this) {
        Sheet.Profile -> "Profil"
        Sheet.Routines -> "Routines"
        Sheet.Policies -> "Accords"
        Sheet.Library -> "Bibliothèque"
        Sheet.Rename -> "Renommer"
        Sheet.Search -> "Rechercher"
        Sheet.Confirm -> "Supprimer"
        Sheet.Share -> "Partager"
    }

@Composable
internal fun AssistantConversation(
    state: AssistantUiState,
    onSend: (String) -> Unit,
    onDecide: (String, Boolean) -> Unit,
    onSecret: (String, String) -> Unit = { _, _ -> },
    onUpload: (String, String, ByteArray) -> Unit,
    onRemovePending: (String) -> Unit,
    onRename: (String) -> Unit,
    onDeleteBot: () -> Unit,
    onLibrary: () -> Unit,
    onShare: () -> Unit,
    onVoiceRate: (Float) -> Unit,
    onFile: suspend (String) -> ByteArray,
    routines: @Composable () -> Unit,
    policies: @Composable () -> Unit,
    onOpenMemory: () -> Unit,
    onNewThread: () -> Unit,
    onBack: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val palette = LocalAssistantPalette.current
    val haptic = buzz(state.prefs.haptic)
    val context = LocalContext.current
    val home = state.home
    val bot = home?.bot
    var draft by remember { mutableStateOf("") }
    var plus by remember { mutableStateOf(false) }
    var more by remember { mutableStateOf(false) }
    var sheet by remember { mutableStateOf<Sheet?>(null) }
    var query by remember { mutableStateOf("") }
    var rename by remember(bot?.name) { mutableStateOf(bot?.name.orEmpty()) }
    var seenRename by remember { mutableIntStateOf(state.renameStamp) }
    LaunchedEffect(state.renameStamp) {
        if (state.renameStamp != seenRename) {
            seenRename = state.renameStamp
            if (sheet == Sheet.Rename) sheet = null
        }
    }
    LaunchedEffect(state.pane) {
        if (state.pane != AssistantPane.Chat) sheet = null
    }
    var calling by remember { mutableStateOf(false) }
    var dictate by remember { mutableStateOf(false) }
    var afterMic by remember { mutableStateOf("call") }
    var muted by remember { mutableStateOf(false) }
    var hint by remember { mutableStateOf("") }
    var rates by remember { mutableStateOf(false) }
    var level by remember { mutableFloatStateOf(0f) }
    val spoken = remember { mutableSetOf<String>() }
    val voice = remember {
        AssistantVoice(context).also { engine ->
            engine.onLevel = { level = it }
            engine.onUnavailable = { hint = "Indisponible" }
        }
    }
    DisposableEffect(voice) {
        voice.prepare()
        onDispose { voice.shutdown() }
    }
    voice.rate = state.prefs.voiceRate
    voice.muted = muted
    val sendRef = androidx.compose.runtime.rememberUpdatedState(onSend)
    voice.onFinal = onFinal@{ text ->
        if (text.isBlank()) return@onFinal
        if (dictate) {
            draft = text
            dictate = false
            voice.stopListening()
        } else if (calling) sendRef.value(text)
    }

    val camera = rememberLauncherForActivityResult(ActivityResultContracts.TakePicturePreview()) { bitmap ->
        if (bitmap == null) return@rememberLauncherForActivityResult
        val bytes = ByteArrayOutputStream().use { out ->
            bitmap.compress(Bitmap.CompressFormat.JPEG, 85, out)
            out.toByteArray()
        }
        if (bytes.size > MAX_ASSISTANT_FILE) hint = "Trop lourd" else onUpload("photo.jpg", "image/jpeg", bytes)
    }
    val askCamera = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        if (ok) camera.launch(null) else hint = "Appareil refusé"
    }
    val gallery = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        uri?.let { readAndUpload(context, it, onUpload) { hint = "Trop lourd" } }
    }
    val docs = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        uri?.let { readAndUpload(context, it, onUpload) { hint = "Trop lourd" } }
    }
    val askMic = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { ok ->
        if (!ok) {
            hint = "Micro refusé"
            return@rememberLauncherForActivityResult
        }
        if (afterMic == "dictate") {
            dictate = true
            calling = false
            voice.listen()
        } else {
            calling = true
            dictate = false
            muted = false
            home?.messages?.filter { it.role == "assistant" }?.forEach { spoken.add(it.id) }
            voice.listen()
        }
    }

    val thread = home?.messages.orEmpty()
    val searched = filterThread(thread, query)
    val list = rememberLazyListState()
    val lastId = thread.lastOrNull()?.id
    val lastLen = thread.lastOrNull()?.content?.length ?: 0
    LaunchedEffect(lastId, lastLen, state.home?.activity?.running) {
        if (thread.isNotEmpty()) list.animateScrollToItem(thread.lastIndex.coerceAtLeast(0), scrollOffset = 20_000)
    }
    var sawRunning by remember { mutableStateOf(false) }
    LaunchedEffect(home?.activity?.running, home?.messages?.lastOrNull { it.role == "assistant" }?.id) {
        if (home?.activity?.running == true) {
            sawRunning = true
        } else if (sawRunning) {
            haptic()
            sawRunning = false
        }
    }
    LaunchedEffect(calling, home?.messages?.lastOrNull { it.role == "assistant" }?.id) {
        if (!calling) return@LaunchedEffect
        val last = home?.messages?.lastOrNull { it.role == "assistant" } ?: return@LaunchedEffect
        if (!spoken.add(last.id)) return@LaunchedEffect
        voice.speak(speechText(last)) { if (calling && !muted) voice.listen() }
    }

    val pop = fadeIn(spring(dampingRatio = Spring.DampingRatioMediumBouncy, stiffness = Spring.StiffnessMedium)) +
        scaleIn(spring(dampingRatio = Spring.DampingRatioMediumBouncy), initialScale = 0.86f)

    val screen = sheet?.takeIf { assistantOverlay(it.key) == AssistantOverlay.Screen }
    Box(modifier.fillMaxSize().background(palette.bg)) {
        AnimatedContent(
            targetState = screen,
            modifier = Modifier.fillMaxSize(),
            transitionSpec = {
                slideInHorizontally(tween(280)) { it / 5 } togetherWith slideOutHorizontally(tween(280)) { -it / 8 }
            },
            label = "assistant-cover",
        ) { current ->
            if (current == null) {
                Box(Modifier.fillMaxSize()) {
                    LazyColumn(
                        state = list,
                        modifier = Modifier.fillMaxSize().padding(horizontal = 16.dp).testTag("assistant-thread"),
                        contentPadding = PaddingValues(top = threadTopClearanceDp().dp, bottom = threadBottomClearanceDp().dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        items(thread, key = { it.id }) { message ->
                            var shown by remember(message.id) { mutableStateOf(false) }
                            LaunchedEffect(message.id) { shown = true }
                            AnimatedVisibility(
                                shown,
                                enter = fadeIn(tween(280)) + slideInVertically(tween(280)) { it / 4 },
                            ) {
                                Bubble(message, onDecide, onSend, onFile, onSecret)
                            }
                        }
                        if (home?.activity?.running == true) {
                            item { Dots(Modifier.testTag("assistant-running")) }
                        }
                    }
                    EdgeFade(top = true, Modifier.align(Alignment.TopCenter).fillMaxWidth().height(threadTopClearanceDp().dp))
                    EdgeFade(top = false, Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(threadBottomFadeDp().dp))
                    Row(
                        Modifier.fillMaxWidth().padding(12.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RoundButton("Retour", onClick = onBack) {
                            androidx.compose.material3.Icon(Icons.AutoMirrored.Filled.ArrowBack, null, tint = palette.ink)
                        }
                        Pill(bot?.shape, bot?.color, bot?.name ?: "Bot")
                        RoundButton("Menu", onClick = { haptic(); more = !more; plus = false }) {
                            androidx.compose.material3.Icon(Icons.Filled.MoreHoriz, null, tint = palette.ink)
                        }
                    }
                    if (calling) {
                        VoiceBar(
                            shape = bot?.shape,
                            color = bot?.color,
                            level = level,
                            muted = muted,
                            hint = hint,
                            rates = rates,
                            rate = state.prefs.voiceRate,
                            onRates = { rates = !rates },
                            onRate = { haptic(); onVoiceRate(it); rates = false },
                            onMute = {
                                haptic()
                                val next = !muted
                                muted = next
                                if (next) voice.stopListening() else voice.listen()
                            },
                            onHang = {
                                haptic()
                                calling = false
                                rates = false
                                hint = ""
                                voice.stopListening()
                            },
                            modifier = Modifier.padding(top = 64.dp, start = 56.dp, end = 56.dp),
                        )
                    }
                    AnimatedVisibility(more, enter = pop, exit = fadeOut() + scaleOut(targetScale = 0.9f), modifier = Modifier.align(Alignment.TopEnd).padding(top = 60.dp, end = 12.dp)) {
                        Menu(Modifier.width(250.dp)) {
                            MenuItem("Voir le profil") { haptic(); more = false; sheet = Sheet.Profile }
                            MenuItem("Renommer") { haptic(); more = false; rename = bot?.name.orEmpty(); sheet = Sheet.Rename }
                            MenuItem("Rechercher dans la conversation") { haptic(); more = false; sheet = Sheet.Search }
                            MenuItem("Bibliothèque") { haptic(); more = false; onLibrary(); sheet = Sheet.Library }
                            MenuItem("Partager comme modèle…") { haptic(); more = false; onShare(); sheet = Sheet.Share }
                            if (bot?.isDefault != true) {
                                MenuItem("Supprimer", danger = true) { haptic(); more = false; sheet = Sheet.Confirm }
                            }
                        }
                    }
                    Column(Modifier.align(Alignment.BottomCenter).padding(12.dp)) {
                        if (state.pending.isNotEmpty()) {
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(bottom = 8.dp)) {
                                state.pending.forEach { file ->
                                    AssistantPill(
                                        label = file.name,
                                        background = palette.card,
                                        color = palette.ink,
                                        onClick = { onRemovePending(file.id) },
                                    )
                                }
                            }
                        }
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            RoundButton("Joindre", onClick = { haptic(); plus = !plus; more = false }) {
                                androidx.compose.material3.Icon(Icons.Filled.Add, null, tint = palette.ink)
                            }
                            Row(
                                Modifier.weight(1f).height(48.dp).clip(CircleShape).background(palette.field).padding(start = 16.dp, end = 6.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                BasicTextField(
                                    value = draft,
                                    onValueChange = { draft = it },
                                    textStyle = androidx.compose.ui.text.TextStyle(color = palette.ink, fontSize = 15.sp),
                                    modifier = Modifier.weight(1f).testTag("assistant-draft"),
                                    decorationBox = { inner ->
                                        Box(contentAlignment = Alignment.CenterStart) {
                                            if (draft.isEmpty()) Text("Demander à ${bot?.name ?: "Bot"}", color = palette.faint, fontSize = 15.sp)
                                            inner()
                                        }
                                    },
                                )
                                RoundButton("Dicter", size = 36, onClick = {
                                    haptic()
                                    afterMic = "dictate"
                                    askMic.launch(android.Manifest.permission.RECORD_AUDIO)
                                }) {
                                    androidx.compose.material3.Icon(Icons.Filled.Mic, null, tint = palette.muted, modifier = Modifier.size(18.dp))
                                }
                            }
                            val sends = composerSends(draft) || state.pending.isNotEmpty()
                            RoundButton(if (sends) "Envoyer" else "Appel", tint = Color(0xFFEC4899), onClick = {
                                haptic()
                                if (sends) {
                                    val text = draft.trim()
                                    draft = ""
                                    onSend(text)
                                } else {
                                    afterMic = "call"
                                    askMic.launch(android.Manifest.permission.RECORD_AUDIO)
                                }
                            }) {
                                androidx.compose.material3.Icon(if (sends) Icons.AutoMirrored.Filled.Send else Icons.Filled.Call, null, tint = Color.White)
                            }
                        }
                    }
                    AnimatedVisibility(plus, enter = pop, exit = fadeOut() + scaleOut(targetScale = 0.92f), modifier = Modifier.align(Alignment.BottomStart).padding(start = 12.dp, bottom = 72.dp)) {
                        Menu(Modifier.width(220.dp)) {
                            MenuItem("Photo ou vidéo") { plus = false; gallery.launch(arrayOf("image/*", "video/*")) }
                            MenuItem("Prendre la photo") { plus = false; askCamera.launch(android.Manifest.permission.CAMERA) }
                            MenuItem("Choisir un fichier") { plus = false; docs.launch(arrayOf("*/*")) }
                        }
                    }
                    state.notice?.let { note ->
                        Text(note, color = palette.muted, fontSize = 12.sp, modifier = Modifier.align(Alignment.TopCenter).padding(top = threadTopClearanceDp().dp))
                    }
                    if (hint.isNotBlank() && !calling) {
                        Text(hint, color = palette.muted, fontSize = 12.sp, modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = 72.dp))
                    }
                }
            } else {
                AssistantCover(
                    title = current.title,
                    onBack = {
                        if (current == Sheet.Search) query = ""
                        sheet = if (current == Sheet.Routines || current == Sheet.Policies) Sheet.Profile else null
                    },
                ) {
                    if (current != Sheet.Share) {
                        state.notice?.let { note ->
                            Text(note, color = palette.muted, fontSize = 12.sp, modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp))
                        }
                    }
                    when (current) {
                        Sheet.Profile -> Menu(Modifier.padding(horizontal = 4.dp, vertical = 8.dp)) {
                            MenuItem("Mémoire") { onOpenMemory() }
                            MenuItem("Routines") { sheet = Sheet.Routines }
                            MenuItem("Accords") { sheet = Sheet.Policies }
                            MenuItem("Nouveau") { onNewThread(); sheet = null }
                        }
                        Sheet.Routines -> Box(Modifier.weight(1f).padding(horizontal = 4.dp)) { routines() }
                        Sheet.Policies -> Box(Modifier.weight(1f).padding(horizontal = 4.dp)) { policies() }
                        Sheet.Library -> Column(
                            Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = 4.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            if (state.library.isEmpty()) Text("Vide", color = palette.muted)
                            state.library.forEach { file -> FileRow(file, onFile) }
                        }
                        Sheet.Search -> {
                            BasicTextField(
                                value = query,
                                onValueChange = { query = it },
                                textStyle = androidx.compose.ui.text.TextStyle(color = palette.ink, fontSize = 14.sp),
                                modifier = Modifier.padding(horizontal = 4.dp).fillMaxWidth().clip(CircleShape).background(palette.card).padding(horizontal = 20.dp, vertical = 14.dp).testTag("assistant-search"),
                                decorationBox = { inner ->
                                    Box(contentAlignment = Alignment.CenterStart) {
                                        if (query.isEmpty()) Text("Rechercher", color = palette.faint, fontSize = 14.sp)
                                        inner()
                                    }
                                },
                            )
                            LazyColumn(
                                Modifier.weight(1f).padding(horizontal = 4.dp),
                                contentPadding = PaddingValues(top = 12.dp, bottom = 24.dp),
                                verticalArrangement = Arrangement.spacedBy(10.dp),
                            ) {
                                items(searched, key = { it.id }) { message -> Bubble(message, onDecide, onSend, onFile, onSecret) }
                                if (searched.isEmpty()) {
                                    item { Text("Aucun message", color = palette.muted, modifier = Modifier.padding(top = 8.dp)) }
                                }
                            }
                        }
                        Sheet.Share -> Column(Modifier.padding(horizontal = 4.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                            val line = when (state.notice) {
                                null, "" -> "Copie du modèle…"
                                "Copié" -> "Le modèle est dans le presse-papiers."
                                else -> state.notice.orEmpty()
                            }
                            Text(line, color = palette.ink)
                            AssistantPill(
                                label = "Fermer",
                                background = palette.field,
                                color = palette.ink,
                                onClick = { sheet = null },
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                        else -> Unit
                    }
                }
            }
        }
        if (assistantOverlay(sheet?.key) == AssistantOverlay.Modal) {
            AssistantModal(onDismiss = { sheet = null }) {
                when (sheet) {
                    Sheet.Confirm -> {
                        Text("Supprimer ${bot?.name.orEmpty()} ?", color = palette.ink, fontWeight = FontWeight.Medium)
                        state.notice?.let { Text(it, color = palette.muted, fontSize = 13.sp) }
                        AssistantPill(
                            label = if (state.busy) "Suppression…" else "Supprimer",
                            background = Color(0xFFEF4444),
                            color = Color.White,
                            onClick = onDeleteBot,
                            modifier = Modifier.fillMaxWidth(),
                            enabled = !state.busy,
                        )
                        AssistantPill(
                            label = "Annuler",
                            background = palette.field,
                            color = palette.ink,
                            onClick = { sheet = null },
                            modifier = Modifier.fillMaxWidth(),
                            enabled = !state.busy,
                        )
                    }
                    Sheet.Rename -> {
                        Text("Renommer", color = palette.ink, fontWeight = FontWeight.Medium)
                        BasicTextField(
                            value = rename,
                            onValueChange = { rename = it.take(32) },
                            textStyle = androidx.compose.ui.text.TextStyle(color = palette.ink),
                            modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(palette.field).padding(horizontal = 20.dp, vertical = 14.dp).testTag("assistant-rename"),
                        )
                        state.notice?.let { Text(it, color = palette.muted, fontSize = 13.sp) }
                        AssistantPill(
                            label = if (state.busy) "Enregistrement…" else "OK",
                            background = Color(0xFFE4E4E7),
                            color = Color(0xFF18181B),
                            onClick = { onRename(rename.trim()) },
                            modifier = Modifier.fillMaxWidth(),
                            enabled = !state.busy && rename.trim().isNotEmpty(),
                        )
                        AssistantPill(
                            label = "Annuler",
                            background = palette.field,
                            color = palette.ink,
                            onClick = { sheet = null },
                            modifier = Modifier.fillMaxWidth(),
                            enabled = !state.busy,
                        )
                    }
                    else -> Unit
                }
            }
        }
    }
}

@Composable
private fun AssistantCover(
    title: String,
    onBack: () -> Unit,
    content: @Composable ColumnScope.() -> Unit,
) {
    val palette = LocalAssistantPalette.current
    Column(
        Modifier
            .fillMaxSize()
            .background(palette.bg)
            .statusBarsPadding()
            .navigationBarsPadding()
            .padding(horizontal = 12.dp)
            .testTag("assistant-cover"),
    ) {
        Row(Modifier.fillMaxWidth().padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            RoundButton("Fermer", onClick = onBack) {
                androidx.compose.material3.Icon(Icons.AutoMirrored.Filled.ArrowBack, null, tint = palette.ink)
            }
            Text(title, color = palette.ink, fontWeight = FontWeight.Medium, modifier = Modifier.padding(start = 8.dp))
        }
        content()
    }
}

@Composable
private fun AssistantModal(onDismiss: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    val palette = LocalAssistantPalette.current
    val scrim = remember { MutableInteractionSource() }
    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = false,
            dismissOnClickOutside = false,
        ),
    ) {
        Box(Modifier.fillMaxSize().testTag("assistant-modal")) {
            Box(
                Modifier
                    .fillMaxSize()
                    .background(Color(0xFF000000))
                    .clickable(interactionSource = scrim, indication = null, onClick = onDismiss),
            )
            Box(
                Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding().imePadding(),
                contentAlignment = Alignment.Center,
            ) {
                Column(
                    Modifier
                        .padding(horizontal = 24.dp)
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(28.dp))
                        .background(palette.card)
                        .padding(20.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    content = content,
                )
            }
        }
    }
}

@Composable
private fun EdgeFade(top: Boolean, modifier: Modifier = Modifier) {
    val palette = LocalAssistantPalette.current
    val brush = if (top) {
        Brush.verticalGradient(0f to palette.bg, 0.62f to palette.bg, 1f to Color.Transparent)
    } else {
        Brush.verticalGradient(
            0f to Color.Transparent,
            0.55f to palette.bg.copy(alpha = 0.55f),
            0.82f to palette.bg,
            1f to palette.bg,
        )
    }
    Box(modifier.background(brush).testTag(if (top) "assistant-fade-top" else "assistant-fade-bottom"))
}

private fun readAndUpload(context: android.content.Context, uri: Uri, onUpload: (String, String, ByteArray) -> Unit, onHeavy: () -> Unit) {
    val name = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
        if (cursor.moveToFirst()) cursor.getString(0) else null
    } ?: "fichier"
    val mime = context.contentResolver.getType(uri) ?: "application/octet-stream"
    val bytes = context.contentResolver.openInputStream(uri)?.use { it.readBytes() } ?: return
    if (bytes.size > MAX_ASSISTANT_FILE) onHeavy() else onUpload(name, mime, bytes)
}

@Composable
private fun Bubble(message: AssistantMessage, onDecide: (String, Boolean) -> Unit, onChoose: (String) -> Unit, onFile: suspend (String) -> ByteArray, onSecret: (String, String) -> Unit = { _, _ -> }) {
    val palette = LocalAssistantPalette.current
    val mine = message.role == "user"
    val pending = if (!mine) pendingApproval(message.toolCalls) else null
    val choice = message.cards.firstOrNull { it.kind == "choice" && it.options.size >= 2 }
    val connect = message.cards.firstOrNull { it.kind == "connect_mcp" }
    val secret = message.cards.firstOrNull { it.kind == "mcp_secret" && it.ticket.isNotBlank() }
    Column(Modifier.fillMaxWidth(), horizontalAlignment = if (mine) Alignment.End else Alignment.Start) {
        if (message.content.isNotBlank() || message.attachments.isNotEmpty()) {
            Column(
                Modifier.fillMaxWidth(0.92f).clip(RoundedCornerShape(18.dp)).background(if (mine) Color(0xFFE4E4E7) else palette.card).padding(12.dp),
            ) {
                if (message.content.isNotBlank()) {
                    AssistantMarkdown(message.content, if (mine) Color(0xFF18181B) else palette.ink)
                }
                message.attachments.forEach { file -> FileRow(file, onFile) }
            }
        }
        if (secret != null) {
            var token by remember(secret.ticket) { mutableStateOf("") }
            var saved by remember(secret.ticket) { mutableStateOf(false) }
            Column(Modifier.padding(top = 8.dp).fillMaxWidth(0.92f).clip(RoundedCornerShape(18.dp)).background(palette.card).padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(secret.label.ifBlank { "Saisir le secret" }, color = palette.ink, fontSize = 15.sp)
                Text("Le secret n’entre pas dans la conversation.", color = palette.muted, fontSize = 14.sp)
                if (saved) {
                    Text("Connecteur enregistré.", color = palette.ink, fontSize = 14.sp)
                } else {
                    OutlinedTextField(token, { token = it }, label = { Text("Secret") }, visualTransformation = androidx.compose.ui.text.input.PasswordVisualTransformation(), modifier = Modifier.fillMaxWidth())
                    Text("Enregistrer le secret", color = palette.ink, modifier = Modifier.clip(RoundedCornerShape(12.dp)).background(palette.field).clickable {
                        if (token.isNotBlank()) {
                            onSecret(secret.ticket, token)
                            token = ""
                            saved = true
                        }
                    }.padding(10.dp))
                }
            }
        }
        if (connect != null) {
            val title = connect.label.ifBlank { if (connect.service.isBlank()) "Connecter le service" else "Connecter ${connect.service}" }
            Column(Modifier.padding(top = 8.dp).fillMaxWidth(0.92f).clip(RoundedCornerShape(18.dp)).background(palette.card).padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(if (connect.service.isBlank()) "Connecteur manquant" else "${connect.service} n’est pas encore connecté", color = palette.ink, fontSize = 15.sp)
                Text("Ouvre MCP dans DevForge web pour relier ce service, puis reviens ici.", color = palette.muted, fontSize = 14.sp)
                Text(title, color = palette.ink, fontSize = 14.sp, modifier = Modifier.clip(RoundedCornerShape(12.dp)).background(palette.field).padding(10.dp))
            }
        }
        if (choice != null) {
            Column(Modifier.padding(top = 8.dp).fillMaxWidth(0.92f).clip(RoundedCornerShape(18.dp)).background(palette.card).padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(choice.prompt, color = palette.ink, fontSize = 15.sp)
                choice.options.forEach { option ->
                    Row(
                        Modifier.clip(RoundedCornerShape(12.dp)).background(palette.field).clickable { onChoose(option.label) }.padding(10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(option.label.take(1), color = Color.White, fontSize = 12.sp, modifier = Modifier.size(24.dp).clip(RoundedCornerShape(6.dp)).background(Color(0xFFEC4899)).padding(4.dp))
                        Text(option.label, color = palette.ink, fontSize = 14.sp, modifier = Modifier.padding(start = 8.dp))
                    }
                }
            }
        }
        if (pending != null) {
            Column(Modifier.padding(top = 8.dp).fillMaxWidth(0.92f).clip(RoundedCornerShape(18.dp)).background(palette.card).padding(12.dp)) {
                Text("Ton accord est nécessaire", color = palette.ink, fontWeight = FontWeight.Medium, fontSize = 14.sp)
                Text(pending.result?.messageFr.orEmpty(), color = palette.muted, fontSize = 14.sp, modifier = Modifier.padding(top = 4.dp))
                Row(Modifier.padding(top = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    AssistantPill(
                        label = "Approuver",
                        background = Color(0xFFE4E4E7),
                        color = Color(0xFF18181B),
                        onClick = { pending.result?.approvalId?.let { onDecide(it, true) } },
                    )
                    AssistantPill(
                        label = "Refuser",
                        background = palette.field,
                        color = palette.ink,
                        onClick = { pending.result?.approvalId?.let { onDecide(it, false) } },
                    )
                }
            }
        }
    }
}

@Composable
private fun AssistantMarkdown(text: String, color: Color) {
    val blocks = remember(text) { parseAssistantMarkdown(text) }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        for (block in blocks) {
            when (block) {
                is MdBlock.Code -> Text(block.text, color = color, fontFamily = FontFamily.Monospace, fontSize = 13.sp)
                is MdBlock.Bullet -> Text(mdText("• ", block.spans, color), color = color, fontSize = 15.sp)
                is MdBlock.Numbered -> Text(mdText("${block.n}. ", block.spans, color), color = color, fontSize = 15.sp)
                is MdBlock.Paragraph -> Text(mdText("", block.spans, color), color = color, fontSize = 15.sp)
            }
        }
    }
}

private fun mdText(prefix: String, spans: List<MdSpan>, color: Color) = buildAnnotatedString {
    if (prefix.isNotEmpty()) append(prefix)
    for (span in spans) {
        when (span) {
            is MdSpan.Plain -> append(span.text)
            is MdSpan.Bold -> withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { append(span.text) }
            is MdSpan.Italic -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { append(span.text) }
            is MdSpan.Code -> withStyle(SpanStyle(fontFamily = FontFamily.Monospace)) { append(span.text) }
            is MdSpan.Link -> withLink(LinkAnnotation.Url(span.url)) {
                withStyle(SpanStyle(color = color, textDecoration = TextDecoration.Underline)) { append(span.label) }
            }
        }
    }
}

@Composable
private fun FileRow(file: AssistantFile, onFile: suspend (String) -> ByteArray) {
    val palette = LocalAssistantPalette.current
    var bitmap by remember(file.id) { mutableStateOf<Bitmap?>(null) }
    LaunchedEffect(file.id) {
        if (!file.mime.startsWith("image/") || file.id.isBlank()) return@LaunchedEffect
        val bytes = runCatching { onFile(file.id) }.getOrNull() ?: return@LaunchedEffect
        bitmap = BitmapFactory.decodeByteArray(bytes, 0, bytes.size)
    }
    if (bitmap != null) {
        Image(bitmap!!.asImageBitmap(), file.name, modifier = Modifier.padding(top = 8.dp).height(140.dp).clip(RoundedCornerShape(12.dp)), contentScale = ContentScale.Crop)
    } else {
        Text(file.name, color = palette.muted, fontSize = 12.sp, modifier = Modifier.padding(top = 4.dp))
    }
}

@Composable
private fun VoiceBar(
    shape: String?,
    color: String?,
    level: Float,
    muted: Boolean,
    hint: String,
    rates: Boolean,
    rate: Float,
    onRates: () -> Unit,
    onRate: (Float) -> Unit,
    onMute: () -> Unit,
    onHang: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val palette = LocalAssistantPalette.current
    val pulse by rememberInfiniteTransition(label = "wave").animateFloat(
        initialValue = 0.35f,
        targetValue = 1f,
        animationSpec = infiniteRepeatable(tween(700), RepeatMode.Reverse),
        label = "pulse",
    )
    Column(modifier) {
        Row(
            Modifier.fillMaxWidth().clip(CircleShape).background(palette.card).padding(horizontal = 10.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            if (shape != null && color != null) BotGlyph(shape, color, 28.dp)
            Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(3.dp), verticalAlignment = Alignment.CenterVertically) {
                repeat(4) { index ->
                    val scale = if (muted) 0.3f else (0.3f + level * 0.7f) * if ((index % 2) == 0) pulse else (1.15f - pulse)
                    Box(Modifier.width(3.dp).height(16.dp).graphicsLayer { scaleY = scale.coerceIn(0.25f, 1f) }.background(palette.ink, CircleShape))
                }
            }
            if (hint.isNotBlank()) Text(hint, color = palette.muted, fontSize = 11.sp)
            RoundButton("Réglages vocaux", size = 36, onClick = onRates) {
                androidx.compose.material3.Icon(Icons.Filled.Settings, null, tint = palette.ink, modifier = Modifier.size(16.dp))
            }
            RoundButton("Muet", size = 36, onClick = onMute) {
                androidx.compose.material3.Icon(if (muted) Icons.Filled.MicOff else Icons.Filled.Mic, null, tint = palette.ink, modifier = Modifier.size(16.dp))
            }
            RoundButton("Raccrocher", size = 40, tint = Color(0xFFEF4444), onClick = onHang) {
                androidx.compose.material3.Icon(Icons.Filled.CallEnd, null, tint = Color.White, modifier = Modifier.size(18.dp))
            }
        }
        if (rates) {
            Row(Modifier.padding(top = 8.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                listOf(0.85f to "Lent", 1f to "Normal", 1.15f to "Rapide").forEach { (value, label) ->
                    AssistantPill(
                        label = label,
                        background = if (rate == value) Color(0xFFE4E4E7) else palette.field,
                        color = if (rate == value) Color(0xFF18181B) else palette.ink,
                        onClick = { onRate(value) },
                    )
                }
            }
        }
    }
}

@Composable
private fun Pill(shape: String?, color: String?, name: String) {
    val palette = LocalAssistantPalette.current
    Row(
        Modifier.clip(CircleShape).background(palette.field).padding(horizontal = 10.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (shape != null && color != null) BotGlyph(shape, color, 28.dp)
        Text(name, color = palette.ink, fontSize = 14.sp, fontWeight = FontWeight.Medium, modifier = Modifier.padding(start = 6.dp))
    }
}

@Composable
private fun RoundButton(label: String, size: Int = 44, tint: Color? = null, onClick: () -> Unit, content: @Composable () -> Unit) {
    val palette = LocalAssistantPalette.current
    Box(
        Modifier.size(size.dp).clip(CircleShape).background(tint ?: palette.field).clickable(onClick = onClick).testTag("assistant-$label"),
        contentAlignment = Alignment.Center,
    ) { content() }
}

@Composable
private fun Menu(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    val palette = LocalAssistantPalette.current
    Column(modifier.clip(RoundedCornerShape(20.dp)).background(palette.card).padding(vertical = 4.dp)) { content() }
}

@Composable
private fun MenuItem(label: String, danger: Boolean = false, onClick: () -> Unit) {
    val palette = LocalAssistantPalette.current
    Text(
        label,
        color = if (danger) Color(0xFFF87171) else palette.ink,
        fontSize = 15.sp,
        modifier = Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 12.dp).testTag("menu-$label"),
    )
}

@Composable
private fun Dots(modifier: Modifier = Modifier) {
    val palette = LocalAssistantPalette.current
    val transition = rememberInfiniteTransition(label = "dots")
    val alpha by transition.animateFloat(0.25f, 1f, infiniteRepeatable(tween(700), RepeatMode.Reverse), label = "a")
    Row(modifier.clip(RoundedCornerShape(16.dp)).background(palette.card).padding(horizontal = 14.dp, vertical = 12.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        repeat(3) {
            Box(Modifier.size(6.dp).graphicsLayer { this.alpha = alpha }.background(palette.muted, CircleShape))
        }
    }
}

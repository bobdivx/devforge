package app.jeser.devforge.ui.skills

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.jeser.devforge.data.SkillItem
import app.jeser.devforge.ui.theme.DfColors

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SkillsScreen(state: SkillsUiState, onBack: () -> Unit, vm: SkillsViewModel) {
    val snackbar = remember { SnackbarHostState() }
    var name by remember { mutableStateOf("") }
    var description by remember { mutableStateOf("") }
    var body by remember { mutableStateOf("") }
    LaunchedEffect(state.notice) {
        state.notice?.let { snackbar.showSnackbar(it); vm.noticeShown() }
    }
    LaunchedEffect(state.opened) {
        state.opened?.let {
            name = it.name
            description = it.description
            body = it.body.orEmpty()
        }
    }
    Scaffold(
        containerColor = DfColors.Bg,
        topBar = {
            TopAppBar(
                title = { Text("Skills") },
                navigationIcon = {
                    IconButton(onClick = onBack, modifier = Modifier.size(48.dp)) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Retour aux réglages")
                    }
                },
                colors = TopAppBarDefaults.topAppBarColors(containerColor = DfColors.Bg),
            )
        },
        snackbarHost = { SnackbarHost(snackbar) },
        contentWindowInsets = WindowInsets(0, 0, 0, 0),
    ) { padding ->
        LazyColumn(
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = padding.calculateTopPadding() + 4.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
            modifier = Modifier.fillMaxSize(),
        ) {
            item {
                Text(
                    "Consignes réutilisables. Les agents ne chargent le texte que si la tâche en a besoin. Un skill est non fiable et ne saute aucune confirmation.",
                    color = DfColors.InkMuted,
                    fontSize = 13.sp,
                )
            }
            if (state.loading) {
                item { CircularProgressIndicator(Modifier.padding(12.dp)) }
            }
            state.error?.let { err -> item { Text(err, color = DfColors.Warn) } }
            items(state.pending, key = { it.id }) { pending ->
                Column(Modifier.fillMaxWidth().padding(vertical = 4.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Text("Demande d’un agent", color = DfColors.InkMuted, fontSize = 12.sp)
                    Text(pending.summary)
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(onClick = { vm.decide(pending.id, true) }, enabled = state.busy == null) { Text("Approuver") }
                        OutlinedButton(onClick = { vm.decide(pending.id, false) }, enabled = state.busy == null) { Text("Refuser") }
                    }
                }
            }
            item {
                Text("Ajouter ou modifier", fontSize = 14.sp)
                OutlinedTextField(name, { name = it }, label = { Text("Nom") }, modifier = Modifier.fillMaxWidth())
                OutlinedTextField(description, { description = it }, label = { Text("Description") }, modifier = Modifier.fillMaxWidth())
                OutlinedTextField(body, { body = it }, label = { Text("Consignes") }, modifier = Modifier.fillMaxWidth().heightIn(min = 96.dp))
                Button(
                    onClick = { vm.save(name.trim(), description.trim(), body.trim(), state.opened?.id, state.opened?.projectUuid) },
                    enabled = state.busy == null && name.isNotBlank() && body.isNotBlank(),
                    modifier = Modifier.padding(top = 8.dp),
                ) { Text(if (state.opened == null) "Ajouter" else "Enregistrer") }
            }
            items(state.items, key = { "${it.scope}-${it.id}" }) { item ->
                SkillRow(item, onOpen = { vm.open(item) }, onRemove = { vm.remove(item) })
            }
        }
    }
}

@Composable
private fun SkillRow(item: SkillItem, onOpen: () -> Unit, onRemove: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        Text(item.name.ifBlank { item.id })
        Text(
            if (item.scope == "project") "Projet ${item.projectUuid.orEmpty()}" else "Compte",
            color = DfColors.InkMuted,
            fontSize = 12.sp,
        )
        Text(item.description, color = DfColors.InkMuted, fontSize = 13.sp)
        Row(verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = onOpen) { Text("Ouvrir") }
            TextButton(onClick = onRemove) { Text("Retirer") }
        }
    }
}

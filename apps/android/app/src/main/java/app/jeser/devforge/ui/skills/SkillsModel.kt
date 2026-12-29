package app.jeser.devforge.ui.skills

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import app.jeser.devforge.AppGraph
import app.jeser.devforge.data.SkillItem
import app.jeser.devforge.data.SkillPending
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class SkillsUiState(
    val items: List<SkillItem> = emptyList(),
    val pending: List<SkillPending> = emptyList(),
    val loading: Boolean = true,
    val error: String? = null,
    val busy: String? = null,
    val notice: String? = null,
    val opened: SkillItem? = null,
)

class SkillsViewModel(private val graph: AppGraph) : ViewModel() {
    private val _state = MutableStateFlow(SkillsUiState())
    val state: StateFlow<SkillsUiState> = _state

    fun load() {
        _state.update { it.copy(loading = it.items.isEmpty(), error = null) }
        viewModelScope.launch {
            runCatching { graph.api.skills() }
                .onSuccess { list ->
                    _state.update { it.copy(items = list.skills, pending = list.pending, loading = false) }
                }
                .onFailure { e ->
                    _state.update { it.copy(loading = false, error = e.message ?: "Instance injoignable") }
                }
        }
    }

    fun open(item: SkillItem) {
        viewModelScope.launch {
            runCatching { graph.api.skill(item.id, item.projectUuid) }
                .onSuccess { full -> _state.update { it.copy(opened = full) } }
                .onFailure { e -> _state.update { it.copy(notice = e.message ?: "Lecture impossible") } }
        }
    }

    fun close() = _state.update { it.copy(opened = null) }

    fun save(name: String, description: String, body: String, id: String?, projectUuid: String?) {
        _state.update { it.copy(busy = id ?: "new") }
        viewModelScope.launch {
            runCatching { graph.api.saveSkill(name, description, body, id, projectUuid) }
                .onSuccess {
                    _state.update { it.copy(busy = null, notice = "Skill enregistré", opened = null) }
                    load()
                }
                .onFailure { e -> _state.update { it.copy(busy = null, notice = e.message ?: "Enregistrement impossible") } }
        }
    }

    fun remove(item: SkillItem) {
        _state.update { it.copy(busy = item.id) }
        viewModelScope.launch {
            runCatching { graph.api.deleteSkill(item.id, item.projectUuid) }
                .onSuccess {
                    _state.update { it.copy(busy = null, notice = "Skill retiré", opened = null) }
                    load()
                }
                .onFailure { e -> _state.update { it.copy(busy = null, notice = e.message ?: "Suppression impossible") } }
        }
    }

    fun decide(id: String, approve: Boolean) {
        _state.update { it.copy(busy = id) }
        viewModelScope.launch {
            runCatching { graph.api.decideSkill(id, approve) }
                .onSuccess {
                    _state.update { it.copy(busy = null, notice = if (approve) "Skill validé" else "Demande refusée") }
                    load()
                }
                .onFailure { e -> _state.update { it.copy(busy = null, notice = e.message ?: "Décision impossible") } }
        }
    }

    fun noticeShown() = _state.update { it.copy(notice = null) }
}

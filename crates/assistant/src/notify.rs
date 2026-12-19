//! Notifications discrètes : on alerte seulement si c'est bloqué, si le statut change,
//! ou si une décision est nécessaire. Un succès qui se répète reste silencieux.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlertKind {
    /// Échec, blocage, ou passage vers un échec.
    Blocked,
    /// Le statut n'est plus le même (retour à la normale, autre issue).
    StatusChanged,
    /// L'assistant attend un accord.
    Decision,
}

impl AlertKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AlertKind::Blocked => "blocked",
            AlertKind::StatusChanged => "status_changed",
            AlertKind::Decision => "decision",
        }
    }
}

/// `previous` est le dernier statut connu (`None` = jamais exécutée).
/// `ok` au premier passage ne prévient pas. Un échec répété non plus :
/// l'historique garde la trace, la notification ne se répète pas.
pub fn alert_reason(previous: Option<&str>, next: &str) -> Option<AlertKind> {
    let next = next.trim();
    if next.is_empty() {
        return None;
    }
    if next == "needs_decision" {
        return Some(AlertKind::Decision);
    }
    let prev = previous.map(str::trim).filter(|s| !s.is_empty());
    match prev {
        None if next == "ok" => None,
        Some(p) if p == next => None,
        _ if next == "failed" || next == "blocked" => Some(AlertKind::Blocked),
        _ => Some(AlertKind::StatusChanged),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_when_nothing_new() {
        assert_eq!(alert_reason(None, "ok"), None);
        assert_eq!(alert_reason(Some("ok"), "ok"), None);
        assert_eq!(alert_reason(Some("failed"), "failed"), None);
        assert_eq!(alert_reason(Some(""), "ok"), None);
    }

    #[test]
    fn alerts_on_block_change_or_decision() {
        assert_eq!(alert_reason(None, "failed"), Some(AlertKind::Blocked));
        assert_eq!(alert_reason(Some("ok"), "failed"), Some(AlertKind::Blocked));
        assert_eq!(
            alert_reason(Some("failed"), "ok"),
            Some(AlertKind::StatusChanged)
        );
        assert_eq!(
            alert_reason(Some("ok"), "needs_decision"),
            Some(AlertKind::Decision)
        );
        assert_eq!(
            alert_reason(Some("needs_decision"), "needs_decision"),
            Some(AlertKind::Decision)
        );
    }
}

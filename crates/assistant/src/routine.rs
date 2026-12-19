//! Routines : expression cron, jeton de webhook (jamais stocké en clair ici) et échéance.

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

/// Écart minimal entre deux déclenchements planifiés.
pub const MIN_INTERVAL_MINUTES: i64 = 5;

#[derive(Debug, Clone)]
pub struct RoutineDraft {
    pub name: String,
    pub prompt: String,
    pub cron: String,
    pub timezone: String,
}

/// Valide un brouillon. Les messages sont en français.
pub fn validate_routine(draft: &RoutineDraft) -> Result<(), String> {
    let name = draft.name.trim();
    if name.is_empty() || name.chars().count() > 80 {
        return Err("Donne un nom de routine (80 caractères au plus).".into());
    }
    let prompt = draft.prompt.trim();
    if prompt.is_empty() || prompt.chars().count() > 4000 {
        return Err("Le prompt de la routine est vide ou trop long.".into());
    }
    let cron = draft.cron.trim();
    devforge_cron::validate_cron_expression(cron)?;
    if !devforge_cron::is_five_fields(cron) && cron.split_whitespace().count() != 6 {
        return Err("L'horaire doit être une expression cron (5 champs).".into());
    }
    match devforge_cron::min_interval_minutes(cron) {
        Some(m) if m >= MIN_INTERVAL_MINUTES => {}
        Some(_) => {
            return Err(format!(
                "L'horaire est trop serré : au moins {MIN_INTERVAL_MINUTES} minutes entre deux passages."
            ));
        }
        None => return Err("Impossible de calculer l'horaire.".into()),
    }
    let tz = draft.timezone.trim();
    if !tz.is_empty() && !devforge_cron::timezone_is_known(tz) {
        return Err("Fuseau horaire inconnu. Exemple : Europe/Paris.".into());
    }
    Ok(())
}

/// La routine doit-elle partir maintenant ?
pub fn due(next_run_at: Option<&str>, now: DateTime<Utc>) -> bool {
    match next_run_at.map(str::trim).filter(|s| !s.is_empty()) {
        None => true,
        Some(raw) => match DateTime::parse_from_rfc3339(raw) {
            Ok(dt) => dt.with_timezone(&Utc) <= now,
            Err(_) => true,
        },
    }
}

/// Jeton de webhook (affiché une fois). 32 octets hex.
pub fn new_webhook_token() -> String {
    uuid::Uuid::new_v4().simple().to_string() + &uuid::Uuid::new_v4().simple().to_string()
}

/// Empreinte stockée. Le jeton en clair n'est pas conservé.
pub fn token_hash(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"devforge-assistant-hook-v1");
    hasher.update(token.trim().as_bytes());
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok_draft() -> RoutineDraft {
        RoutineDraft {
            name: "Veille".into(),
            prompt: "Dis-moi si quelque chose bloque.".into(),
            cron: "0 8 * * *".into(),
            timezone: "Europe/Paris".into(),
        }
    }

    #[test]
    fn accepts_daily_and_rejects_too_fast() {
        assert!(validate_routine(&ok_draft()).is_ok());
        let mut fast = ok_draft();
        fast.cron = "* * * * *".into();
        assert!(validate_routine(&fast).unwrap_err().contains("trop serré"));
        let mut bad = ok_draft();
        bad.cron = "pas un cron".into();
        assert!(validate_routine(&bad).is_err());
        let mut tz = ok_draft();
        tz.timezone = "Mars/Olympus".into();
        assert!(validate_routine(&tz).unwrap_err().contains("Fuseau"));
    }

    #[test]
    fn token_hash_is_stable_and_hides_the_token() {
        let token = new_webhook_token();
        assert_eq!(token_hash(&token), token_hash(&format!("  {token}  ")));
        assert_ne!(token_hash(&token), token);
        assert_ne!(token_hash("a"), token_hash("b"));
        assert!(token.len() >= 32);
    }

    #[test]
    fn due_when_missing_or_past() {
        let now = Utc::now();
        assert!(due(None, now));
        assert!(due(Some(""), now));
        assert!(due(Some("pas une date"), now));
        let past = (now - chrono::Duration::minutes(1)).to_rfc3339();
        let future = (now + chrono::Duration::hours(2)).to_rfc3339();
        assert!(due(Some(&past), now));
        assert!(!due(Some(&future), now));
    }
}

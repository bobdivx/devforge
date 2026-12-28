use std::path::{Component, Path, PathBuf};

/// Dossiers autorisés, déjà canonisés.
#[derive(Debug, Clone)]
pub struct Jail {
    roots: Vec<PathBuf>,
}

impl Jail {
    pub fn new(roots: &[PathBuf]) -> Result<Self, String> {
        if roots.is_empty() {
            return Err("Aucun dossier autorisé.".into());
        }
        let mut canon = Vec::new();
        for root in roots {
            if !root.is_absolute() {
                return Err(format!(
                    "Le dossier autorisé doit être absolu : {}",
                    root.display()
                ));
            }
            let resolved = std::fs::canonicalize(root).map_err(|e| {
                format!("Dossier autorisé introuvable ({}) : {e}", root.display())
            })?;
            if !resolved.is_dir() {
                return Err(format!(
                    "Le dossier autorisé n'est pas un répertoire : {}",
                    root.display()
                ));
            }
            canon.push(resolved);
        }
        Ok(Self { roots: canon })
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Chemin existant, liens symboliques résolus, obligatoirement sous une racine.
    pub fn existing(&self, raw: &str) -> Result<PathBuf, String> {
        let path = self.lexical(raw)?;
        let resolved = std::fs::canonicalize(&path)
            .map_err(|_| format!("Chemin introuvable : {}", path.display()))?;
        self.ensure_inside(&resolved)?;
        Ok(resolved)
    }

    /// Chemin à créer : le parent doit exister et rester dans une racine.
    /// Le dernier segment ne doit pas être un lien qui sort de la racine.
    pub fn creatable(&self, raw: &str) -> Result<PathBuf, String> {
        let path = self.lexical(raw)?;
        if path.exists() {
            let resolved = std::fs::canonicalize(&path)
                .map_err(|e| format!("Chemin illisible ({}) : {e}", path.display()))?;
            self.ensure_inside(&resolved)?;
            return Ok(resolved);
        }
        let parent = path
            .parent()
            .ok_or_else(|| "Chemin sans dossier parent.".to_string())?;
        let parent_resolved = std::fs::canonicalize(parent).map_err(|_| {
            format!(
                "Le dossier parent n'existe pas : {}. Crée-le d'abord.",
                parent.display()
            )
        })?;
        self.ensure_inside(&parent_resolved)?;
        let name = path
            .file_name()
            .ok_or_else(|| "Nom de fichier manquant.".to_string())?;
        if name == ".." || name == "." {
            return Err("Nom de fichier invalide.".into());
        }
        Ok(parent_resolved.join(name))
    }

    pub fn workdir(&self, raw: &str) -> Result<PathBuf, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(self.roots[0].clone());
        }
        let dir = self.existing(trimmed)?;
        if !dir.is_dir() {
            return Err(format!("Le dossier de travail n'existe pas : {trimmed}"));
        }
        Ok(dir)
    }

    fn lexical(&self, raw: &str) -> Result<PathBuf, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("Chemin vide.".into());
        }
        let path = Path::new(trimmed);
        if !path.is_absolute() {
            return Err("Le chemin doit être absolu.".into());
        }
        if path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err("Le chemin ne doit pas contenir « .. ».".into());
        }
        Ok(path.to_path_buf())
    }

    fn ensure_inside(&self, resolved: &Path) -> Result<(), String> {
        if self.roots.iter().any(|root| resolved.starts_with(root)) {
            Ok(())
        } else {
            Err(format!(
                "Chemin hors des dossiers autorisés : {}",
                resolved.display()
            ))
        }
    }

    pub fn is_root(&self, resolved: &Path) -> bool {
        self.roots.iter().any(|root| root == resolved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn jail_in(dir: &Path) -> Jail {
        Jail::new(&[dir.to_path_buf()]).unwrap()
    }

    #[test]
    fn rejects_parent_escape_and_outside_paths() {
        let tmp = tempfile_dir();
        let jail = jail_in(&tmp);
        let outside = tmp.parent().unwrap().join("secret-outside");
        fs::write(&outside, "nope").unwrap();
        let err = jail.existing(outside.to_str().unwrap()).unwrap_err();
        assert!(err.contains("hors des dossiers"), "{err}");
        let sneaky = format!("{}/../secret-outside", tmp.display());
        let err = jail.existing(&sneaky).unwrap_err();
        assert!(err.contains(".."), "{err}");
        let _ = fs::remove_file(outside);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rejects_symlink_that_leaves_the_root() {
        let tmp = tempfile_dir();
        let outside = tmp.parent().unwrap().join(format!(
            "devforge-host-outside-{}",
            std::process::id()
        ));
        fs::write(&outside, "secret").unwrap();
        let link = tmp.join("escape");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let jail = jail_in(&tmp);
        let err = jail.existing(link.to_str().unwrap()).unwrap_err();
        assert!(err.contains("hors des dossiers"), "{err}");
        let _ = fs::remove_file(outside);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn accepts_a_file_inside_the_root() {
        let tmp = tempfile_dir();
        let file = tmp.join("note.txt");
        fs::write(&file, "ok").unwrap();
        let jail = jail_in(&tmp);
        let got = jail.existing(file.to_str().unwrap()).unwrap();
        assert_eq!(got, fs::canonicalize(&file).unwrap());
        let _ = fs::remove_dir_all(&tmp);
    }

    fn tempfile_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "devforge-jail-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}

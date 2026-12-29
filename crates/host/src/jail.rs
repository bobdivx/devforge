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
            reject_special_path(&root.to_string_lossy())?;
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
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if is_link_or_reparse(&meta) {
                let resolved = std::fs::canonicalize(&path).map_err(|_| {
                    format!(
                        "Lien ou jonction illisible, création refusée : {}",
                        path.display()
                    )
                })?;
                self.ensure_inside(&resolved)?;
                return Ok(resolved);
            }
        }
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
        if raw.trim().is_empty() {
            return Err("Chemin vide.".into());
        }
        reject_special_path(raw)?;
        let trimmed = raw.trim();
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
        if self.roots.iter().any(|root| path_within(root, resolved)) {
            Ok(())
        } else {
            Err(format!(
                "Chemin hors des dossiers autorisés : {}",
                resolved.display()
            ))
        }
    }

    pub fn is_root(&self, resolved: &Path) -> bool {
        self.roots.iter().any(|root| paths_equal(root, resolved))
    }
}

fn is_link_or_reparse(meta: &std::fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        return meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn path_within(root: &Path, candidate: &Path) -> bool {
    #[cfg(windows)]
    {
        windows_path_within(root, candidate)
    }
    #[cfg(not(windows))]
    {
        candidate.starts_with(root)
    }
}

fn paths_equal(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        normalize_windows_path(a) == normalize_windows_path(b)
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// Contrôles de forme : Unix n'a que `..` (déjà lexical). Windows refuse
/// aussi les périphériques, le préfixe verbatim, les flux ADS, les noms
/// réservés et les alias à point/espace final.
pub fn reject_special_path(raw: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        reject_windows_special_path(raw)
    }
    #[cfg(not(windows))]
    {
        let _ = raw;
        Ok(())
    }
}

/// Règles Windows, testables aussi hors Windows.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn reject_windows_special_path(raw: &str) -> Result<(), String> {
    if raw.trim().is_empty() {
        return Err("Chemin vide.".into());
    }
    // Ne pas trimmer avant le contrôle : un espace final est un alias Windows.
    let unified = raw.replace('/', "\\");
    let lower = unified.to_ascii_lowercase();

    if lower.starts_with(r"\\.\") || lower.starts_with(r"\\?\") || lower.starts_with(r"\??\") {
        return Err("Les chemins de périphérique ou verbatim sont refusés.".into());
    }
    if lower.starts_with(r"\\") {
        // UNC `\\serveur\partage\...` : autorisé seulement s'il reste dans une racine.
        // On refuse les formes trop courtes et les partages administratifs déguisés
        // plus tard via canonicalize + appartenance.
        let rest = &unified[2..];
        if rest.is_empty() || rest.starts_with('\\') {
            return Err("Chemin UNC invalide.".into());
        }
    }

    for (i, part) in unified.split('\\').enumerate() {
        if part.is_empty() {
            if i == 0 && unified.starts_with('\\') {
                continue;
            }
            if i == 1 && unified.starts_with('\\') {
                continue;
            }
            continue;
        }
        if part == "." || part == ".." {
            continue;
        }
        if part.ends_with(' ') || part.ends_with('.') {
            return Err("Un segment de chemin Windows ne doit pas finir par un point ou un espace.".into());
        }
        if i > 0 && part.contains(':') {
            return Err("Les flux de données alternatifs (ADS) sont refusés.".into());
        }
        if i == 0 && part.len() == 2 && part.as_bytes()[1] == b':' {
            continue;
        }
        if is_windows_reserved_name(part) {
            return Err(format!("Nom de périphérique Windows réservé : {part}"));
        }
    }
    Ok(())
}

#[cfg_attr(not(windows), allow(dead_code))]
fn is_windows_reserved_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or(part);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CONIN$"
            | "CONOUT$"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn normalize_windows_path(path: &Path) -> String {
    let mut s = path.to_string_lossy().replace('/', "\\");
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        s = format!(r"\\{rest}");
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        s = rest.to_string();
    }
    while s.ends_with('\\') && s.len() > 3 {
        s.pop();
    }
    s.to_ascii_lowercase()
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn windows_path_within(root: &Path, candidate: &Path) -> bool {
    let root_n = normalize_windows_path(root);
    let cand_n = normalize_windows_path(candidate);
    if cand_n == root_n {
        return true;
    }
    let mut prefix = root_n;
    if !prefix.ends_with('\\') {
        prefix.push('\\');
    }
    cand_n.starts_with(&prefix)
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
        if create_file_symlink(&outside, &link).is_err() {
            let _ = fs::remove_file(outside);
            let _ = fs::remove_dir_all(&tmp);
            return;
        }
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
        assert_eq!(
            normalize_for_assert(&got),
            normalize_for_assert(&fs::canonicalize(&file).unwrap())
        );
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn windows_special_paths_are_rejected() {
        for raw in [
            r"\\.\C:\Windows\notepad.exe",
            r"\\?\C:\Windows\notepad.exe",
            r"\??\C:\Windows",
            r"C:\Windows\notepad.exe:stream",
            r"C:\temp\NUL",
            r"C:\temp\COM1.txt",
            r"C:\temp\secret.txt.",
            r"C:\temp\secret.txt ",
        ] {
            let err = reject_windows_special_path(raw).unwrap_err();
            assert!(!err.is_empty(), "{raw}");
        }
        assert!(reject_windows_special_path(r"C:\Users\alice\note.txt").is_ok());
        assert!(reject_windows_special_path(r"\\fileserver\share\docs\a.txt").is_ok());
    }

    #[test]
    fn windows_containment_is_case_insensitive_and_strips_verbatim() {
        let root = Path::new(r"\\?\C:\Users\Alice\DevForge");
        assert!(windows_path_within(
            root,
            Path::new(r"c:\users\alice\devforge\projet\a.txt")
        ));
        assert!(!windows_path_within(
            root,
            Path::new(r"C:\Users\Alice\DevForgeOther\a.txt")
        ));
        assert!(!windows_path_within(
            root,
            Path::new(r"C:\Users\Alice\secret.txt")
        ));
        assert!(!windows_path_within(root, Path::new(r"D:\Users\Alice\DevForge\a.txt")));
        assert!(!windows_path_within(
            root,
            Path::new(r"\\fileserver\share\Users\Alice\DevForge\a.txt")
        ));
        assert!(windows_path_within(
            Path::new(r"\\?\UNC\fileserver\share\docs"),
            Path::new(r"\\fileserver\share\docs\a.txt")
        ));
        assert!(!windows_path_within(
            Path::new(r"\\?\UNC\fileserver\share\docs"),
            Path::new(r"\\fileserver\other\docs\a.txt")
        ));
    }

    #[cfg(windows)]
    #[test]
    fn rejects_junction_that_leaves_the_root() {
        let tmp = tempfile_dir();
        let outside = tempfile_dir();
        fs::write(outside.join("secret.txt"), "secret").unwrap();
        let link = tmp.join("escape-junc");
        if create_junction(&outside, &link).is_err() {
            let _ = fs::remove_dir_all(&outside);
            let _ = fs::remove_dir_all(&tmp);
            return;
        }
        let jail = jail_in(&tmp);
        let target = link.join("secret.txt");
        let err = jail.existing(target.to_str().unwrap()).unwrap_err();
        assert!(
            err.contains("hors des dossiers") || err.contains("introuvable"),
            "{err}"
        );
        let _ = fs::remove_dir_all(&outside);
        let _ = fs::remove_dir_all(&tmp);
    }

    #[cfg(windows)]
    #[test]
    fn accepts_windows_path_with_different_case() {
        let tmp = tempfile_dir();
        let file = tmp.join("Note.txt");
        fs::write(&file, "ok").unwrap();
        let jail = jail_in(&tmp);
        let flipped = flip_drive_case(file.to_str().unwrap());
        let got = jail.existing(&flipped).unwrap();
        assert!(windows_path_within(
            &fs::canonicalize(&tmp).unwrap(),
            &got
        ));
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

    fn normalize_for_assert(path: &Path) -> String {
        #[cfg(windows)]
        {
            normalize_windows_path(path)
        }
        #[cfg(not(windows))]
        {
            path.display().to_string()
        }
    }

    fn create_file_symlink(src: &Path, dst: &Path) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(src, dst)
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(src, dst)
        }
    }

    #[cfg(windows)]
    fn create_junction(src: &Path, dst: &Path) -> std::io::Result<()> {
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &dst.to_string_lossy(),
                &src.to_string_lossy(),
            ])
            .status()?;
        if status.success() {
            Ok(())
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::Other,
                "mklink /J a échoué",
            ))
        }
    }

    #[cfg(windows)]
    fn flip_drive_case(path: &str) -> String {
        let mut chars: Vec<char> = path.chars().collect();
        if chars.len() >= 2 && chars[1] == ':' {
            chars[0] = if chars[0].is_ascii_uppercase() {
                chars[0].to_ascii_lowercase()
            } else {
                chars[0].to_ascii_uppercase()
            };
        }
        chars.into_iter().collect()
    }
}

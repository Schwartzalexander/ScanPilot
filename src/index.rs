use crate::{
    config::Config,
    model::{Destination, Metadata},
};
use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
};
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Directory {
    pub id: String,
    pub path: PathBuf,
}

pub(crate) fn is_reparse(path: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return true;
    };
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}

/// Reject every link/junction component, not just the final directory.
pub(crate) fn canonical_directory(path: &Path) -> Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut walked = PathBuf::new();
    for component in absolute.components() {
        if matches!(component, Component::ParentDir) {
            bail!("Parent traversal is not allowed");
        }
        walked.push(component.as_os_str());
        if matches!(component, Component::Prefix(_)) {
            continue;
        }
        if is_reparse(&walked) {
            bail!("Inaccessible path or reparse point: {}", walked.display());
        }
    }
    let canonical = fs::canonicalize(&absolute)?;
    if !canonical.is_dir() {
        bail!("Not a directory: {}", path.display());
    }
    Ok(canonical)
}

fn id(path: &Path) -> String {
    format!("{:x}", Sha256::digest(path.to_string_lossy().as_bytes()))
}

fn exclusion_path(path: &Path) -> Option<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    if absolute
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return None;
    }
    // Exclusions remain effective before a proposed folder has been created.
    for ancestor in absolute.ancestors() {
        if let Ok(existing) = fs::canonicalize(ancestor) {
            return Some(existing.join(absolute.strip_prefix(ancestor).ok()?));
        }
    }
    None
}

fn excluded(config: &Config, path: &Path, app_dir: Option<&Path>) -> bool {
    config
        .archive
        .excluded_paths
        .iter()
        .chain(std::iter::once(&config.inbox.path))
        .map(PathBuf::as_path)
        .chain(app_dir)
        .filter(|excluded| !excluded.as_os_str().is_empty())
        .any(|excluded| exclusion_path(excluded).is_some_and(|excluded| path.starts_with(excluded)))
}

pub fn build(config: &Config, app_dir: &Path) -> Result<Vec<Directory>> {
    let mut directories = Vec::new();
    let mut seen = HashSet::new();
    for root in &config.archive.roots {
        let root = canonical_directory(root)
            .with_context(|| format!("Archive root {}", root.display()))?;
        for entry in walkdir::WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| {
                !is_reparse(entry.path()) && !excluded(config, entry.path(), Some(app_dir))
            })
        {
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_dir() {
                continue;
            }
            let Ok(path) = canonical_directory(entry.path()) else {
                continue;
            };
            if seen.insert(path.clone()) {
                directories.push(Directory {
                    id: id(&path),
                    path,
                });
            }
        }
    }
    directories.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(directories)
}

fn tokens(value: &str) -> HashSet<String> {
    value
        .nfkc()
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
        .collect()
}

pub fn retrieve(dirs: &[Directory], metadata: &Metadata, limit: usize) -> Vec<Directory> {
    let text = [
        metadata.sender.as_deref().unwrap_or_default(),
        metadata.subject.as_deref().unwrap_or_default(),
        metadata.document_type.as_deref().unwrap_or_default(),
        &metadata.description,
        &metadata.summary,
        &metadata.classification_terms.join(" "),
    ]
    .join(" ");
    let query = tokens(&text);
    let mut scored: Vec<_> = dirs
        .iter()
        .map(|directory| {
            let path_tokens = tokens(&directory.path.to_string_lossy());
            let leaf_tokens = tokens(
                directory
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .as_ref(),
            );
            let score = query
                .iter()
                .map(|term| {
                    if leaf_tokens.contains(term) {
                        5
                    } else if path_tokens.contains(term) {
                        3
                    } else if term.chars().count() >= 4
                        && path_tokens.iter().any(|token| {
                            token.starts_with(term)
                                || term.starts_with(token) && token.chars().count() >= 4
                        })
                    {
                        1
                    } else {
                        0
                    }
                })
                .sum::<usize>();
            (score, directory)
        })
        .collect();
    scored.sort_by(|(a_score, a), (b_score, b)| {
        b_score.cmp(a_score).then_with(|| a.path.cmp(&b.path))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(_, directory)| directory.clone())
        .collect()
}

fn safe_component(value: &str) -> bool {
    if value.is_empty()
        || value == "."
        || value == ".."
        || value.ends_with(['.', ' '])
        || value
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
    {
        return false;
    }
    let stem = value
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_uppercase();
    !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$")
        && !(["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        }))
}

/// Validate existing destinations, or create safe proposed components only
/// during an explicitly approved filing action. Model paths remain parent paths.
pub fn validate_destination(
    config: &Config,
    destination: &Destination,
    approve_new: bool,
) -> Result<PathBuf> {
    let parent = canonical_directory(Path::new(&destination.path))?;
    if destination.directory_id != id(&parent) {
        bail!("Unknown or stale directory ID");
    }
    let roots = config
        .archive
        .roots
        .iter()
        .map(|path| canonical_directory(path))
        .collect::<Result<Vec<_>>>()?;
    let executable = std::env::current_exe()?;
    let app_dir = executable.parent();
    if !roots.iter().any(|root| parent.starts_with(root)) || excluded(config, &parent, app_dir) {
        bail!("Destination is outside the permitted archive");
    }
    if !destination.new_components.is_empty()
        && (!approve_new || !config.archive.allow_new_directory_suggestions)
    {
        bail!("New folders require explicit approval and enabled suggestions");
    }
    let mut result = parent.clone();
    for component in &destination.new_components {
        if !safe_component(component) {
            bail!("Unsafe new folder component");
        }
        result.push(component);
        if result.exists() {
            result = canonical_directory(&result)?;
        }
        if excluded(config, &result, app_dir) {
            bail!("Destination is excluded");
        }
    }
    if !destination.new_components.is_empty() {
        let mut current = parent;
        for component in &destination.new_components {
            canonical_directory(&current)?;
            current.push(component);
            match fs::create_dir(&current) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error).context("Create explicitly approved directory"),
            }
            current = canonical_directory(&current)?;
            if !roots.iter().any(|root| current.starts_with(root))
                || excluded(config, &current, app_dir)
            {
                bail!("New directory is outside the permitted archive");
            }
        }
        result = current;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retrieval_unicode_and_bounded_alternatives() {
        let dirs = vec![
            Directory {
                id: "1".into(),
                path: "Archive/Versicherungen/Allianz".into(),
            },
            Directory {
                id: "2".into(),
                path: "Archive/Fahrzeuge/Tesla Model 3/Versicherung".into(),
            },
            Directory {
                id: "3".into(),
                path: "Archive/Ärzte".into(),
            },
        ];
        let metadata = Metadata {
            description: "ALLIANZ Tesla Versicherung".into(),
            ..Default::default()
        };
        assert_eq!(retrieve(&dirs, &metadata, 2).len(), 2);
        let metadata = Metadata {
            description: "A\u{308}RZTE".into(),
            ..Default::default()
        };
        assert_eq!(retrieve(&dirs, &metadata, 1)[0].id, "3");
        assert!(retrieve(&dirs, &metadata, 0).is_empty());
    }

    #[test]
    fn unsafe_windows_components() {
        for name in [
            "..",
            "../outside",
            "a\\b",
            "C:",
            "NUL.pdf",
            "COM¹",
            "space ",
            "dot.",
        ] {
            assert!(!safe_component(name), "{name}");
        }
        assert!(safe_component("Ärzte und Verträge"));
    }

    #[test]
    fn parent_traversal_is_rejected() -> Result<()> {
        let temp = tempfile::tempdir()?;
        assert!(canonical_directory(&temp.path().join("..")).is_err());
        Ok(())
    }

    #[test]
    fn index_exclusions_containment_and_explicit_new_folder_approval() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let archive = temporary.path().join("archive");
        let app = archive.join("app");
        let inbox = archive.join("inbox");
        let excluded = archive.join("private");
        let allowed = archive.join("Ärzte");
        let sibling = temporary.path().join("archive-other");
        for path in [&app, &inbox, &excluded, &allowed, &sibling] {
            fs::create_dir_all(path)?;
        }
        fs::write(
            allowed.join("Do not classify this filename.pdf"),
            b"not read",
        )?;
        let mut config = Config::default();
        config.archive.roots = vec![archive];
        config.inbox.path = inbox;
        config.archive.excluded_paths = vec![excluded];
        let directories = build(&config, &app)?;
        assert_eq!(directories.len(), 2);
        assert!(
            directories
                .iter()
                .all(|directory| !directory.path.to_string_lossy().contains("filename"))
        );
        let directory = directories
            .iter()
            .find(|directory| directory.path.ends_with("Ärzte"))
            .unwrap();
        let mut destination = Destination {
            directory_id: directory.id.clone(),
            path: directory.path.to_string_lossy().into(),
            reason: String::new(),
            new_components: vec!["Verträge".into()],
        };
        assert!(validate_destination(&config, &destination, false).is_err());
        assert!(!allowed.join("Verträge").exists());
        let proposed = validate_destination(&config, &destination, true)?;
        assert!(
            proposed.is_dir(),
            "Explicit approval creates the proposed directory"
        );
        destination.new_components = vec!["..".into()];
        assert!(validate_destination(&config, &destination, true).is_err());
        destination.new_components.clear();
        let sibling = canonical_directory(&sibling)?;
        destination.path = sibling.to_string_lossy().into();
        destination.directory_id = id(&sibling);
        assert!(validate_destination(&config, &destination, false).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn index_does_not_follow_links() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let root = temporary.path().join("archive");
        fs::create_dir(&root)?;
        std::os::unix::fs::symlink(temporary.path(), root.join("loop"))?;
        let mut config = Config::default();
        config.archive.roots = vec![root];
        assert_eq!(build(&config, &temporary.path().join("app"))?.len(), 1);
        Ok(())
    }
}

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

pub fn excluded(config: &Config, path: &Path, app_dir: Option<&Path>) -> bool {
    config
        .archive
        .excluded_paths
        .iter()
        .chain(config.folder_profiles.iter().map(|p| &p.inbox.path))
        .chain(
            config
                .folder_profiles
                .is_empty()
                .then_some(&config.inbox.path),
        )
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

/// Retain specific model choices and an independently grounded sender hierarchy.
/// Never invent a path or inspect archived filenames/content.
pub fn refine_destinations(
    directories: &[Directory],
    metadata: &Metadata,
    mut choices: Vec<crate::model::Destination>,
) -> Vec<crate::model::Destination> {
    let normalized = |text: &str| {
        text.nfkc()
            .flat_map(char::to_lowercase)
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
    };
    if let Some(sender) = metadata.sender.as_deref().filter(|s| !s.trim().is_empty()) {
        let sender_key = normalized(sender);
        for directory in directories {
            let leaf = directory
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            if normalized(&leaf) == sender_key
                && !choices
                    .iter()
                    .any(|c| c.directory_id == directory.id && c.new_components.is_empty())
            {
                let position = choices.len().min(1);
                choices.insert(
                    position,
                    crate::model::Destination {
                        directory_id: directory.id.clone(),
                        path: directory.path.to_string_lossy().into(),
                        reason: format!("Directory name matches the document sender: {sender}."),
                        new_components: vec![],
                    },
                );
            }
        }
    }
    let effective = |choice: &crate::model::Destination| {
        choice
            .new_components
            .iter()
            .fold(PathBuf::from(&choice.path), |p, c| p.join(c))
    };
    let paths: Vec<_> = choices.iter().map(&effective).collect();
    choices
        .into_iter()
        .enumerate()
        .filter(|(index, choice)| {
            !choice.new_components.is_empty()
                || !paths.iter().enumerate().any(|(other, path)| {
                    other != *index && path != &paths[*index] && path.starts_with(&paths[*index])
                })
        })
        .map(|(_, choice)| choice)
        .take(4)
        .collect()
}

fn safe_component(value: &str) -> bool {
    if value.is_empty()
        || value.encode_utf16().count() > 200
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
    !matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CLOCK$" | "CONIN$" | "CONOUT$"
    ) && !(["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    }))
}

/// Inspect suggestions without modifying the archive.
pub fn preview_destination(config: &Config, destination: &Destination) -> Result<PathBuf> {
    let parent = canonical_directory(Path::new(&destination.path))?;
    // Empty IDs are reserved for the explicit GUI folder picker. Model outputs
    // must pass the known-ID filter before reaching a user filing command.
    if !destination.directory_id.is_empty() && destination.directory_id != id(&parent) {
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
    let fixed = destination.new_components.is_empty()
        && config.profiles().iter().any(|profile| {
            profile.target_mode == crate::config::TargetMode::Fixed
                && canonical_directory(&profile.fixed_target).is_ok_and(|target| target == parent)
        });
    if (!fixed && !roots.iter().any(|root| parent.starts_with(root)))
        || excluded(config, &parent, app_dir)
    {
        bail!("Destination is outside the permitted archive");
    }
    if !destination.new_components.is_empty() && !config.archive.allow_new_directory_suggestions {
        bail!("New folder suggestions are disabled");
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
    Ok(result)
}

/// Validate existing destinations, or create safe proposed components only
/// during an explicitly approved filing action. Model paths remain parent paths.
pub fn validate_destination(
    config: &Config,
    destination: &Destination,
    approve_new: bool,
) -> Result<PathBuf> {
    Ok(validate_destination_with_created(config, destination, approve_new)?.0)
}

/// Return only directories successfully created by this invocation, never an
/// already-existing directory (including one created concurrently).
pub fn validate_destination_with_created(
    config: &Config,
    destination: &Destination,
    approve_new: bool,
) -> Result<(PathBuf, Vec<PathBuf>)> {
    let result = preview_destination(config, destination)?;
    let mut created = Vec::new();
    if !destination.new_components.is_empty() {
        if !approve_new {
            bail!("New folders require explicit approval");
        }
        let mut current = canonical_directory(Path::new(&destination.path))?;
        for component in &destination.new_components {
            canonical_directory(&current)?;
            current.push(component);
            let app_created = match fs::create_dir(&current) {
                Ok(()) => true,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
                Err(error) => return Err(error).context("Create explicitly approved directory"),
            };
            current = canonical_directory(&current)?;
            let executable = std::env::current_exe()?;
            if excluded(config, &current, executable.parent()) {
                bail!("New directory is outside the permitted archive");
            }
            if app_created {
                created.push(current.clone());
            }
        }
        return Ok((current, created));
    }
    Ok((result, created))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixed_targets_allow_only_exact_configured_directory_outside_archive() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let input = temporary.path().join("input");
        let target = temporary.path().join("target");
        let child = target.join("child");
        let arbitrary = temporary.path().join("arbitrary");
        for path in [&input, &target, &child, &arbitrary] {
            fs::create_dir_all(path)?;
        }
        let mut config = Config::default();
        config.inbox.path = input;
        config.materialize_profiles();
        config.folder_profiles[0].target_mode = crate::config::TargetMode::Fixed;
        config.folder_profiles[0].fixed_target = target.clone();
        let mut destination = Destination {
            directory_id: String::new(),
            path: target.to_string_lossy().into(),
            reason: "Fixed".into(),
            new_components: vec![],
        };
        assert_eq!(
            preview_destination(&config, &destination)?,
            target.canonicalize()?
        );
        destination.new_components = vec!["child".into()];
        assert!(preview_destination(&config, &destination).is_err());
        destination.new_components.clear();
        destination.path = child.to_string_lossy().into();
        assert!(preview_destination(&config, &destination).is_err());
        destination.path = arbitrary.to_string_lossy().into();
        assert!(preview_destination(&config, &destination).is_err());
        destination.path = target.to_string_lossy().into();
        config.archive.excluded_paths.push(target);
        assert!(preview_destination(&config, &destination).is_err());
        Ok(())
    }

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

    #[cfg(windows)]
    #[test]
    fn windows_junction_is_neither_indexed_nor_accepted_as_destination() -> Result<()> {
        let temporary = tempfile::tempdir()?;
        let root = temporary.path().join("archive");
        fs::create_dir(&root)?;
        let junction = root.join("loop");
        let status = std::process::Command::new(r"C:\Windows\System32\cmd.exe")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(&junction)
            .arg(temporary.path())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()?;
        anyhow::ensure!(
            status.success(),
            "Could not create isolated junction fixture"
        );
        let mut config = Config::default();
        config.archive.roots = vec![root];
        let directories = build(&config, &temporary.path().join("app"))?;
        assert_eq!(directories.len(), 1);
        assert!(canonical_directory(&junction).is_err());
        fs::remove_dir(junction)?;
        Ok(())
    }
}

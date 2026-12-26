use scanpilot::{
    index::{Directory, refine_destinations},
    model::{Destination, Metadata},
};
use std::path::PathBuf;

#[test]
fn specific_vehicle_and_sender_hierarchies_survive_generic_model_padding() {
    let dirs: Vec<_> = [
        ("root", r"D:\Archive"),
        ("vehicle", r"D:\Archive\Vehicles\Tesla Model 3"),
        ("car-policy", r"D:\Archive\Vehicles\Tesla Model 3\Insurance"),
        ("insurance", r"D:\Archive\Insurance"),
        ("sender", r"D:\Archive\Insurance\Allianz"),
    ]
    .into_iter()
    .map(|(id, path)| Directory {
        id: id.into(),
        path: PathBuf::from(path),
    })
    .collect();
    let ranked = dirs[..4]
        .iter()
        .map(|d| Destination {
            directory_id: d.id.clone(),
            path: d.path.to_string_lossy().into(),
            reason: "Model suggestion".into(),
            new_components: vec![],
        })
        .collect();
    let metadata = Metadata {
        sender: Some("Allianz".into()),
        description: "Kfz-Beitragsrechnung".into(),
        ..Default::default()
    };
    let result = refine_destinations(&dirs, &metadata, ranked);
    assert_eq!(result.len(), 2);
    assert!(result.iter().any(|d| d.directory_id == "car-policy"));
    assert!(result.iter().any(|d| d.directory_id == "sender"));
}

#[test]
fn proposed_child_keeps_its_known_existing_parent_identity() {
    let parent = Directory {
        id: "insurance".into(),
        path: PathBuf::from(r"D:\Archive\Insurance"),
    };
    let choice = Destination {
        directory_id: parent.id.clone(),
        path: parent.path.to_string_lossy().into(),
        reason: "Proposed sender folder".into(),
        new_components: vec!["Example".into()],
    };
    let result = refine_destinations(
        std::slice::from_ref(&parent),
        &Metadata::default(),
        vec![choice],
    );
    assert_eq!(result[0].path, parent.path.to_string_lossy());
    assert_eq!(result[0].new_components, vec!["Example"]);
}

#[test]
fn explicit_manual_folder_picker_is_accepted_only_inside_allowed_roots() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let archive = temp.path().join("archive");
    let outside = temp.path().join("outside");
    std::fs::create_dir(&archive)?;
    std::fs::create_dir(&outside)?;
    let mut config = scanpilot::config::Config::default();
    config.archive.roots = vec![archive.clone()];
    let mut selection = Destination {
        directory_id: String::new(),
        path: archive.to_string_lossy().into(),
        reason: "Explicit user folder selection".into(),
        new_components: vec![],
    };
    assert_eq!(
        scanpilot::index::validate_destination(&config, &selection, false)?,
        archive.canonicalize()?
    );
    selection.directory_id = "fabricated-model-id".into();
    assert!(scanpilot::index::validate_destination(&config, &selection, false).is_err());
    selection.directory_id.clear();
    selection.path = outside.to_string_lossy().into();
    assert!(scanpilot::index::validate_destination(&config, &selection, false).is_err());
    Ok(())
}

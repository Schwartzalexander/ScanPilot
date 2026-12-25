//! Explicit Windows-only filesystem smoke; never uses personal documents.
#[cfg(windows)]
#[test]
#[ignore = "Requires the development repository and approved temp directory on distinct local volumes"]
fn verified_cross_volume_move_and_undo() -> anyhow::Result<()> {
    use scanpilot::{filing, model::Document, store::Store};
    use std::path::PathBuf;
    let temp_root = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
        .join("Temp")
        .join("opencode");
    let source_dir = tempfile::tempdir_in(temp_root)?;
    let destination_dir =
        tempfile::tempdir_in(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target"))?;
    let source = source_dir.path().join("synthetic.pdf");
    let destination = destination_dir.path().join("synthetic.pdf");
    assert_ne!(
        source.components().next(),
        destination.components().next(),
        "Cross-volume smoke requires distinct volume prefixes"
    );
    std::fs::write(
        &source,
        b"%PDF-1.7\nSynthetic cross-volume transaction fixture\n%%EOF\n",
    )?;
    let hash = filing::hash_file(&source)?;
    let store = Store::open(&source_dir.path().join("state.db"))?;
    let mut doc = Document::new(&source, hash.clone());
    store.save(&doc)?;
    filing::move_document(&store, &mut doc, &destination, "move")?;
    assert!(!source.exists());
    assert_eq!(filing::hash_file(&destination)?, hash);
    let operation = store
        .operations()?
        .into_iter()
        .find(|o| o.kind == "move")
        .unwrap();
    filing::undo(&store, &operation.id)?;
    assert!(source.exists());
    assert!(!destination.exists());
    assert_eq!(filing::hash_file(&source)?, hash);
    Ok(())
}

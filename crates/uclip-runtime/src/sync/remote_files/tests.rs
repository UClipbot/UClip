use super::*;
use crate::sync::{
    archive::{is_remote_file_object, ArchiveFile, FileRevision},
    derive_archive_params,
};
use std::collections::HashMap;

#[derive(Default)]
struct Objects(HashMap<String, Vec<Vec<u8>>>);

impl ArchiveStore for Objects {
    fn list(&mut self, _: Area) -> Result<Vec<ArchiveFile>, AppError> {
        panic!("file transfers must use an exact lookup")
    }
    fn object_revision(&mut self, name: &str) -> Result<Option<FileRevision>, AppError> {
        Ok(self.0.contains_key(name).then(FileRevision::default))
    }
    fn read(&mut self, _: Area, _: &str, _: usize) -> Result<Option<Vec<u8>>, AppError> {
        panic!("must verify every candidate")
    }
    fn read_candidates(
        &mut self,
        _: Area,
        name: &str,
        bound: usize,
    ) -> Result<Vec<Vec<u8>>, AppError> {
        let copies = self.0.get(name).cloned().unwrap_or_default();
        if copies.iter().any(|copy| copy.len() > bound) {
            return Err(limit());
        }
        Ok(copies)
    }
    fn create(&mut self, _: Area, name: &str, data: Vec<u8>) -> Result<bool, AppError> {
        assert!(self.0.insert(name.to_owned(), vec![data]).is_none());
        Ok(true)
    }
    fn remove_manifest(&mut self, _: &str) -> Result<(), AppError> {
        unreachable!()
    }
    fn remove_remote_file(&mut self, name: &str) -> Result<(), AppError> {
        if !is_remote_file_object(name) {
            return Err(sync_data_invalid());
        }
        self.0.remove(name);
        Ok(())
    }
}

fn item(name: &str, data: &[u8]) -> RemoteFileItem {
    RemoteFileItem {
        name: name.into(),
        data: data.to_vec(),
    }
}

#[test]
fn authenticated_file_bundles_are_separate_from_history_and_bound_to_the_ticket() {
    let mut store = Objects::default();
    let group = [77; 32];
    let (_, key) = derive_archive_params(&group).unwrap();
    let ticket = FileTicket {
        device: uuid::Uuid::new_v4().to_string(),
        token: uuid::Uuid::new_v4().to_string(),
    };
    let files = vec![
        item("private.txt", b"confidential bytes"),
        item("empty.dat", b""),
    ];
    upload_bundle(&mut store, &group, &key, &ticket, files.clone()).unwrap();
    let name = remote_file_object_name(&group, &ticket).unwrap();
    assert!(!Area::Objects.matches(&name));
    assert!(Area::Objects.matches_lookup(&name));
    assert!(!name.contains(&ticket.token));
    let raw = store.0[&name][0].clone();
    for secret in ["private.txt", "confidential bytes", &ticket.token] {
        assert!(!raw.windows(secret.len()).any(|w| w == secret.as_bytes()));
    }
    let download = |store: &mut Objects, ticket: &FileTicket| {
        download_bundle(store, &group, &key, ticket, None)
    };
    let other = FileTicket {
        device: ticket.device.clone(),
        token: uuid::Uuid::new_v4().to_string(),
    };
    let renamed = remote_file_object_name(&group, &other).unwrap();
    store.0.insert(renamed, vec![raw.clone()]);
    assert!(matches!(
        download(&mut store, &other),
        Err(e) if e.code == ErrorCode::SyncAuthentication
    ));

    let mut bundle = RemoteFileBundle {
        version: REMOTE_FILE_BUNDLE_VERSION,
        device: ticket.device.clone(),
        token: ticket.token.clone(),
        files: vec![item("private.txt", b"different")],
    };
    let divergent = seal_object(
        &key,
        &name,
        &encode(&bundle, MAX_REMOTE_FILE_PLAINTEXT).unwrap(),
    )
    .unwrap();
    store.0.insert(name.clone(), vec![raw.clone(), divergent]);
    assert!(matches!(
        download(&mut store, &ticket),
        Err(e) if e.code == ErrorCode::SyncConflict
    ));
    store.0.insert(name, vec![b"corrupt".to_vec()]);
    assert!(matches!(
        upload_bundle(&mut store, &group, &key, &ticket, files),
        Err(e) if e.code == ErrorCode::SyncData
    ));
    assert!(matches!(
        download(&mut store, &ticket),
        Err(e) if e.code == ErrorCode::SyncData
    ));
    bundle.files[0].name = "../escape".into();
    assert!(validate_bundle(&bundle, &ticket).is_err());
}

#[test]
fn only_regular_files_with_portable_names_fit_the_shared_budget() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).to_str().unwrap().to_owned();
    let exact = path("exact.bin");
    let extra = path("extra.txt");
    File::create(&exact)
        .unwrap()
        .set_len(MAX_REMOTE_FILE_BYTES)
        .unwrap();
    fs::write(&extra, b"x").unwrap();
    assert_eq!(
        read_local_files(std::slice::from_ref(&exact)).unwrap()[0]
            .data
            .len() as u64,
        MAX_REMOTE_FILE_BYTES
    );
    assert!(matches!(
        read_local_files(&[extra.clone(), exact.clone()]),
        Err(e) if e.code == ErrorCode::LimitExceeded
    ));
    File::create(&exact)
        .unwrap()
        .set_len(MAX_REMOTE_FILE_BYTES + 1)
        .unwrap();
    assert!(matches!(
        read_local_files(&[exact]),
        Err(e) if e.code == ErrorCode::LimitExceeded
    ));
    assert!(matches!(
        read_local_files(&[path("gone")]),
        Err(e) if e.code == ErrorCode::MissingFile
    ));
    assert!(read_local_files(&[path("")]).is_err());
    assert!(read_local_files(&[extra.clone(), extra.clone()]).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&extra, path("link")).unwrap();
        assert!(read_local_files(&[path("link")]).is_err());
    }
    for bad in [
        "", ".", "..", "../x", "a/b", "a\\b", "CON.txt", "nul", "COM1", "x.", "x ", "a\0b", "x\n",
    ] {
        assert!(!is_safe_remote_file_name(bad));
    }
}

#[test]
fn a_collision_does_not_overwrite_or_leave_a_partial_download() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("one.txt");
    let second = dir.path().join("two.txt");
    fs::write(&second, b"keep").unwrap();
    let files = DownloadedRemoteFiles {
        files: vec![item("one.txt", b"new"), item("two.txt", b"")],
        total_bytes: 3,
        _guard: None,
    };
    assert!(matches!(
        files.save_to_directory(dir.path()),
        Err(e) if e.code == ErrorCode::DuplicateName
    ));
    assert_eq!(fs::read(&second).unwrap(), b"keep");
    assert!(!first.exists());
    fs::remove_file(&second).unwrap();
    assert_eq!(files.save_to_directory(dir.path()).unwrap().file_count, 2);
    assert_eq!(fs::read(first).unwrap(), b"new");
    assert!(fs::read(second).unwrap().is_empty());
}

#[test]
fn delete_bundle_removes_only_target_ufile_and_is_idempotent() {
    let mut store = Objects::default();
    let group = [91; 32];
    let ticket = FileTicket {
        device: uuid::Uuid::new_v4().to_string(),
        token: uuid::Uuid::new_v4().to_string(),
    };
    let target = remote_file_object_name(&group, &ticket).unwrap();
    let unrelated = remote_file_object_name(&[92; 32], &ticket).unwrap();
    for name in [
        &target,
        &unrelated,
        "history.clip",
        "pack.pack",
        "manifest.idx",
    ] {
        store.0.insert(name.into(), vec![vec![1]]);
    }
    delete_bundle(&mut store, &group, &ticket).unwrap();
    delete_bundle(&mut store, &group, &ticket).unwrap();
    assert!(!store.0.contains_key(&target));
    assert_eq!(store.0.len(), 4);
    for bad in [
        "",
        ".ufile",
        "short.ufile",
        "entry.clip",
        "bundle.pack",
        "head.idx",
        "../escape.ufile",
        "sub/file.ufile",
        "sub\\file.ufile",
        "bad.name.ufile",
        "objects/",
    ] {
        assert!(!is_remote_file_object(bad), "expected reject for {bad:?}");
        assert!(store.remove_remote_file(bad).is_err());
    }
}

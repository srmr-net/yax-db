use super::*;
use std::os::unix::fs::symlink;
use std::{fs, path::PathBuf, sync::Barrier, thread};
use uuid::Uuid;

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("yax-lock-{}", Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("test.yax");
        Document::from_xml("<r>old</r>")
            .unwrap()
            .save_new(&path)
            .unwrap();
        Self(path)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}

#[test]
fn shared_readers_exclude_writers_and_lock_survives_rename() {
    let Fixture(ref path) = Fixture::new();
    let sidecar = path.with_extension("yax.lock");
    let probe = File::open(&sidecar).unwrap();
    let read = Locked::acquire(path, false).unwrap();
    probe.try_lock_shared().unwrap();
    assert!(matches!(
        File::open(&sidecar).unwrap().try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    probe.unlock().unwrap();
    drop(read);
    let write = Locked::acquire(path, true).unwrap();
    assert!(matches!(
        probe.try_lock_shared(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    drop(write);
    let doc = Document::open(path).unwrap();
    doc.save(path).unwrap();
    assert_eq!(
        probe.metadata().unwrap().ino(),
        fs::metadata(&sidecar).unwrap().ino()
    );
    probe.try_lock().unwrap();
}

#[test]
fn two_writers_one_commit_and_old_readers_stay_pinned() {
    let Fixture(ref path) = Fixture::new();
    let base = Document::open(path).unwrap();
    // SAFETY: all writers in this private directory use atomic replacement.
    #[allow(unsafe_code)]
    let mapped = unsafe { Document::open_mapped(path) }.unwrap();
    let mut session = mapped.queries();
    assert_eq!(session.query("/r/text()").unwrap(), ["old"]);
    let target = base.node_ref(2).unwrap();
    let start = Barrier::new(2);
    let mut results = thread::scope(|scope| {
        let run = |s: &'static str| {
            start.wait();
            base.commit(path, &[Edit::Value(target, s)])
        };
        let other = scope.spawn(move || run("first"));
        [run("second"), other.join().unwrap()]
    });
    if results[0].is_err() {
        results.swap(0, 1);
    }
    let [winner, loser] = results;
    let winner = winner.unwrap();
    assert!(matches!(loser, Err(CommitError::Conflict)));
    assert_eq!(winner.metadata().generation, 2);
    let live = Document::open(path).unwrap();
    assert_eq!(live.metadata(), winner.metadata());
    assert_eq!(live.value(2), winner.value(2));
    assert_eq!(live.resolve(target), Some(2));
    assert_eq!(mapped.value(2), Some("old"));
    assert_eq!(session.query("/r/text()").unwrap(), ["old"]);
    assert!(base.save(path).is_err());
    assert_eq!(Document::open(path).unwrap().metadata(), winner.metadata());
}

#[test]
fn prepublication_errors_leave_original_intact() {
    let Fixture(ref path) = Fixture::new();
    let base = Document::open(path).unwrap();
    let bytes = fs::read(path).unwrap();
    assert!(matches!(
        base.commit(path, &[]),
        Err(CommitError::Invalid(batch::Error::Empty))
    ));
    let unrelated = Document::from_xml("<r>old</r>").unwrap();
    assert!(matches!(
        unrelated.commit(path, &[]),
        Err(CommitError::Conflict)
    ));
    let lock = Locked::acquire(path, true).unwrap();
    let result = lock.publish(false, |file| {
        file.write_all(b"incomplete")?;
        Err(io::ErrorKind::StorageFull.into())
    });
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::StorageFull);
    assert!(lock.snapshot(&base, None).is_err());
    drop(lock);
    assert_eq!(fs::read(path).unwrap(), bytes);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);
}

#[test]
fn uncertain_commit_returns_reconciliation_token() {
    let Fixture(ref path) = Fixture::new();
    let base = Document::open(path).unwrap();
    let edits = [Edit::Value(base.node_ref(2).unwrap(), "updated")];
    FAIL_SYNC.set(true);
    let Err(CommitError::Io(err)) = base.commit(path, &edits) else {
        panic!("expected sync failure")
    };
    let token = err
        .get_ref()
        .unwrap()
        .downcast_ref::<OutcomeUnknown>()
        .unwrap();
    let live = Document::open(path).unwrap();
    assert_eq!(token.metadata, live.metadata());
    assert_eq!(token.base_generation, Some(1));
    assert_eq!(token.digest, live.write_snapshot(&mut io::sink()).unwrap());
    assert_eq!(live.value(2), Some("updated"));
    assert!(matches!(
        base.commit(path, &edits),
        Err(CommitError::Conflict)
    ));
}

#[test]
fn equal_generation_with_divergent_contents_conflicts() {
    let Fixture(ref path) = Fixture::new();
    let base = Document::open(path).unwrap();
    let target = base.node_ref(2).unwrap();
    let fork = batch::rebuild(&base, base.metadata(), &[Edit::Value(target, "fork")]).unwrap();
    let current = base.commit(path, &[Edit::Value(target, "live")]).unwrap();
    assert_eq!(fork.metadata(), current.metadata());
    assert!(matches!(
        query_plan(&fork).commit(path),
        Err(CommitError::Conflict)
    ));
    assert!(matches!(
        fork.commit(path, &[Edit::Value(target, "overwrite")]),
        Err(CommitError::Conflict)
    ));
    assert_eq!(Document::open(path).unwrap().value(2), Some("live"));
}

#[test]
fn aliases_and_reserved_destinations_fail_closed() {
    let Fixture(ref path) = Fixture::new();
    let base = Document::open(path).unwrap();
    let alias = path.with_extension("alias");
    symlink(path, &alias).unwrap();
    assert!(base.save(&alias).is_err());
    assert!(Document::open(&alias).is_err());
    fs::remove_file(&alias).unwrap();
    fs::hard_link(path, &alias).unwrap();
    assert!(base.save(&alias).is_err());
    assert!(base.save(path).is_err());
    assert!(base.export_xml(path.with_extension("yax.lock")).is_err());
    fs::remove_file(&alias).unwrap();
    assert_eq!(Document::open(path).unwrap().metadata(), base.metadata());
}

const STAGE: &str = "YAX_TEST_CRASH_STAGE";
const TARGET: &str = "YAX_TEST_CRASH_TARGET";

pub(super) fn requested(stage: &str) -> bool {
    std::env::var(STAGE).as_deref() == Ok(stage)
}

pub(super) fn checkpoint(stage: &str) {
    if requested(stage) {
        let path = PathBuf::from(std::env::var_os(TARGET).unwrap());
        File::create_new(path.with_extension("ready")).unwrap();
        thread::sleep(std::time::Duration::from_secs(30));
        panic!("parent failed to terminate worker");
    }
}

fn terminate_writer(path: &Path, stage: &str, query: bool) {
    use std::{
        os::unix::process::ExitStatusExt,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let module = module_path!().split_once("::").unwrap().1;
    let mut child = Command::new(std::env::current_exe().unwrap())
        .arg("--exact")
        .arg(format!("{module}::process_death_at_commit_boundaries"))
        .arg("--nocapture")
        .env(STAGE, stage)
        .env(TARGET, path)
        .env("YAX_TEST_XQUERY", if query { "yes" } else { "no" })
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let ready = path.with_extension("ready");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.exists() {
        if let Some(status) = child.try_wait().unwrap() {
            panic!("writer exited before {stage}: {status}");
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("writer timed out before {stage}");
        }
        thread::sleep(Duration::from_millis(2));
    }
    let probe = File::open(path.with_extension("yax.lock")).unwrap();
    let blocked = probe.try_lock_shared();
    child.kill().unwrap();
    assert_eq!(child.wait().unwrap().signal(), Some(9));
    assert!(matches!(blocked, Err(std::fs::TryLockError::WouldBlock)));
    probe.try_lock().unwrap();
}

fn temporary(path: &Path) -> PathBuf {
    path.parent()
        .unwrap()
        .join(Locked::acquire(path, false).unwrap().temporary)
}

#[test]
fn process_death_at_commit_boundaries() {
    if let Some(path) = std::env::var_os(TARGET) {
        let path = PathBuf::from(path);
        if path.exists() {
            let base = Document::open(&path).unwrap();
            if std::env::var("YAX_TEST_XQUERY").as_deref() == Ok("yes") {
                query_plan(&base).commit(&path).unwrap();
            } else {
                base.commit(&path, &[Edit::Value(base.node_ref(2).unwrap(), "new")])
                    .unwrap();
            }
        } else {
            Document::from_xml("<r>new</r>")
                .unwrap()
                .save_new(path)
                .unwrap();
        }
        panic!("missed checkpoint");
    }
    for (create, query) in [(false, false), (true, false), (false, true)] {
        for stage in [
            "locked",
            "created",
            "body",
            "flushed",
            "synced",
            "validated",
            "renamed",
            "durable",
        ] {
            let Fixture(ref path) = Fixture::new();
            let old = fs::read(path).unwrap();
            let base = Document::open(path).unwrap();
            let edits = [Edit::Value(base.node_ref(2).unwrap(), "new")];
            let temp = temporary(path);
            if create {
                fs::remove_file(path).unwrap();
            }
            terminate_writer(path, stage, query);
            let published = matches!(stage, "renamed" | "durable");
            assert_eq!(temp.exists(), !published && stage != "locked", "{stage}");
            if temp.exists() {
                let bytes = fs::read(&temp).unwrap();
                assert_eq!(bytes.is_empty(), stage == "created");
                assert_eq!(
                    Document::decode(&bytes).is_ok(),
                    !matches!(stage, "created" | "body")
                );
            }
            if create && !published {
                assert_eq!(
                    Document::open(path).err().unwrap().kind(),
                    io::ErrorKind::NotFound
                );
                base.save_new(path).unwrap();
                assert_eq!(fs::read(path).unwrap(), old);
            } else {
                // SAFETY: the writer is dead and retries only replace the inode.
                #[allow(unsafe_code)]
                let live = if stage == "validated" {
                    unsafe { Document::open_mapped(path) }.unwrap()
                } else {
                    Document::open(path).unwrap()
                };
                assert_eq!(
                    live.queries().query("/r/text()").unwrap(),
                    [if published { "new" } else { "old" }]
                );
                if !published {
                    assert_eq!(fs::read(path).unwrap(), old);
                }
                if create {
                    assert_eq!(live.metadata().generation, 1);
                    assert_eq!(
                        base.save_new(path).unwrap_err().kind(),
                        io::ErrorKind::AlreadyExists
                    );
                } else {
                    let expected = if query {
                        query_plan(&base).apply().unwrap()
                    } else {
                        batch::rebuild(&base, base.metadata(), &edits).unwrap()
                    };
                    assert_eq!(
                        live.metadata(),
                        if published {
                            expected.metadata()
                        } else {
                            base.metadata()
                        }
                    );
                    assert!(!temp.exists());
                    let retry = if query {
                        query_plan(&base).commit(path)
                    } else {
                        base.commit(path, &edits)
                    };
                    if published {
                        assert!(matches!(retry, Err(CommitError::Conflict)));
                    } else {
                        retry.unwrap();
                    }
                    let mut bytes = Vec::new();
                    expected.write_snapshot(&mut bytes).unwrap();
                    assert_eq!(fs::read(path).unwrap(), bytes);
                }
            }
            assert!(!temp.exists());
        }
    }
}

#[test]
fn recovery_requires_valid_live_file_and_exclusive_access() {
    let Fixture(ref path) = Fixture::new();
    let live = fs::read(path).unwrap();
    let tmp = temporary(path);
    let other = temporary(&path.with_extension("other"));
    let legacy = path.with_file_name(format!(".yax-tmp-{}", Uuid::new_v4()));
    for file in [&tmp, &other, &legacy] {
        fs::copy(path, file).unwrap();
    }
    fs::write(path, b"truncated").unwrap();
    assert!(Document::open(path).is_err());
    assert_eq!(fs::read(&tmp).unwrap(), live);
    assert_eq!(fs::read(path).unwrap(), b"truncated");
    fs::write(path, &live).unwrap();
    let reader = Locked::acquire(path, false).unwrap();
    Document::open(path).unwrap();
    assert!(tmp.exists());
    drop(reader);
    Document::open(path).unwrap();
    assert!(!tmp.exists());
    for file in [other, legacy] {
        assert_eq!(fs::read(file).unwrap(), live);
    }
}

#[test]
fn recovery_rejects_unexpected_temporary_entries() {
    use std::os::unix::fs::PermissionsExt;
    let Fixture(ref path) = Fixture::new();
    let tmp = temporary(path);
    let other = path.with_extension("other");
    fs::copy(path, &other).unwrap();
    symlink(&other, &tmp).unwrap();
    assert!(Document::open(path).is_err());
    assert!(tmp.is_symlink());
    fs::remove_file(&tmp).unwrap();
    fs::hard_link(&other, &tmp).unwrap();
    assert!(Document::open(path).is_err());
    assert_eq!(fs::metadata(&other).unwrap().nlink(), 2);
    fs::remove_file(&tmp).unwrap();
    fs::copy(&other, &tmp).unwrap();
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(Document::open(path).is_err());
    assert_eq!(fs::read(&tmp).unwrap(), fs::read(path).unwrap());
}

#[test]
fn failed_candidate_sync_preserves_base_and_allows_retry() {
    let Fixture(ref path) = Fixture::new();
    let base = Document::open(path).unwrap();
    let bytes = fs::read(path).unwrap();
    let edits = [Edit::Value(base.node_ref(2).unwrap(), "updated")];
    FAIL_FILE_SYNC.set(true);
    let Err(CommitError::Io(error)) = base.commit(path, &edits) else {
        panic!("expected file sync failure")
    };
    assert_eq!(error.to_string(), "injected file sync failure");
    assert!(!temporary(path).exists());
    assert_eq!(fs::read(path).unwrap(), bytes);
    base.commit(path, &edits).unwrap();
    assert_eq!(Document::open(path).unwrap().metadata().generation, 2);
}

#[test]
fn interrupted_and_short_writes_preserve_snapshot_digest() {
    #[derive(Default)]
    struct ShortWriter(Vec<u8>, bool);
    impl Write for ShortWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if !std::mem::replace(&mut self.1, true) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let n = bytes.len().min(3);
            self.0.extend_from_slice(&bytes[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let doc = Document::from_xml("<r a='é'>long external value</r>").unwrap();
    let mut writer = ShortWriter::default();
    let mut expected = Vec::new();
    assert_eq!(
        doc.write_snapshot(&mut writer).unwrap(),
        doc.write_snapshot(&mut expected).unwrap()
    );
    assert_eq!(writer.0, expected);
    assert_eq!(
        Document::decode(&writer.0).unwrap().metadata(),
        doc.metadata()
    );
}

fn query_plan(base: &Document) -> crate::query::update::PendingUpdateList<'_> {
    use crate::query::{DynamicContext, Query};
    Query::xquery("replace value of node /r/text() with 'new', insert node <added id='x'/> into /r")
        .unwrap()
        .plan_updates(base, &DynamicContext::default())
        .unwrap()
}

#[test]
fn query_publication_sync_failures() {
    let Fixture(ref path) = Fixture::new();
    let base = Document::open(path).unwrap();
    let plan = query_plan(&base);
    let old = fs::read(path).unwrap();
    FAIL_FILE_SYNC.set(true);
    assert!(matches!(plan.commit(path), Err(CommitError::Io(_))));
    assert_eq!(fs::read(path).unwrap(), old);
    assert!(!temporary(path).exists());
    FAIL_SYNC.set(true);
    let Err(error) = plan.commit(path) else {
        panic!("expected directory sync failure")
    };
    let token = error.outcome_unknown().unwrap();
    let live = Document::open(path).unwrap();
    assert_eq!(token.metadata, live.metadata());
    assert_eq!(token.base_generation, Some(1));
    assert_eq!(token.digest, live.write_snapshot(&mut io::sink()).unwrap());
    assert!(matches!(plan.commit(path), Err(CommitError::Conflict)));
}

#[test]
fn query_and_edit_compete_for_one_generation() {
    let Fixture(ref path) = Fixture::new();
    // SAFETY: this private fixture is only modified by atomic replacement.
    #[allow(unsafe_code)]
    let base = unsafe { Document::open_mapped(path) }.unwrap();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let other = scope.spawn(|| {
            barrier.wait();
            base.commit(path, &[Edit::Value(base.node_ref(2).unwrap(), "edit")])
        });
        let plan = query_plan(&base);
        barrier.wait();
        match (plan.commit(path), other.join().unwrap()) {
            (Ok(winner), Err(CommitError::Conflict)) | (Err(CommitError::Conflict), Ok(winner)) => {
                assert_eq!(winner.metadata().generation, 2);
                assert_eq!(Document::open(path).unwrap().metadata(), winner.metadata());
            }
            _ => panic!("expected exactly one successful writer"),
        }
    });
    assert_eq!(base.value(2), Some("old"));
}

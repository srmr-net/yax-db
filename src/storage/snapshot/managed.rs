//! Cooperative locking on a persistent sibling inode. All path operations
//! after opening the parent directory are relative to that pinned directory.
use super::{DIGEST_LEN, Document, MAGIC, SnapshotMetadata, invalid};
use crate::storage::batch::{self, Edit};
use rustix::fs::{self, AtFlags, Mode, OFlags, RenameFlags};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufWriter, Read, Seek, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};

/// Publication may have happened but durability was not confirmed.
/// Inspect the live snapshot before retrying. Available through io::Error::get_ref.
#[derive(Debug, thiserror::Error)]
#[error(
    "snapshot outcome unknown for {metadata:?}, base {base_generation:?}, digest {digest:02x?}: {source}"
)]
pub struct OutcomeUnknown {
    pub metadata: SnapshotMetadata,
    pub base_generation: Option<u64>,
    pub digest: [u8; 32],
    #[source]
    source: io::Error,
}

enum Publication {
    Snapshot {
        metadata: SnapshotMetadata,
        base_generation: Option<u64>,
        digest: [u8; 32],
    },
    Xml,
}

impl Publication {
    fn uncertain(self, source: io::Error) -> io::Error {
        match self {
            Self::Snapshot {
                metadata,
                base_generation,
                digest,
            } => io::Error::other(OutcomeUnknown {
                metadata,
                base_generation,
                digest,
                source,
            }),
            Self::Xml => io::Error::other(format!("XML export outcome unknown: {source}")),
        }
    }
}

struct Locked {
    dir: File,
    name: OsString,
    guard: File,
    temporary: OsString,
}

const SAFE: OFlags = OFlags::NOFOLLOW
    .union(OFlags::CLOEXEC)
    .union(OFlags::NONBLOCK);
const OWNER_RW_MODE: u32 = 0o600;
const DISALLOWED_TMP_MODE_BITS: u32 = 0o7177;
const MAGIC_LEN: usize = MAGIC.len();

fn regular(file: &File) -> io::Result<()> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file with one link",
        ));
    }
    Ok(())
}

fn open(dir: &File, name: &OsStr, flags: OFlags) -> io::Result<File> {
    let file = File::from(fs::openat(
        dir,
        name,
        flags | SAFE,
        Mode::from_raw_mode(OWNER_RW_MODE),
    )?);
    regular(&file)?;
    Ok(file)
}

impl Locked {
    fn acquire(path: &Path, exclusive: bool) -> io::Result<Self> {
        let name = path
            .file_name()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "expected a file name"))?;
        let bytes = name.as_encoded_bytes();
        if bytes.ends_with(b".lock")
            || bytes.starts_with(b".yax-tmp-")
            || path.as_os_str().as_encoded_bytes().ends_with(b"/")
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "reserved or invalid file name",
            ));
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let dir = File::open(parent)?;
        let mut lock_name = name.to_owned();
        lock_name.push(".lock");
        let guard = match open(&dir, &lock_name, OFlags::RDONLY) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                open(&dir, &lock_name, OFlags::RDWR | OFlags::CREATE)?
            }
            result => result?,
        };
        let lock_meta = guard.metadata()?;
        if lock_meta.len() != 0 {
            return Err(invalid("lock path is occupied by a nonempty file"));
        }
        if exclusive {
            guard.lock()?;
        } else {
            guard.lock_shared()?;
        }
        // Finish a prior writer's rename if it died before its directory sync.
        dir.sync_all()?;
        // The sidecar inode is stable across replacements. Hash the raw
        // basename too, keeping even long/non-UTF8 filenames within NAME_MAX.
        let key = Sha256::new()
            .chain_update(lock_meta.ino().to_le_bytes())
            .chain_update(bytes)
            .finalize();
        Ok(Self {
            temporary: format!(".yax-tmp-{key:x}").into(),
            dir,
            name: name.to_owned(),
            guard,
        })
    }

    fn pending(&self) -> io::Result<bool> {
        match fs::statat(&self.dir, &self.temporary, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Ok(true),
            Err(rustix::io::Errno::NOENT) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    // Only under the exclusive destination lock. Never scan by prefix or
    // adopt a candidate, even if its checksum happens to be valid.
    fn discard_abandoned(&self) -> io::Result<()> {
        if !self.pending()? {
            return Ok(());
        }
        let file = open(&self.dir, &self.temporary, OFlags::PATH)?;
        let meta = file.metadata()?;
        if meta.uid() != self.guard.metadata()?.uid()
            || meta.mode() & DISALLOWED_TMP_MODE_BITS != 0
        {
            return Err(invalid("unexpected owner or permissions on temporary file"));
        }
        fs::unlinkat(&self.dir, &self.temporary, AtFlags::empty())?;
        self.dir.sync_all()
    }

    fn live(&self) -> io::Result<File> {
        open(&self.dir, &self.name, OFlags::RDONLY)
    }

    fn writable(&self) -> io::Result<File> {
        open(&self.dir, &self.name, OFlags::RDWR)
    }

    fn existing(&self) -> io::Result<Option<File>> {
        match self.writable() {
            Ok(file) => Ok(Some(file)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn snapshot(&self, doc: &Document, base_generation: Option<u64>) -> io::Result<()> {
        self.publish(base_generation.is_none(), |file| {
            let mut writer = BufWriter::new(&mut *file);
            #[cfg(test)]
            if tests::requested("body") {
                doc.write_body(&mut writer)?;
                writer.flush()?;
                tests::checkpoint("body");
                unreachable!();
            }
            let digest = doc.write_snapshot(&mut writer)?;
            writer.flush()?;
            drop(writer);
            #[cfg(test)]
            tests::checkpoint("flushed");
            #[cfg(test)]
            if FAIL_FILE_SYNC.replace(false) {
                return Err(io::Error::other("injected file sync failure"));
            }
            file.sync_all()?;
            #[cfg(test)]
            tests::checkpoint("synced");
            // Validate the synced candidate via the normal codec, without
            // recursively locking the destination or creating a temp lock.
            let (checked, actual) = read_snapshot(file)?;
            if checked.metadata() != doc.metadata() || actual != digest {
                return Err(invalid("candidate differs from staged snapshot"));
            }
            Ok(Publication::Snapshot {
                metadata: doc.metadata(),
                base_generation,
                digest,
            })
        })
    }

    fn publish(
        &self,
        create: bool,
        prepare: impl FnOnce(&mut File) -> io::Result<Publication>,
    ) -> io::Result<()> {
        self.discard_abandoned()?;
        #[cfg(test)]
        tests::checkpoint("locked");
        let tmp = self.temporary.as_os_str();
        let mut file = open(&self.dir, tmp, OFlags::CREATE | OFlags::EXCL | OFlags::RDWR)?;
        #[cfg(test)]
        tests::checkpoint("created");
        let cleanup = || {
            let _ = fs::unlinkat(&self.dir, tmp, AtFlags::empty());
        };
        let token = prepare(&mut file).inspect_err(|_| cleanup())?;
        #[cfg(test)]
        tests::checkpoint("validated");
        let flags = if create {
            RenameFlags::NOREPLACE
        } else {
            RenameFlags::empty()
        };
        if let Err(error) = fs::renameat_with(&self.dir, tmp, &self.dir, &self.name, flags) {
            cleanup();
            // An I/O error during rename may have changed the directory.
            return Err(if error == rustix::io::Errno::IO {
                token.uncertain(error.into())
            } else {
                error.into()
            });
        }
        // The destination is already visible. Never try to undo the rename.
        #[cfg(test)]
        tests::checkpoint("renamed");
        sync_publication(&self.dir).map_err(|err| token.uncertain(err))?;
        #[cfg(test)]
        tests::checkpoint("durable");
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    static FAIL_FILE_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static FAIL_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn sync_publication(dir: &File) -> io::Result<()> {
    #[cfg(test)]
    if FAIL_SYNC.replace(false) {
        return Err(io::Error::other("injected directory sync failure"));
    }
    dir.sync_all()
}

/// The normal read path drops the shared lock immediately after open.
/// If a candidate exists, try for exclusive recovery without blocking
/// other readers. Re-pin after the lock transition, which is not atomic.
pub(super) struct Pinned {
    pub(super) file: File,
    recovery: Option<Locked>,
}

impl Pinned {
    pub(super) fn validated(self, doc: Document) -> io::Result<Document> {
        if let Some(lock) = self.recovery {
            lock.discard_abandoned()?;
        }
        Ok(doc)
    }
}

pub(super) fn pin(path: &Path) -> io::Result<Pinned> {
    let lock = Locked::acquire(path, false)?;
    let file = lock.live()?;
    if lock.pending()? {
        lock.guard.unlock()?;
        match lock.guard.try_lock() {
            Ok(()) => {
                lock.dir.sync_all()?;
                return Ok(Pinned {
                    file: lock.live()?,
                    recovery: Some(lock),
                });
            }
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
    }
    Ok(Pinned {
        file,
        recovery: None,
    })
}

fn read_snapshot(file: &mut File) -> io::Result<(Document, [u8; 32])> {
    file.rewind()?;
    let mut data = Vec::new();
    file.read_to_end(&mut data)?;
    let doc = Document::decode(&data)?;
    let (_, &digest) = data
        .split_last_chunk::<DIGEST_LEN>()
        .ok_or_else(|| invalid("truncated snapshot"))?;
    Ok((doc, digest))
}

fn matches_base(live: &Document, digest: [u8; 32], base: &Document) -> io::Result<bool> {
    Ok(live.metadata() == base.metadata() && digest == base.write_snapshot(&mut io::sink())?)
}

pub(super) fn save(doc: &Document, path: &Path, create: bool) -> io::Result<()> {
    let lock = Locked::acquire(path, true)?;
    let Some(mut file) = lock.existing()? else {
        return lock.snapshot(doc, None);
    };
    if create {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let (live, digest) = read_snapshot(&mut file)?;
    if !matches_base(&live, digest, doc)? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "snapshot conflict: destination differs",
        ));
    }
    lock.snapshot(doc, Some(live.metadata().generation))
}

pub(crate) fn write_atomic(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<&mut File>) -> io::Result<()>,
) -> io::Result<()> {
    let lock = Locked::acquire(path, true)?;
    let existing = lock.existing()?;
    if let Some(mut file) = existing.as_ref() {
        let mut magic = [0; MAGIC_LEN];
        match file.read_exact(&mut magic) {
            Ok(()) if &magic == MAGIC => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "refusing to replace a snapshot",
                ));
            }
            Err(e) if e.kind() != io::ErrorKind::UnexpectedEof => return Err(e),
            _ => {}
        }
    }
    lock.publish(existing.is_none(), |file| {
        let mut writer = BufWriter::new(file);
        write(&mut writer)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        Ok(Publication::Xml)
    })
}

/// Failure to publish edits or XQuery updates. Check [CommitError::outcome_unknown] before retrying.
#[derive(Debug, thiserror::Error)]
pub enum CommitError {
    #[error("snapshot changed since the batch was prepared")]
    Conflict,
    #[error("invalid edit batch: {0}")]
    Invalid(#[source] batch::Error),
    #[error("invalid XQuery update: {0}")]
    Update(#[source] Box<crate::query::update::UpdateError>),
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl CommitError {
    // qual:api
    /// A rename may have succeeded. Reconcile this token with the live
    /// snapshot before considering a retry.
    pub fn outcome_unknown(&self) -> Option<&OutcomeUnknown> {
        let Self::Io(error) = self else { return None };
        error.get_ref()?.downcast_ref()
    }
}

impl Document {
    /// Atomically apply a nonempty batch to an existing snapshot matching
    /// this base. Returns the next generation and leaves this document unchanged.
    ///
    /// All references resolve against the base. Reopen and reconcile conflicts
    /// or [OutcomeUnknown] before retrying. Experimental on local Linux filesystems.
    pub fn commit(
        &self,
        path: impl AsRef<Path>,
        edits: &[Edit<'_>],
    ) -> Result<Document, CommitError> {
        self.commit_with(path.as_ref(), |live| {
            batch::rebuild(live, self.metadata(), edits)
                .map(Some)
                .map_err(CommitError::Invalid)
        })
    }

    // Only internal rebuilders may supply a candidate. Query evaluation and
    // user callbacks must finish before acquiring this non-reentrant lock.
    pub(crate) fn commit_with(
        &self,
        path: &Path,
        prepare: impl FnOnce(&Document) -> Result<Option<Document>, CommitError>,
    ) -> Result<Document, CommitError> {
        let lock = Locked::acquire(path, true)?;
        let (live, digest) = read_snapshot(&mut lock.writable()?)?;
        if !matches_base(&live, digest, self)? {
            return Err(CommitError::Conflict);
        }
        let Some(candidate) = prepare(&live)? else {
            // An empty plan still checks the captured snapshot and recovers
            // abandoned staging files, but never replaces the live inode.
            lock.discard_abandoned()?;
            return Ok(live);
        };
        let base = live.metadata();
        let next = candidate.metadata();
        if next.database_uuid != base.database_uuid
            || base.generation.checked_add(1) != Some(next.generation)
            || next.next_id < base.next_id
        {
            return Err(CommitError::Invalid(batch::Error::Stale));
        }
        drop(live);
        lock.snapshot(&candidate, Some(base.generation))?;
        Ok(candidate)
    }
}

#[cfg(test)]
mod tests;

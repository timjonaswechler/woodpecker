//! Capability-relative publication: complete staged bytes, atomic no-clobber
//! hard-link commit, directory sync, then removal of the owned staging name.
mod inspect;
use super::{ClaimedRoot, Identity, identity, walk};
use crate::bootstrap::Failure;
use cap_fs_ext::DirExt;
use cap_std::fs::OpenOptions;
pub use inspect::inspect;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Write};

#[derive(Clone, Debug, Serialize)]
pub struct FileAck {
    pub filename: String,
    pub bytes: usize,
    pub sha256: String,
    pub identity: Identity,
}
#[derive(Clone, Debug, Serialize)]
pub struct Stage {
    pub name: String,
    pub identity: Identity,
}

pub struct Publication {
    root: ClaimedRoot,
    files: BTreeMap<String, FileAck>,
    stage: Option<Stage>,
    sequence: u64,
    cleanup_failure: Option<Failure>,
}
fn io(error: impl ToString) -> Failure {
    Failure::new("zoo_publication_io", error)
}
impl Publication {
    pub fn new(root: ClaimedRoot) -> Result<Self, Failure> {
        root.verify()?;
        Ok(Self {
            root,
            files: BTreeMap::new(),
            stage: None,
            sequence: 0,
            cleanup_failure: None,
        })
    }
    pub fn files(&self) -> &BTreeMap<String, FileAck> {
        &self.files
    }
    pub(crate) fn tmp_readonly(&self, readonly: bool) -> Result<(), Failure> {
        use std::os::unix::fs::PermissionsExt;
        self.verify_identity()?;
        self.root
            .tmp
            .try_clone()
            .map_err(io)?
            .into_std_file()
            .set_permissions(std::fs::Permissions::from_mode(if readonly {
                0o500
            } else {
                0o700
            }))
            .map_err(io)
    }
    pub fn cleanup_failure(&self) -> Option<&Failure> {
        self.cleanup_failure.as_ref()
    }
    pub fn stage(&self) -> Option<&Stage> {
        self.stage.as_ref()
    }
    /// This also rejects foreign entries and identity substitutions. No cleanup
    /// method follows a replaced directory or unlinks a substituted stage.
    fn verify_identity(&self) -> Result<(), Failure> {
        if identity(walk(&self.root.path)?.dir_metadata().map_err(io)?) != self.root.identity
            || identity(self.root.root.dir_metadata().map_err(io)?) != self.root.identity
            || identity(
                self.root
                    .root
                    .open_dir_nofollow("tmp")
                    .map_err(io)?
                    .dir_metadata()
                    .map_err(io)?,
            ) != self.root.tmp_identity
            || identity(self.root.tmp.dir_metadata().map_err(io)?) != self.root.tmp_identity
        {
            return Err(io("root or TMP identity changed"));
        }
        Ok(())
    }
    pub fn verify(&self) -> Result<(), Failure> {
        self.verify_identity()?;
        let entries = self
            .root
            .root
            .entries()
            .map_err(io)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(io)?;
        if entries.len() != self.files.len() + 1 {
            return Err(io("unexpected root entries"));
        }
        for entry in entries {
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| io("non-UTF8 root entry"))?;
            if name == "tmp" {
                continue;
            }
            let ack = self
                .files
                .get(&name)
                .ok_or_else(|| io("foreign root entry"))?;
            let meta = self.root.root.symlink_metadata(&name).map_err(io)?;
            if !meta.is_file() || identity(meta) != ack.identity {
                return Err(io("published file replaced"));
            }
        }
        let entries = self
            .root
            .tmp
            .entries()
            .map_err(io)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(io)?;
        if entries.len() != usize::from(self.stage.is_some()) {
            return Err(io("unexpected TMP entries"));
        }
        if let Some(stage) = &self.stage {
            let meta = self.root.tmp.symlink_metadata(&stage.name).map_err(io)?;
            if !meta.is_file() || identity(meta) != stage.identity {
                return Err(io("stage replaced"));
            }
        }
        Ok(())
    }
    /// Only canonical single-component output names are admitted. `guard` must
    /// check the active token, original deadline and terminal state at commit.
    /// `staged` is an explicit observation/fault seam, not a success callback.
    pub fn publish(
        &mut self,
        name: &str,
        bytes: &[u8],
        guard: impl Fn() -> Result<(), Failure>,
        staged: impl FnOnce(&Stage) -> Result<(), Failure>,
    ) -> Result<FileAck, Failure> {
        self.publish_at_commit(name, bytes, guard, staged, || Ok(()))
    }
    pub(crate) fn publish_at_commit(
        &mut self,
        name: &str,
        bytes: &[u8],
        guard: impl Fn() -> Result<(), Failure>,
        staged: impl FnOnce(&Stage) -> Result<(), Failure>,
        before_commit: impl FnOnce() -> Result<(), Failure>,
    ) -> Result<FileAck, Failure> {
        if name != "export.json"
            && !(0..67).any(|i| crate::export::plan::Shot::at(i).is_ok_and(|s| s.filename == name))
        {
            return Err(Failure::new(
                "zoo_invalid_destination",
                "only canonical leaf names accepted",
            ));
        }
        guard()?;
        self.verify()?;
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| io("stage sequence exhausted"))?;
        let stage_name = format!(".zoo-stage-{}", self.sequence);
        let mut file = self
            .root
            .tmp
            .open_with(&stage_name, OpenOptions::new().write(true).create_new(true))
            .map_err(io)?;
        let stage = Stage {
            name: stage_name,
            identity: identity(file.metadata().map_err(io)?),
        };
        self.stage = Some(stage.clone());
        let result = (|| {
            file.write_all(bytes).map_err(io)?;
            file.sync_all().map_err(io)?;
            drop(file);
            staged(&stage)?;
            self.verify()?;
            if inspect::regular_read(&self.root.tmp, &stage.name)? != bytes {
                return Err(io("staged bytes changed before commit"));
            }
            guard()?;
            before_commit()?;
            // linkat is atomic and fails if the destination already exists.
            // Final bytes are complete and closed before this operation.
            self.root
                .tmp
                .hard_link(&stage.name, &self.root.root, name)
                .map_err(io)?;
            let meta = self.root.root.symlink_metadata(name).map_err(io)?;
            if !meta.is_file() || identity(meta) != stage.identity {
                return Err(io("commit source identity changed"));
            }
            let ack = FileAck {
                filename: name.into(),
                bytes: bytes.len(),
                sha256: format!("{:x}", Sha256::digest(bytes)),
                identity: stage.identity,
            };
            // Record the physical commit even if a later sync/deadline fails.
            self.files.insert(name.into(), ack.clone());
            self.root
                .root
                .try_clone()
                .map_err(io)?
                .into_std_file()
                .sync_all()
                .map_err(io)?;
            if inspect::regular_read(&self.root.root, name)? != bytes {
                return Err(io("committed bytes changed before file acknowledgment"));
            }
            guard()?;
            Ok(ack)
        })();
        let cleanup = self.cleanup_stage();
        match (result, cleanup) {
            (Ok(ack), Ok(())) => {
                self.verify()?;
                Ok(ack)
            }
            (Err(primary), Ok(())) => Err(primary),
            (Ok(_), Err(cleanup)) => {
                self.cleanup_failure = Some(cleanup.clone());
                Err(cleanup)
            }
            (Err(primary), Err(cleanup)) => {
                self.cleanup_failure = Some(cleanup);
                Err(primary)
            }
        }
    }
    pub fn cleanup_stage(&mut self) -> Result<(), Failure> {
        let Some(stage) = self.stage.as_ref() else {
            return Ok(());
        };
        // A foreign final entry must not prevent removing our own exact stage.
        // Never traverse a replaced root/TMP or remove a substituted inode.
        self.verify_identity()?;
        let meta = self.root.tmp.symlink_metadata(&stage.name).map_err(io)?;
        if !meta.is_file() || identity(meta) != stage.identity {
            return Err(io("refusing cleanup of substituted stage"));
        }
        self.root.tmp.remove_file(&stage.name).map_err(io)?;
        self.stage = None;
        self.root
            .tmp
            .try_clone()
            .map_err(io)?
            .into_std_file()
            .sync_all()
            .map_err(io)?;
        Ok(())
    }
}

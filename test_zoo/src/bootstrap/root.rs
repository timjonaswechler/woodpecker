//! Exclusive no-follow bootstrap claim, then capability-relative TMP access.
pub mod publication;
use super::Failure;
use cap_fs_ext::DirExt;
use cap_std::fs::{Dir, DirBuilder, DirBuilderExt, MetadataExt, OpenOptions};
use serde::Serialize;
use std::{
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Identity {
    pub device: u64,
    pub inode: u64,
}
fn identity(meta: cap_std::fs::Metadata) -> Identity {
    Identity {
        device: meta.dev(),
        inode: meta.ino(),
    }
}
fn invalid(error: impl ToString) -> Failure {
    Failure::new("zoo_invalid_root", error)
}
fn walk(path: &Path) -> Result<Dir, Failure> {
    let text = path.to_str().ok_or_else(|| invalid("root must be UTF-8"))?;
    if !text.starts_with('/')
        || text.len() == 1
        || text[1..]
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == ".." || p.contains('\0'))
    {
        return Err(invalid("absolute normalized fresh root required"));
    }
    let mut dir = Dir::open_ambient_dir("/", cap_std::ambient_authority()).map_err(invalid)?;
    for part in text[1..].split('/') {
        dir = dir.open_dir_nofollow(part).map_err(invalid)?;
    }
    Ok(dir)
}

pub struct ClaimedRoot {
    path: PathBuf,
    root: Dir,
    tmp: Dir,
    pub identity: Identity,
    pub tmp_identity: Identity,
}
impl ClaimedRoot {
    pub fn claim(path: &Path) -> Result<Self, Failure> {
        // Validate lexical spelling BEFORE any directory effects. Opening every
        // parent separately with no-follow prevents intermediate symlink escapes.
        let text = path.to_str().ok_or_else(|| invalid("root must be UTF-8"))?;
        if !text.starts_with('/')
            || text.len() == 1
            || text[1..]
                .split('/')
                .any(|p| p.is_empty() || p == "." || p == ".." || p.contains('\0'))
        {
            return Err(invalid("absolute normalized fresh root required"));
        }
        let parent_path = path.parent().ok_or_else(|| invalid("missing parent"))?;
        let parent = if parent_path == Path::new("/") {
            Dir::open_ambient_dir("/", cap_std::ambient_authority()).map_err(invalid)?
        } else {
            walk(parent_path)?
        };
        let leaf = path.file_name().ok_or_else(|| invalid("missing leaf"))?;
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        // mkdir is the exclusive claim, never exists-then-create or create_dir_all.
        parent.create_dir_with(leaf, &builder).map_err(invalid)?;
        let root = parent.open_dir_nofollow(leaf).map_err(invalid)?;
        let id = identity(root.dir_metadata().map_err(invalid)?);
        if id != identity(parent.symlink_metadata(leaf).map_err(invalid)?)
            || root.entries().map_err(invalid)?.next().is_some()
        {
            return Err(invalid("root changed during claim"));
        }
        root.create_dir_with("tmp", &builder).map_err(invalid)?;
        let tmp = root.open_dir_nofollow("tmp").map_err(invalid)?;
        let tmp_identity = identity(tmp.dir_metadata().map_err(invalid)?);
        let owned = Self {
            path: path.to_owned(),
            root,
            tmp,
            identity: id,
            tmp_identity,
        };
        owned.verify()?;
        Ok(owned)
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn verify(&self) -> Result<(), Failure> {
        let current = walk(&self.path)?;
        if identity(current.dir_metadata().map_err(invalid)?) != self.identity
            || identity(self.root.dir_metadata().map_err(invalid)?) != self.identity
        {
            return Err(invalid("root identity changed"));
        }
        let current_tmp = self.root.open_dir_nofollow("tmp").map_err(invalid)?;
        if identity(current_tmp.dir_metadata().map_err(invalid)?) != self.tmp_identity {
            return Err(invalid("TMP identity changed"));
        }
        let entries = self
            .root
            .entries()
            .map_err(invalid)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(invalid)?;
        if entries.len() != 1 || entries[0].file_name() != "tmp" {
            return Err(invalid("unexpected bootstrap root entry"));
        }
        if self.tmp.entries().map_err(invalid)?.next().is_some() {
            return Err(invalid("bootstrap TMP is not empty"));
        }
        Ok(())
    }
    /// A bounded bootstrap filesystem proof, not a PNG publication interface.
    pub fn probe_tmp(&self) -> Result<(), Failure> {
        self.verify()?;
        let name = ".bootstrap-probe";
        let mut file = self
            .tmp
            .open_with(name, OpenOptions::new().write(true).create_new(true))
            .map_err(|e| Failure::new("zoo_bootstrap_io", e))?;
        let id = identity(file.metadata().map_err(invalid)?);
        let result = (|| {
            file.write_all(b"Zoo bootstrap TMP proof\n")
                .map_err(invalid)?;
            file.sync_all().map_err(invalid)
        })();
        drop(file);
        // Never unlink an entry substituted by another actor.
        if identity(self.tmp.symlink_metadata(name).map_err(invalid)?) != id {
            return Err(invalid("TMP probe replaced"));
        }
        self.tmp.remove_file(name).map_err(invalid)?;
        result?;
        self.verify()
    }
}

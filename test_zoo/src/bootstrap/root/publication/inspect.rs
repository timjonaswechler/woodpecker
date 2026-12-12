//! Read-only post-join result verification, plus pre-authorized exact-stage cleanup.
use crate::{
    bootstrap::{
        Failure,
        root::{Identity, identity, walk},
    },
    export::clock,
};
use cap_fs_ext::DirExt;
use cap_std::fs::{Dir, OpenOptions};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};
fn id(v: &Value) -> Result<Identity, Failure> {
    Ok(Identity {
        device: v["device"]
            .as_u64()
            .ok_or_else(|| bad("missing device identity"))?,
        inode: v["inode"]
            .as_u64()
            .ok_or_else(|| bad("missing inode identity"))?,
    })
}
fn bad(s: impl ToString) -> Failure {
    Failure::new("zoo_postjoin_failed", s)
}
fn budget(deadline: u64) -> Result<(), Failure> {
    if deadline == 0 {
        Ok(())
    } else {
        clock::remaining(deadline).map(|_| ())
    }
}
pub(super) fn regular_read(dir: &Dir, name: &str) -> Result<Vec<u8>, Failure> {
    let before = dir.symlink_metadata(name).map_err(bad)?;
    if !before.is_file() || before.len() > 64 * 1024 * 1024 {
        return Err(bad("nonregular/oversized final file"));
    }
    let mut file = dir
        .open_with(name, OpenOptions::new().read(true))
        .map_err(bad)?;
    if identity(file.metadata().map_err(bad)?) != identity(before) {
        return Err(bad("file replaced before read"));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(bad)?;
    if identity(dir.symlink_metadata(name).map_err(bad)?) != identity(file.metadata().map_err(bad)?)
    {
        return Err(bad("file replaced during read"));
    }
    Ok(bytes)
}
pub fn inspect(
    path: &Path,
    ids: &Value,
    files: &Value,
    stages: &[Value],
    forced: bool,
    deadline: u64,
) -> Result<Value, Failure> {
    budget(deadline)?;
    let root = walk(path)?;
    let root_id = id(&ids["root_identity"])?;
    let tmp_id = id(&ids["tmp_identity"])?;
    if identity(root.dir_metadata().map_err(bad)?) != root_id {
        return Err(bad("root identity changed after process join"));
    }
    let tmp = root.open_dir_nofollow("tmp").map_err(bad)?;
    if identity(tmp.dir_metadata().map_err(bad)?) != tmp_id {
        return Err(bad("TMP identity changed after join"));
    }
    let mut removed = Vec::new();
    if forced {
        for stage in stages {
            budget(deadline)?;
            let Some(name) = stage["name"].as_str() else {
                continue;
            };
            if !name.starts_with(".zoo-stage-") || name.contains('/') || name.contains("..") {
                return Err(bad("invalid staged cleanup name"));
            }
            match tmp.symlink_metadata(name) {
                Ok(meta) => {
                    if !meta.is_file() || identity(meta) != id(&stage["identity"])? {
                        return Err(bad("refusing foreign staged cleanup"));
                    }
                    if identity(walk(path)?.dir_metadata().map_err(bad)?) != root_id
                        || identity(
                            root.open_dir_nofollow("tmp")
                                .map_err(bad)?
                                .dir_metadata()
                                .map_err(bad)?,
                        ) != tmp_id
                    {
                        return Err(bad("directory replaced during staged cleanup"));
                    }
                    tmp.remove_file(name).map_err(bad)?;
                    removed.push(name.to_owned());
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(bad(e)),
            }
        }
        tmp.try_clone()
            .map_err(bad)?
            .into_std_file()
            .sync_all()
            .map_err(bad)?;
    }
    let mut actual = Vec::new();
    for entry in root.entries().map_err(bad)? {
        budget(deadline)?;
        let entry = entry.map_err(bad)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| bad("nonUTF8 root entry"))?;
        if name == "tmp" {
            continue;
        }
        let ack = files
            .get(&name)
            .ok_or_else(|| bad(format!("unacknowledged final entry: {name}")))?;
        let data = regular_read(&root, &name)?;
        let hash = format!("{:x}", Sha256::digest(&data));
        if ack["sha256"] != hash
            || ack["bytes"] != json!(data.len())
            || id(&ack["identity"])? != identity(root.symlink_metadata(&name).map_err(bad)?)
        {
            return Err(bad(
                "final bytes/size/identity differ from physical publication record",
            ));
        }
        let media = if name.ends_with(".png") {
            let image = image::load_from_memory(&data).map_err(bad)?;
            if image.width() != 1440
                || image.height() != 900
                || image.color() != image::ColorType::Rgb8
            {
                return Err(bad("final PNG dimensions/color mismatch"));
            }
            json!({"width":1440,"height":900,"color":"rgb8"})
        } else if name == "export.json" {
            serde_json::from_slice::<Value>(&data).map_err(bad)?;
            json!("json")
        } else {
            return Err(bad("unexpected final filename"));
        };
        actual.push(json!({"filename":name,"sha256":hash,"bytes":data.len(),"media":media}));
    }
    if files.as_object().is_some_and(|m| m.len() != actual.len()) {
        return Err(bad("missing acknowledged final file"));
    }
    if tmp.entries().map_err(bad)?.next().is_some() {
        return Err(bad("postjoin TMP is not empty"));
    }
    budget(deadline)?;
    Ok(
        json!({"checked":true,"valid":true,"files":actual,"tmp_empty":true,"own_stages_removed_after_forced_join":removed,"root_identity":root_id,"tmp_identity":tmp_id}),
    )
}

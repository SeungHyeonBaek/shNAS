use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::fd::AsRawFd,
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloneMethod { Reflink, Copy }

pub fn clone_file(source:&Path,target:&Path)->Result<CloneMethod>{
    let source_meta=fs::symlink_metadata(source)?;
    if source_meta.file_type().is_symlink()||!source_meta.is_file(){bail!("storage-source-invalid")}
    let src=File::open(source)?;
    let dst=OpenOptions::new().read(true).write(true).create_new(true).open(target)?;
    let rc=unsafe{libc::ioctl(dst.as_raw_fd(),0x4004_9409u32 as _,src.as_raw_fd())};
    if rc==0{dst.sync_all()?;return Ok(CloneMethod::Reflink)}
    let error=io::Error::last_os_error();
    drop(dst);
    let _=fs::remove_file(target);
    if !matches!(error.raw_os_error(),Some(libc::EOPNOTSUPP)|Some(libc::ENOTTY)|Some(libc::EXDEV)|Some(libc::EINVAL)){
        return Err(error.into())
    }
    let mut input=File::open(source)?;
    let mut output=OpenOptions::new().write(true).create_new(true).open(target)?;
    io::copy(&mut input,&mut output)?;
    output.sync_all()?;
    Ok(CloneMethod::Copy)
}

pub fn profile_for_filesystem(filesystem:&str)->Value{
    let fs=filesystem.to_ascii_lowercase();
    let native_snapshot=matches!(fs.as_str(),"btrfs"|"zfs");
    let reflink=matches!(fs.as_str(),"btrfs"|"xfs"|"bcachefs");
    json!({
        "filesystem":fs,
        "capabilities":{
            "native_snapshot":native_snapshot,
            "reflink":reflink,
            "native_checksum":matches!(fs.as_str(),"btrfs"|"zfs"|"bcachefs"),
            "native_scrub":matches!(fs.as_str(),"btrfs"|"zfs"|"bcachefs"),
            "send_receive":matches!(fs.as_str(),"btrfs"|"zfs")
        }
    })
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn capability_profiles_are_explicit(){
        assert_eq!(profile_for_filesystem("btrfs")["capabilities"]["native_snapshot"],true);
        assert_eq!(profile_for_filesystem("ext4")["capabilities"]["native_snapshot"],false);
        assert_eq!(profile_for_filesystem("xfs")["capabilities"]["reflink"],true);
    }
    #[test]
    fn clone_file_preserves_bytes(){
        let dir=tempfile::tempdir().unwrap();let source=dir.path().join("source");let target=dir.path().join("target");fs::write(&source,b"shnas-storage-backend").unwrap();let _=clone_file(&source,&target).unwrap();assert_eq!(fs::read(target).unwrap(),b"shnas-storage-backend");
    }
}

use anyhow::{bail, Context, Result};
use percent_encoding::percent_decode_str;
use std::{fs, path::{Component, Path, PathBuf}};

pub fn decode_path(raw: &str) -> Result<String> {
    Ok(percent_decode_str(raw).decode_utf8().context("invalid-percent-encoding")?.replace('\\', "/"))
}

pub fn safe_path(root: &Path, raw: &str) -> Result<PathBuf> {
    let decoded = decode_path(raw)?;
    if decoded.contains('\0') { bail!("invalid-path"); }
    let rel = Path::new(&decoded);
    if rel.is_absolute() { bail!("invalid-path"); }
    for c in rel.components() {
        match c { Component::ParentDir | Component::RootDir | Component::Prefix(_) => bail!("invalid-path"), _ => {} }
    }
    let root = fs::canonicalize(root).or_else(|_| { fs::create_dir_all(root)?; fs::canonicalize(root) })?;
    let mut candidate = root.clone();
    for c in rel.components() {
        match c { Component::Normal(part) => candidate.push(part), Component::CurDir => {}, _ => bail!("invalid-path") }
    }
    // Canonicalize the nearest existing ancestor and require it to remain under root.
    let mut ancestor = candidate.as_path();
    while !ancestor.exists() { ancestor = ancestor.parent().ok_or_else(|| anyhow::anyhow!("invalid-path"))?; }
    let canon = fs::canonicalize(ancestor)?;
    if canon != root && !canon.starts_with(&root) { bail!("path-outside-root"); }
    Ok(candidate)
}

pub fn valid_name(name: &str) -> Result<&str> {
    if name.is_empty() || matches!(name, "." | "..") || name.contains('/') || name.contains('\\') || name.contains('\0') { bail!("invalid-name"); }
    Ok(name)
}

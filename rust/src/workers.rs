use anyhow::{bail, Result};
pub async fn run_notification() -> Result<()> { bail!("notification worker not yet ported") }
pub async fn run_archive_dedup() -> Result<()> { bail!("archive/dedup worker not yet ported") }
pub async fn run_media() -> Result<()> { bail!("media worker not yet ported") }
pub async fn run_maintenance(_args: Vec<String>) -> Result<()> { bail!("maintenance controller not yet ported") }

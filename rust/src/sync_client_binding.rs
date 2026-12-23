//! A folder's authenticated account binding survives credential rotation.
//! A cursor expiry may start a new bootstrap, but cannot adopt another account.
use super::*;

pub(super) const STATE_NAME: &str = "principal-v2.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct PrincipalBinding {
    version: u8,
    server: String,
    scope: String,
    remote_root: String,
    principal_id: String,
    namespace_tag: String,
}

fn hex_field(value: &Value, key: &str, length: usize) -> Result<String> {
    value[key].as_str().filter(|value| value.len() == length
        && value.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)))
        .map(str::to_owned).with_context(|| format!(
            "server is missing the authenticated sync {key} binding; update the server before synchronizing this folder"))
}

impl PrincipalBinding {
    fn from_capabilities(server: &str, scope: &str, remote_root: &str, capabilities: &Value) -> Result<Self> {
        let principal_id = hex_field(capabilities, "principal_id", 64)?;
        let namespace_tag = if scope == "home" {
            hex_field(capabilities, "home_namespace_tag", 32)?
        } else {
            Sha256::digest(scope.as_bytes())[..16].iter().map(|byte| format!("{byte:02x}")).collect()
        };
        Ok(Self {
            version: 2,
            server: server.to_owned(),
            scope: scope.to_owned(),
            remote_root: remote_root.to_owned(),
            principal_id,
            namespace_tag,
        })
    }

    pub(super) fn check_file_id(&self, scope: &str, file_id: &str) -> Result<()> {
        if self.scope != scope || file_id.split('.').nth(1) != Some(self.namespace_tag.as_str()) {
            bail!("sync file belongs to another authenticated namespace")
        }
        Ok(())
    }
}

fn has_unbound_v2_state(state_dir: &Path) -> Result<bool> {
    for entry in fs::read_dir(state_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if matches!(
            name,
            "checkpoint-v2.json"
                | "feed-pending-v2.json"
                | "upload-v2.json"
                | "retained-local"
                | "legacy-migration-v2.json"
        ) || name.starts_with("download-")
            || name.starts_with("deleting-")
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The caller holds the folder lock. Legacy v1 state is retained without being
/// imported as a trusted baseline; a first v2 pass performs a fresh bootstrap.
pub(super) fn bind(
    state_dir: &Path,
    server: &str,
    scope: &str,
    remote_root: &str,
    capabilities: &Value,
) -> Result<PrincipalBinding> {
    let wanted = PrincipalBinding::from_capabilities(server, scope, remote_root, capabilities)?;
    let path = state_dir.join(STATE_NAME);
    if let Some(bytes) = read_state(&path, 16 * 1024)? {
        let current: PrincipalBinding =
            serde_json::from_slice(&bytes).context("invalid authenticated sync folder binding")?;
        if current != wanted {
            bail!(
                "sync account or namespace changed; use the original account for this folder or pair a new empty folder; existing files and checkpoints were retained"
            )
        }
        return Ok(current);
    }
    if has_unbound_v2_state(state_dir)? {
        bail!(
            "existing sync v2 state has no authenticated account binding; retain this folder and pair a new empty folder instead of adopting its checkpoints"
        )
    }
    let mut bytes = serde_json::to_vec(&wanted)?;
    bytes.push(b'\n');
    write_state(&path, &bytes, 16 * 1024, ".principal-v2.")?;
    Ok(wanted)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn capabilities(principal: char, namespace: char) -> Value {
        json!({"principal_id": principal.to_string().repeat(64),
            "home_namespace_tag": namespace.to_string().repeat(32)})
    }

    #[test]
    fn account_binding_is_durable_and_rejects_rebinding_before_state_changes() {
        let root = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(root.path()).unwrap();
        let initial = capabilities('a', 'b');
        let binding = bind(&state, "https://nas", "home", "", &initial).unwrap();
        let original = fs::read(state.join(STATE_NAME)).unwrap();
        assert_eq!(binding, bind(&state, "https://nas", "home", "", &initial).unwrap());
        for (server, scope, prefix, value) in [
            ("https://nas", "home", "", capabilities('c', 'b')),
            ("https://nas", "home", "", capabilities('a', 'c')),
            ("https://other", "home", "", initial.clone()),
            ("https://nas", "shared", "", initial.clone()),
            ("https://nas", "home", "child", initial.clone()),
        ] {
            assert!(bind(&state, server, scope, prefix, &value).is_err());
            assert_eq!(fs::read(state.join(STATE_NAME)).unwrap(), original);
        }
        #[cfg(unix)]
        assert_eq!(fs::metadata(state.join(STATE_NAME)).unwrap().mode() & 0o777, 0o600);
    }

    #[test]
    fn legacy_state_is_preserved_but_unbound_v2_state_is_never_adopted() {
        let root = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(root.path()).unwrap();
        for name in [MANIFEST_NAME, CURSOR_NAME, UPLOAD_STATE_NAME] {
            fs::write(state.join(name), b"legacy state retained byte for byte").unwrap();
        }
        bind(&state, "https://nas", "home", "", &capabilities('a', 'b')).unwrap();
        for name in [MANIFEST_NAME, CURSOR_NAME, UPLOAD_STATE_NAME] {
            assert_eq!(fs::read(state.join(name)).unwrap(), b"legacy state retained byte for byte");
        }
        for artifact in [
            "checkpoint-v2.json",
            "feed-pending-v2.json",
            "upload-v2.json",
            "download-fixture.json",
            "deleting-fixture.json",
            "retained-local",
            "legacy-migration-v2.json",
        ] {
            let other = tempfile::tempdir().unwrap();
            let private = ensure_state_dir(other.path()).unwrap();
            fs::write(private.join(artifact), b"do not adopt or modify").unwrap();
            assert!(bind(&private, "https://nas", "home", "", &capabilities('a', 'b')).is_err());
            assert!(!private.join(STATE_NAME).exists());
            assert_eq!(fs::read(private.join(artifact)).unwrap(), b"do not adopt or modify");
        }
    }

    #[test]
    fn authenticated_home_tag_is_required_and_does_not_accept_another_home() {
        let root = tempfile::tempdir().unwrap();
        let state = ensure_state_dir(root.path()).unwrap();
        for value in [
            json!({}),
            json!({"principal_id":"a".repeat(64)}),
            json!({"principal_id":"A".repeat(64),"home_namespace_tag":"b".repeat(32)}),
            json!({"principal_id":"a".repeat(64),"home_namespace_tag":"z".repeat(32)}),
        ] {
            assert!(bind(&state, "https://nas", "home", "", &value).is_err());
            assert!(!state.join(STATE_NAME).exists());
        }
        let home = bind(&state, "https://nas", "home", "", &capabilities('a', 'b')).unwrap();
        assert!(home.check_file_id("home", &format!("sf2.{}.YQ", "b".repeat(32))).is_ok());
        assert!(home.check_file_id("home", &format!("sf2.{}.YQ", "c".repeat(32))).is_err());
        assert!(home.check_file_id("shared", &format!("sf2.{}.YQ", "b".repeat(32))).is_err());
    }
}

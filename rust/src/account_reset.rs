//! Lets the owner of the server in again when a password, an authenticator app or a passkey is lost
//! and no other administrator can help.
//!
//! It can only be asked for on the server itself. The answer is the same kind of one-time code an
//! administrator hands out, so the new password never passes through a terminal or its history.
use crate::{auth, config::Config, db, lifecycle, security, security_stepup};
use anyhow::{Result, bail};
use data_encoding::BASE32_NOPAD;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::json;

/// Longer than the hour in which the sign-in page takes only a few attempts,
/// so that whoever used them up can still enter the code afterwards.
const CODE_TTL: i64 = 7200;

pub struct Issued {
    pub username: String,
    pub code: String,
    pub passkeys: usize,
    /// The account can also be opened with the password of a directory (LDAP), which stays as it is.
    pub directory: bool,
}

/// 120 random bits in groups that can be typed from another screen.
fn new_code() -> String {
    let letters = BASE32_NOPAD.encode(&rand::random::<[u8; 15]>());
    in_groups(&letters)
}

fn in_groups(letters: &str) -> String {
    letters.as_bytes().chunks(4).map(String::from_utf8_lossy).collect::<Vec<_>>().join("-")
}

/// The code as it was printed, however it was typed: in small letters, with spaces or without dashes.
pub fn as_printed(typed: &str) -> Option<String> {
    let letters: String =
        typed.chars().filter(|c| *c != '-' && !c.is_whitespace()).map(|c| c.to_ascii_uppercase()).collect();
    (letters.len() == 24 && letters.bytes().all(|b| matches!(b, b'A'..=b'Z' | b'2'..=b'7')))
        .then(|| in_groups(&letters))
}

pub fn issue(config: &Config, username: &str) -> Result<Issued> {
    lifecycle::require_writable(config)?;
    let mut conn = db::open(&config.db)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let found: Option<(String, String, String)> = tx
        .query_row("SELECT id,username,state FROM users WHERE username=? AND guest=0", params![username.trim()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    let Some((user_id, username, state)) = found else { bail!("no account with this name") };
    if matches!(state.as_str(), "disabled" | "retired") {
        bail!("this account is {state}: an administrator has to turn it on first")
    }
    let (code, now) = (new_code(), auth::now());
    let passkeys = security_stepup::forget_factors(&tx, &user_id)?;
    security_stepup::changed_factor(&tx, &user_id, None)?;
    // Without its second factor the old password alone must not open the account.
    tx.execute(
        "UPDATE users SET password_verifier=? WHERE id=?",
        params![security::password_hash(&security::random_token(32)), user_id],
    )?;
    tx.execute(
        "UPDATE password_reset_requests SET state='expired',token_verifier='' WHERE user_id=? AND state IN ('pending','approved')",
        params![user_id],
    )?;
    tx.execute(
        "INSERT INTO password_reset_requests(id,user_id,username,state,token_verifier,token_expires,requested,requested_ip,decided)
         VALUES(?,?,?,'approved',?,?,?,'server',?)",
        params![security::random_token(24), user_id, username, security::password_hash(&code), now + CODE_TTL, now, now],
    )?;
    tx.execute(
        "INSERT INTO audit_log(actor_id,action,path,detail,created) VALUES(NULL,'security.account.server_reset',?,?,?)",
        params![username, json!({"passkeys":passkeys}).to_string(), now],
    )?;
    let directory = match &config.ldap {
        Some(ldap) => tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM ldap_identities WHERE user_id=? AND directory_id=?)",
            params![user_id, ldap.directory_id],
            |r| r.get(0),
        )?,
        None => false,
    };
    tx.commit()?;
    Ok(Issued { username, code, passkeys, directory })
}

/// Tells in the two languages of the product what to do with the code.
pub fn run_cli(config: &Config, username: Option<String>) -> Result<()> {
    let Some(username) = username.filter(|name| !name.trim().is_empty()) else {
        println!(
            "이름을 붙여 다시 실행하면 초기화 코드가 나옵니다. 아직 아무것도 바뀌지 않았습니다.\n\
             Run it again with a name to get a reset code. Nothing has been changed yet.\n\n  \
             docker compose exec web shnas account-reset USERNAME\n\n\
             관리자 / Administrators:"
        );
        let conn = db::open_readonly(&config.db)?;
        let mut admins = conn.prepare(
            "SELECT username FROM users WHERE role='admin' AND guest=0 AND state<>'retired' ORDER BY username",
        )?;
        for name in admins.query_map([], |r| r.get::<_, String>(0))? {
            println!("  {}", name?);
        }
        return Ok(());
    };
    let Issued { username, code, passkeys, directory } = issue(config, &username)?;
    println!(
        "\n  {username}\n  {code}\n\n\
         두 시간 안에 로그인 화면에서 '비밀번호를 잊으셨나요?' → '초기화 코드가 있습니다'를 눌러 이 코드와 새 비밀번호를 입력하세요.\n\
         예전 비밀번호, 인증 앱, 복구 코드, 패스키({passkeys}개)와 로그인한 기기, 앱 연결은 모두 끊었습니다. 파일은 그대로입니다.\n\n\
         Within two hours, open the sign-in page, choose 'Forgot your password?' and then 'I have a reset code', and enter this code with a new password.\n\
         The old password, authenticator app, recovery codes, passkeys ({passkeys}), signed-in devices and app connections have ended. Files are untouched."
    );
    if directory {
        println!(
            "\n이 계정은 디렉터리(LDAP) 비밀번호로도 열리고, 이제 2단계 인증을 묻지 않습니다. 그 비밀번호가 새었을 수 있으면 디렉터리에서도 바꾸세요.\n\
             This account also opens with its directory (LDAP) password, now without a second factor. If that password may be known to others, change it in the directory as well."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_replaces_everything_that_was_lost_and_nothing_of_others() {
        let tmp = tempfile::tempdir().unwrap();
        let mut config = Config::test(tmp.path());
        db::initialize(&config).unwrap();
        let conn = db::open(&config.db).unwrap();
        for (id, name) in [("u-owner", "Owner"), ("u-other", "other")] {
            conn.execute(
                "INSERT INTO users(id,username,role,password_verifier,quota_bytes,state,created) VALUES(?,?,'admin',?,1,'active',1)",
                params![id, name, security::password_hash("OldPassw0rd!")],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO passkeys(id,user_id,credential_id,credential_json,label,created,last_used,revoked) VALUES(?,?,?,'{}','lost',1,0,0)",
                params![id, id, id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO security_credentials(user_id,totp_secret,totp_last_counter,created) VALUES(?,x'01',5,1)",
                params![id],
            )
            .unwrap();
            conn.execute("INSERT INTO recovery_codes(user_id,code_hash,used,created) VALUES(?,?,0,1)", params![id, id])
                .unwrap();
        }
        assert!(issue(&config, "nobody").is_err());
        let first = issue(&config, "owner").unwrap();
        let second = issue(&config, " OWNER ").unwrap();
        assert_eq!((first.username.as_str(), first.passkeys, second.passkeys), ("Owner", 1, 0));
        assert!(first.code != second.code && second.code.len() == 29);
        let left = |id: &str| -> (i64, i64, i64) {
            conn.query_row(
                "SELECT (SELECT count(*) FROM passkeys WHERE user_id=?1 AND revoked=0),
                        (SELECT count(*) FROM security_credentials WHERE user_id=?1 AND totp_secret IS NOT NULL),
                        (SELECT count(*) FROM recovery_codes WHERE user_id=?1)",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap()
        };
        assert_eq!((left("u-owner"), left("u-other")), ((0, 0, 0), (1, 1, 1)));
        let password = |id: &str| -> String {
            conn.query_row("SELECT password_verifier FROM users WHERE id=?", params![id], |r| r.get(0)).unwrap()
        };
        assert!(!security::verify_password("OldPassw0rd!", &password("u-owner")));
        assert!(security::verify_password("OldPassw0rd!", &password("u-other")));
        let remote = "203.0.113.77".parse().unwrap();
        let redeem =
            |code: &str| crate::control::redeem_password_reset(&config, "owner", code, "BrandNewPass9!", remote);
        assert!(redeem(&first.code).is_err(), "only the newest code counts");
        let weak = |code: &str| crate::control::redeem_password_reset(&config, "owner", code, "short", remote);
        for _ in 0..8 {
            assert_eq!(weak(&second.code).unwrap_err().to_string(), "password-too-short", "no attempt is used up");
        }
        assert!(redeem(&second.code[..28]).is_err());
        redeem(&second.code.to_lowercase().replace('-', " ")).unwrap();
        assert!(security::verify_password("BrandNewPass9!", &password("u-owner")));
        assert!(redeem(&second.code).is_err(), "and only once");
        conn.execute("UPDATE users SET state='disabled' WHERE id='u-other'", []).unwrap();
        assert!(issue(&config, "other").is_err());
        assert!(!first.directory);
        conn.execute("UPDATE users SET state='active' WHERE id='u-other'", []).unwrap();
        conn.execute(
            "INSERT INTO ldap_identities(directory_id,subject,user_id,created) VALUES('d','s','u-other',1)",
            [],
        )
        .unwrap();
        assert!(!issue(&config, "other").unwrap().directory, "no directory is set up");
        for (id, expected) in [("another", false), ("d", true)] {
            config.ldap = Some(std::sync::Arc::new(crate::config::LdapConfig {
                directory_id: id.into(),
                url: String::new(),
                starttls: false,
                base_dn: String::new(),
                bind_dn: String::new(),
                bind_password: Default::default(),
                user_filter: String::new(),
                id_attribute: String::new(),
                username_attribute: String::new(),
                display_name_attribute: String::new(),
                email_attribute: String::new(),
                group_attribute: String::new(),
                required_group: None,
                auto_provision: false,
                label: String::new(),
            }));
            assert_eq!(issue(&config, "other").unwrap().directory, expected);
        }
        let waiting = || -> i64 {
            crate::control::request_password_reset(&config, "other", "", remote).unwrap();
            conn.query_row("SELECT count(*) FROM password_reset_requests WHERE state='pending'", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(waiting(), 0, "a code that still works needs no request");
        conn.execute("UPDATE password_reset_requests SET token_expires=1 WHERE state='approved'", []).unwrap();
        assert_eq!(waiting(), 1, "one that ran out does not stop a new request");
    }
}

//! HTTP server settings are validated before opening a database connection.
//! Offline maintenance commands do not require Telegram credentials.
use crate::{Listener, auth, db, profile, raid, seasons};
use anyhow::{Result, ensure};
use std::{env, num::NonZeroU16};

pub struct Settings {
    test: bool,
    pub listen: String,
    pub secret: Vec<u8>,
    pub webhook_secret: String,
    pub telegram_token: Option<String>,
    pub telegram_chat_url: String,
    pub telegram_tunnel_port: Option<NonZeroU16>,
    pub telegram_long_poll: bool,
}

impl Settings {
    pub fn load(test: bool) -> Result<Self> {
        Self::read(test, |key| env::var(key))
    }

    fn read(
        test: bool,
        read: impl Fn(&str) -> std::result::Result<String, env::VarError>,
    ) -> Result<Self> {
        let listen = read("WARZONE_LISTEN").unwrap_or_else(|_| "127.0.0.1:8091".into());
        let secret = match read("WARZONE_AUTH_KEY") {
            Ok(key) => key.into_bytes(),
            Err(_) if test => {
                let mut key = vec![0; 32];
                getrandom::fill(&mut key).map_err(|e| anyhow::anyhow!("{e}"))?;
                key
            }
            Err(_) => anyhow::bail!("Set WARZONE_AUTH_KEY"),
        };
        ensure!(
            secret.len() >= 32,
            "WARZONE_AUTH_KEY must contain at least 32 bytes"
        );
        let webhook_secret = match read("WARZONE_TELEGRAM_WEBHOOK_SECRET") {
            Ok(value) => value,
            Err(_) if test => auth::TEST_WEBHOOK_SECRET.into(),
            Err(_) => anyhow::bail!("Set WARZONE_TELEGRAM_WEBHOOK_SECRET"),
        };
        ensure!(
            (32..=256).contains(&webhook_secret.len())
                && webhook_secret
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "Invalid WARZONE_TELEGRAM_WEBHOOK_SECRET"
        );
        ensure!(
            test || webhook_secret != auth::TEST_WEBHOOK_SECRET,
            "Generate a private webhook secret"
        );
        let telegram_token = read("WARZONE_TELEGRAM_BOT_TOKEN").ok().filter(|token| {
            token.split_once(':').is_some_and(|(id, key)| {
                !id.is_empty()
                    && id.bytes().all(|c| c.is_ascii_digit())
                    && !key.is_empty()
                    && key
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
            })
        });
        let telegram_chat_url = read("WARZONE_TELEGRAM_CHAT_URL")
            .unwrap_or_else(|_| warzone_shared::telegram_links::COMMUNITY_URL.into());
        let telegram_tunnel_port = match read("WARZONE_TELEGRAM_TUNNEL_PORT") {
            Ok(port) => Some(port.parse::<NonZeroU16>().map_err(|_| {
                anyhow::anyhow!("WARZONE_TELEGRAM_TUNNEL_PORT must be a nonzero TCP port")
            })?),
            Err(env::VarError::NotPresent) => None,
            Err(env::VarError::NotUnicode(_)) => {
                anyhow::bail!("Invalid WARZONE_TELEGRAM_TUNNEL_PORT")
            }
        };
        let telegram_long_poll = read("WARZONE_TELEGRAM_LONG_POLL").as_deref() == Ok("1");
        ensure!(
            !telegram_long_poll || (!test && telegram_token.is_some()),
            "WARZONE_TELEGRAM_LONG_POLL requires a production Telegram bot token"
        );
        Ok(Self {
            test,
            listen,
            secret,
            webhook_secret,
            telegram_token,
            telegram_chat_url,
            telegram_tunnel_port,
            telegram_long_poll,
        })
    }

    pub fn start(
        &self,
        db: &mut postgres::Client,
        seed: &str,
        runtime: &tokio::runtime::Runtime,
    ) -> Result<Listener> {
        let mut tx = db.transaction()?;
        schema(&mut tx, self.test)?;
        profile::pack::require_ready(&mut tx, seed)?;
        if !self.test {
            tx.execute(
                "INSERT INTO player_activity_start DEFAULT VALUES ON CONFLICT DO NOTHING",
                &[],
            )?;
        }
        raid::restore_cooldowns(&mut tx, profile::clock())?;
        seasons::initialize(&mut tx, seed, crate::now())
            .map_err(|err| anyhow::anyhow!("Season initialization failed: {}", err.1))?;
        // A bad or occupied address must also roll back season settlement.
        // Keep synchronous PostgreSQL calls outside the Tokio runtime.
        let listener = runtime.block_on(Listener::bind(&self.listen))?;
        tx.commit()?;
        Ok(listener)
    }
}

pub fn schema(tx: &mut postgres::Transaction<'_>, test: bool) -> Result<()> {
    // Serialize schema and season initialization across instances.
    tx.query_one("SELECT pg_advisory_xact_lock(57241801)", &[])?;
    tx.batch_execute(db::SCHEMA)?;
    tx.batch_execute(db::RAID_REPLAY_SCHEMA)?;
    tx.batch_execute(profile::checkpoint::SCHEMA)?;
    if test {
        tx.batch_execute(db::TEST_GRANTS)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(overrides: &[(&str, &str)]) -> Result<Settings> {
        Settings::read(false, |key| {
            if let Some((_, value)) = overrides.iter().find(|(name, _)| *name == key) {
                return Ok((*value).to_owned());
            }
            match key {
                "WARZONE_AUTH_KEY" => Ok("a".repeat(32)),
                "WARZONE_TELEGRAM_WEBHOOK_SECRET" => Ok("b".repeat(32)),
                _ => Err(env::VarError::NotPresent),
            }
        })
    }

    #[test]
    fn api_configuration_rejects_bad_credentials_and_telegram_options_without_a_database() {
        assert!(Settings::read(false, |_| Err(env::VarError::NotPresent)).is_err());
        for (key, value) in [
            ("WARZONE_AUTH_KEY", "short"),
            ("WARZONE_TELEGRAM_WEBHOOK_SECRET", auth::TEST_WEBHOOK_SECRET),
            ("WARZONE_TELEGRAM_WEBHOOK_SECRET", "bad"),
            ("WARZONE_TELEGRAM_TUNNEL_PORT", "0"),
            ("WARZONE_TELEGRAM_LONG_POLL", "1"),
        ] {
            assert!(read(&[(key, value)]).is_err(), "{key}");
        }
        let production = read(&[
            ("WARZONE_TELEGRAM_LONG_POLL", "1"),
            ("WARZONE_TELEGRAM_BOT_TOKEN", "1:sample"),
        ])
        .unwrap();
        assert!(production.telegram_long_poll);
        let local = Settings::read(true, |_| Err(env::VarError::NotPresent)).unwrap();
        assert_eq!(local.secret.len(), 32);
        assert_eq!(local.webhook_secret, auth::TEST_WEBHOOK_SECRET);
    }

    #[test]
    #[ignore = "requires WARZONE_DATABASE_URL for temporary PostgreSQL tables"]
    fn failed_listener_does_not_commit_a_new_receipt_or_settle_an_expired_week() {
        let mut db = db::test_database();
        db.batch_execute("SET search_path TO pg_temp").unwrap();
        let seed = "startup";
        let expired = seasons::initialize(&mut db, seed, 1_600_000_000).unwrap();
        assert!(expired < crate::now());
        let settings = read(&[("WARZONE_LISTEN", "unix:relative")]).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = settings.start(&mut db, seed, &runtime);
        let error = result.err().expect("invalid Unix socket must fail");
        assert!(error.to_string().contains("Unix socket"), "{error:#}");
        assert_eq!(seasons::active(&mut db).unwrap(), expired);
        assert!(
            db.query_opt(
                "SELECT 1 FROM profile_pack_installation UNION ALL SELECT 1 FROM player_activity_start LIMIT 1",
                &[],
            )
            .unwrap()
            .is_none()
        );
    }
}

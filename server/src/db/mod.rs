use postgres::{Config, GenericClient, NoTls, Row, types::ToSql};
use r2d2::{Pool, PooledConnection};
use r2d2_postgres::PostgresConnectionManager;
use std::{env, time::Duration};

pub(crate) const SCHEMA: &str = include_str!("schema.sql");
pub(crate) const RAID_REPLAY_SCHEMA: &str = include_str!("raid_replay.sql");
pub(crate) const TEST_GRANTS: &str = include_str!("test_grants.sql");

pub type Manager = PostgresConnectionManager<NoTls>;
pub type Connection = PooledConnection<Manager>;

/// Small searchable fields from an already decoded save. Persist these in the
/// same statement as state so matchmaking never needs to parse profile JSON.
pub struct ProfileLookup<'a> {
    pub level: i64,
    pub honor: i64,
    pub truce_until: i64,
    pub seed: &'a str,
}
impl<'a> From<&'a warzone_app_client::production::State> for ProfileLookup<'a> {
    fn from(state: &'a warzone_app_client::production::State) -> Self {
        Self {
            level: state.resources["level"],
            honor: state.systems.as_ref().map_or(0, |s| s.integer("honor")),
            truce_until: state.truce_until(),
            seed: &state.seed_sha256,
        }
    }
}

#[macro_export]
macro_rules! params {
    ($($param:expr),* $(,)?) => {
        &[$(&$param as &(dyn postgres::types::ToSql + Sync)),*]
    };
}

pub fn pool() -> anyhow::Result<Pool<Manager>> {
    let mut config: Config = env::var("WARZONE_DATABASE_URL")
        .map_err(|_| anyhow::anyhow!("Set WARZONE_DATABASE_URL"))?
        .parse()?;
    config.connect_timeout(Duration::from_secs(5));
    Ok(Pool::builder()
        .max_size(16)
        .min_idle(Some(1))
        .connection_timeout(Duration::from_secs(5))
        .build(PostgresConnectionManager::new(config, NoTls))?)
}

type SqlParams<'a> = &'a [&'a (dyn ToSql + Sync)];

pub trait QueryRows: GenericClient {
    fn query_row<T>(
        &mut self,
        sql: &str,
        params: SqlParams<'_>,
        map: impl FnOnce(&Row) -> Result<T, postgres::Error>,
    ) -> Result<T, postgres::Error> {
        map(&self.query_one(sql, params)?)
    }

    fn query_optional<T>(
        &mut self,
        sql: &str,
        params: SqlParams<'_>,
        map: impl FnOnce(&Row) -> Result<T, postgres::Error>,
    ) -> Result<Option<T>, postgres::Error> {
        self.query_opt(sql, params)?.as_ref().map(map).transpose()
    }

    fn query_rows<T>(
        &mut self,
        sql: &str,
        params: SqlParams<'_>,
        map: impl FnMut(&Row) -> Result<T, postgres::Error>,
    ) -> Result<Vec<T>, postgres::Error> {
        self.query(sql, params)?.iter().map(map).collect()
    }
}
impl<T: GenericClient> QueryRows for T {}

pub fn lock_account(
    tx: &mut postgres::Transaction<'_>,
    account: &str,
) -> Result<(), postgres::Error> {
    tx.query_one(
        "SELECT pg_advisory_xact_lock(hashtextextended($1, 2))",
        params![account],
    )?;
    Ok(())
}

#[cfg(test)]
pub fn test_database() -> postgres::Client {
    let mut client = postgres::Client::connect(
        &env::var("WARZONE_DATABASE_URL").expect("set WARZONE_DATABASE_URL to a test database"),
        NoTls,
    )
    .unwrap();
    client
        .batch_execute(&SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
        .unwrap();
    client
        .batch_execute(&RAID_REPLAY_SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE"))
        .unwrap();
    client
}

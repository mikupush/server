// Miku Push! Server is the backend behind Miku Push!
// Copyright (C) 2025  Miku Push! Team
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as published by
// the Free Software Foundation, either version 3 of the License, or
// (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU Affero General Public License for more details.
//
// You should have received a copy of the GNU Affero General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

use crate::config::DataBase;
use diesel::PgConnection;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use std::io;

pub type DbPool = Pool<ConnectionManager<PgConnection>>;

const MIGRATIONS: EmbeddedMigrations = embed_migrations!("./migrations");

pub(crate) fn connect(database: &DataBase) -> io::Result<DbPool> {
    let pool = build_database_pool(database).map_err(io::Error::other)?;
    let mut connection = pool.get().map_err(io::Error::other)?;
    connection
        .run_pending_migrations(MIGRATIONS)
        .map_err(io::Error::other)?;
    Ok(pool)
}

#[cfg(test)]
pub fn setup_database_connection(settings: &crate::Settings) -> DbPool {
    // PostgreSQL integration tests retain their original connection defaults.
    connect(&settings.database.clone().unwrap_or_default()).unwrap()
}

pub(crate) fn build_database_pool(database: &DataBase) -> Result<DbPool, r2d2::Error> {
    let manager = ConnectionManager::<PgConnection>::new(database.url());
    Pool::builder().build(manager)
}

pub(crate) struct StorageHealthCheck(Box<dyn Fn() -> bool + Send + Sync>);

impl StorageHealthCheck {
    pub(crate) fn postgres(pool: DbPool) -> Self {
        Self(Box::new(move || check_connection(&pool)))
    }

    pub(crate) fn filesystem(root: std::path::PathBuf) -> Self {
        Self(Box::new(move || std::fs::read_dir(&root).is_ok()))
    }

    pub(crate) fn check(&self) -> bool {
        (self.0)()
    }
}

fn check_connection(pool: &DbPool) -> bool {
    use diesel::RunQueryDsl;
    let mut connection = match pool.get() {
        Ok(connection) => connection,
        Err(error) => {
            tracing::warn!("unable to get database connection from connection pool: {error}");
            return false;
        }
    };
    if let Err(error) = diesel::sql_query("SELECT 1").execute(&mut connection) {
        tracing::warn!("database connection check failed: {error}");
        return false;
    }
    true
}

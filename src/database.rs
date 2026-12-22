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

use crate::config::Settings;
use diesel::r2d2::{ConnectionManager, Pool};
use diesel::PgConnection;
use diesel_migrations::{embed_migrations, EmbeddedMigrations, MigrationHarness};
use std::sync::OnceLock;
use tracing::error;

pub type DbPool = Pool<ConnectionManager<PgConnection>>;

const MIGRATIONS: EmbeddedMigrations = embed_migrations!("./migrations");
static DB_POOL: OnceLock<DbPool> = OnceLock::new();

pub fn setup_database_connection(settings: &Settings) -> DbPool {
    let pool = build_database_pool(settings).unwrap_or_else(|err| {
        error!("Error creating database connection pool: {}", err);
        panic!("Error creating pool: {}", err)
    });

    let mut connection = pool.get().expect("Error connecting to database");

    connection.run_pending_migrations(MIGRATIONS)
        .expect("Error running migrations");

    pool
}

pub(crate) fn build_database_pool(settings: &Settings) -> Result<DbPool, r2d2::Error> {
    let manager = ConnectionManager::<PgConnection>::new(settings.database.url());
    Pool::builder().build(manager)
}

pub fn get_database_connection(settings: &Settings) -> DbPool {
    DB_POOL.get_or_init(|| setup_database_connection(settings)).clone()
}

#[cfg(test)]
pub mod tests {
    use crate::config::Settings;
    use crate::database::{setup_database_connection, DbPool};
    use std::sync::OnceLock;

    static TEST_DB_POOL: OnceLock<DbPool> = OnceLock::new();

    pub fn get_test_database_connection() -> DbPool {
        if let Some(pool) = TEST_DB_POOL.get() {
            return pool.clone();
        }

        let settings = Settings::load(None);
        let pool = setup_database_connection(&settings);
        TEST_DB_POOL.set(pool.clone())
            .expect("database connection pool already set");
        pool
    }
}

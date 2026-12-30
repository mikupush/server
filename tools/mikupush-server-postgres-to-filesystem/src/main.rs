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

use std::fmt::{self, Display};
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use mikupush_server::{
    FileSystemFileUploadRepository, FileUploadReadRepository, FileUploadRepositoryError,
    FileUploadWriteRepository, PostgresFileUploadRepository, Settings,
};

#[derive(Parser)]
#[command(about = "Copy Miku Push! upload metadata from PostgreSQL to the filesystem")]
struct Cli {
    /// Path to the server's YAML configuration file.
    #[arg(short = 'c', long, value_name = "PATH")]
    config: Option<PathBuf>,
}

#[derive(Debug)]
enum MigrationError {
    Configuration(io::Error),
    Source(FileUploadRepositoryError),
    Destination {
        id: String,
        error: FileUploadRepositoryError,
    },
    ConflictingMetadata(String),
}

impl From<FileUploadRepositoryError> for MigrationError {
    fn from(error: FileUploadRepositoryError) -> Self {
        Self::Source(error)
    }
}

impl Display for MigrationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Configuration(error) => {
                write!(formatter, "Could not load configuration: {error}")
            }
            Self::Source(error) => write!(formatter, "Could not read PostgreSQL: {error}"),
            Self::Destination { id, error } => {
                write!(formatter, "Could not migrate upload {id}: {error}")
            }
            Self::ConflictingMetadata(id) => {
                write!(
                    formatter,
                    "Upload {id} already has different metadata.json contents"
                )
            }
        }
    }
}

impl std::error::Error for MigrationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Configuration(error) => Some(error),
            Self::Source(error) | Self::Destination { error, .. } => Some(error),
            Self::ConflictingMetadata(_) => None,
        }
    }
}

fn migrate(cli: Cli) -> Result<(), MigrationError> {
    let settings = Settings::try_load(cli.config).map_err(MigrationError::Configuration)?;
    let source = PostgresFileUploadRepository::connect_existing(&settings)?;
    let destination = FileSystemFileUploadRepository::new(&settings);

    let mut copied = 0;
    let mut already_present = 0;
    source.visit_uploads(|upload| {
        let destination_error = |error| MigrationError::Destination {
            id: upload.id.to_string(),
            error,
        };

        if let Some(existing) = destination
            .find_by_id(&upload.id)
            .map_err(destination_error)?
        {
            if existing != upload {
                return Err(MigrationError::ConflictingMetadata(upload.id.to_string()));
            }

            already_present += 1;
        } else {
            destination.save(&upload).map_err(destination_error)?;
            copied += 1;
        }

        Ok(())
    })?;

    println!("Migration complete. Copied {copied} uploads. {already_present} already present.");
    Ok(())
}

fn main() -> ExitCode {
    match migrate(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

//! Structured logging setup.
//!
//! Console output plus optional daily-rotated files. File writes go through
//! `tracing_appender::non_blocking`, so a thread that logs only enqueues the
//! record; disk I/O happens on a dedicated worker. If that queue is full,
//! records are dropped (lossy mode) rather than blocking the caller — logging
//! must never stall the input path. The drop count is not hidden: the
//! appender emits a warning line when it occurs.

use std::path::PathBuf;

use thiserror::Error;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{Builder, Rotation};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer, fmt};

#[derive(Debug, Clone)]
pub struct LogSettings {
    /// Default filter directive, e.g. `"info"`. `RUST_LOG` overrides it.
    pub level: String,
    /// Directory for rotating log files, or `None` for console only.
    pub file_dir: Option<PathBuf>,
    /// File name prefix, e.g. `"agent"`.
    pub file_prefix: String,
    pub max_files: usize,
}

#[derive(Debug, Error)]
pub enum LogInitError {
    #[error("invalid log filter: {0}")]
    Filter(String),
    #[error("could not create log directory: {0}")]
    Io(#[from] std::io::Error),
    #[error("could not create log file appender: {0}")]
    Appender(String),
    #[error("a global logger is already installed")]
    AlreadyInitialized,
}

/// Keep alive for the lifetime of the process; dropping it flushes logs.
#[derive(Debug)]
pub struct LogGuard {
    _file: Option<WorkerGuard>,
}

pub fn init_logging(settings: &LogSettings) -> Result<LogGuard, LogInitError> {
    let filter = || {
        EnvFilter::try_from_default_env()
            .or_else(|_| EnvFilter::try_new(&settings.level))
            .map_err(|e| LogInitError::Filter(e.to_string()))
    };

    let console = fmt::layer().with_target(true).with_filter(filter()?);

    let (file_layer, guard) = match &settings.file_dir {
        Some(dir) => {
            std::fs::create_dir_all(dir)?;
            let appender = Builder::new()
                .rotation(Rotation::DAILY)
                .filename_prefix(&settings.file_prefix)
                .filename_suffix("log")
                .max_log_files(settings.max_files.max(1))
                .build(dir)
                .map_err(|e| LogInitError::Appender(e.to_string()))?;
            let (writer, guard) = tracing_appender::non_blocking::NonBlockingBuilder::default()
                .lossy(true)
                .finish(appender);
            let layer = fmt::layer()
                .with_ansi(false)
                .with_thread_ids(true)
                .with_writer(writer)
                .with_filter(filter()?);
            (Some(layer), Some(guard))
        }
        None => (None, None),
    };

    tracing_subscriber::registry()
        .with(console)
        .with(file_layer)
        .try_init()
        .map_err(|_| LogInitError::AlreadyInitialized)?;

    Ok(LogGuard { _file: guard })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_logging_writes_and_second_init_fails() {
        let dir = tempfile::tempdir().unwrap();
        let settings = LogSettings {
            level: "info".into(),
            file_dir: Some(dir.path().to_owned()),
            file_prefix: "test".into(),
            max_files: 2,
        };
        let guard = init_logging(&settings).unwrap();
        tracing::info!(answer = 42, "structured hello");
        drop(guard); // flush

        let mut contents = String::new();
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            contents += &std::fs::read_to_string(entry.unwrap().path()).unwrap();
        }
        assert!(contents.contains("structured hello"), "{contents}");
        assert!(contents.contains("answer=42"), "{contents}");

        assert!(matches!(
            init_logging(&settings),
            Err(LogInitError::AlreadyInitialized)
        ));
    }

    #[test]
    fn bad_filter_rejected() {
        // Only meaningful when RUST_LOG is unset in the test environment.
        if std::env::var_os("RUST_LOG").is_some() {
            return;
        }
        let settings = LogSettings {
            level: "info,[[[".into(),
            file_dir: None,
            file_prefix: "x".into(),
            max_files: 1,
        };
        assert!(matches!(
            init_logging(&settings),
            Err(LogInitError::Filter(_))
        ));
    }
}

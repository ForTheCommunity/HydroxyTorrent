use std::{
    fs::{File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use hydroxy_storage_io::android_saf;

const MAX_LOG_FILE_SIZE: u64 = 10 * 1024 * 1024; // 10 MB

struct RotatingFileState {
    path: PathBuf,
    file: std::io::BufWriter<File>,
    bytes_written: u64,
}

#[derive(Clone)]
pub struct RotatingLogWriter {
    tx: std::sync::mpsc::SyncSender<Vec<u8>>,
}

impl RotatingLogWriter {
    pub fn open(path: &Path) -> std::io::Result<Self> {
        let file = if android_saf::is_saf_path_ref(path) {
            android_saf::open_saf_file_with_options(
                &path.to_string_lossy(),
                true,
                true,
                true,
            )?
        } else {
            if let Ok(meta) = std::fs::metadata(path)
                && meta.len() > 0
            {
                let backup = path.with_extension("log.1");
                let _ = std::fs::rename(path, backup);
            }
            OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(path)?
        };

        let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(4096);
        let mut state = RotatingFileState {
            path: path.to_path_buf(),
            file: std::io::BufWriter::with_capacity(64 * 1024, file),
            bytes_written: 0,
        };

        std::thread::Builder::new()
            .name("hydroxide-log-writer".into())
            .spawn(move || {
                while let Ok(buf) = rx.recv() {
                    Self::write_chunk(&mut state, &buf);
                    while let Ok(more) = rx.try_recv() {
                        Self::write_chunk(&mut state, &more);
                    }
                    let _ = state.file.flush();
                }
            })?;

        Ok(Self { tx })
    }

    fn write_chunk(state: &mut RotatingFileState, buf: &[u8]) {
        if state.bytes_written + (buf.len() as u64) > MAX_LOG_FILE_SIZE {
            let _ = state.file.flush();
            let reopened = if android_saf::is_saf_path_ref(&state.path) {
                android_saf::open_saf_file_with_options(
                    &state.path.to_string_lossy(),
                    true,
                    true,
                    true,
                )
            } else {
                let backup = state.path.with_extension("log.1");
                let _ = std::fs::rename(&state.path, backup);
                OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(&state.path)
            };
            if let Ok(new_file) = reopened {
                state.file = std::io::BufWriter::with_capacity(64 * 1024, new_file);
                state.bytes_written = 0;
            }
        }
        if let Ok(n) = state.file.write(buf) {
            state.bytes_written += n as u64;
        }
    }
}

impl Write for RotatingLogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let _ = self.tx.try_send(buf.to_vec());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Clone)]
pub struct SplitLogMakeWriter {
    pub major_file: Option<RotatingLogWriter>,
}

pub enum LogDestination {
    Major { file: Option<RotatingLogWriter> },
    MinorBroadcast(Vec<u8>),
    Discard,
}

impl Write for LogDestination {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            LogDestination::Major { file } => {
                if let Some(w) = file {
                    let _ = w.write(buf);
                }
                Ok(buf.len())
            }
            LogDestination::MinorBroadcast(vec) => {
                vec.extend_from_slice(buf);
                Ok(buf.len())
            }
            LogDestination::Discard => Ok(buf.len()),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Drop for LogDestination {
    fn drop(&mut self) {
        if let LogDestination::MinorBroadcast(buf) = self
            && !buf.is_empty()
        {
            let text = String::from_utf8_lossy(buf);
            let trimmed = text.trim_end_matches(&['\r', '\n'][..]);
            if !trimmed.is_empty() {
                hydroxy_engine::log_broadcast::broadcast_minor_log(trimmed.to_string());
            }
        }
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for SplitLogMakeWriter {
    type Writer = LogDestination;

    fn make_writer(&'a self) -> Self::Writer {
        if hydroxy_engine::log_broadcast::has_subscribers() {
            LogDestination::MinorBroadcast(Vec::with_capacity(128))
        } else {
            LogDestination::Discard
        }
    }

    fn make_writer_for(&'a self, meta: &tracing::Metadata<'_>) -> Self::Writer {
        if meta.target() == "major" {
            LogDestination::Major {
                file: self.major_file.clone(),
            }
        } else if hydroxy_engine::log_broadcast::has_subscribers() {
            LogDestination::MinorBroadcast(Vec::with_capacity(128))
        } else {
            LogDestination::Discard
        }
    }
}

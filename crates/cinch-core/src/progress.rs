use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

use crate::model::{ProgressControl, ProgressEvent};

pub struct ProgressEmitter<'a> {
    pub op_id: String,
    pub phase: String,
    pub archive_name: String,
    pub total_files: usize,
    pub total_bytes: u64,
    pub files_done: usize,
    pub bytes_done: u64,
    pub current_file: String,
    pub file_bytes_done: u64,
    pub file_total_bytes: u64,
    pub control: ProgressControl,
    start: Instant,
    last_emit: Instant,
    callback: &'a mut dyn FnMut(ProgressEvent),
}

impl<'a> ProgressEmitter<'a> {
    pub fn new(
        op_id: String,
        phase: &str,
        archive_name: String,
        total_files: usize,
        total_bytes: u64,
        control: ProgressControl,
        callback: &'a mut dyn FnMut(ProgressEvent),
    ) -> Self {
        let now = Instant::now();
        Self {
            op_id,
            phase: phase.to_string(),
            archive_name,
            total_files,
            total_bytes,
            files_done: 0,
            bytes_done: 0,
            current_file: String::new(),
            file_bytes_done: 0,
            file_total_bytes: 0,
            control,
            start: now,
            last_emit: now - Duration::from_secs(1),
            callback,
        }
    }

    pub fn begin_file(&mut self, name: &str, file_size: u64) -> Result<(), String> {
        self.check()?;
        self.current_file = name.to_string();
        self.file_bytes_done = 0;
        self.file_total_bytes = file_size;
        self.emit(true);
        Ok(())
    }

    pub fn add_bytes(&mut self, delta: u64) -> Result<(), String> {
        self.check()?;
        self.bytes_done = self.bytes_done.saturating_add(delta);
        self.file_bytes_done = self.file_bytes_done.saturating_add(delta);
        self.emit(false);
        Ok(())
    }

    pub fn finish_file(&mut self) {
        self.files_done = self.files_done.saturating_add(1);
        self.file_bytes_done = self.file_total_bytes;
        self.emit(false);
    }

    pub fn emit_terminal(&mut self, phase: &str, note: &str) {
        self.phase = phase.to_string();
        if !note.is_empty() {
            self.current_file = note.to_string();
        }
        if phase == "done" {
            self.bytes_done = self.bytes_done.max(self.total_bytes);
            self.files_done = self.files_done.max(self.total_files);
            self.file_bytes_done = self.file_total_bytes;
        }
        self.emit(true);
    }

    pub fn check(&mut self) -> Result<(), String> {
        if self.control.is_paused() {
            self.emit(true);
            while self.control.is_paused() {
                if self.control.is_cancelled() {
                    return Err("Operation cancelled by user.".to_string());
                }
                std::thread::sleep(Duration::from_millis(60));
            }
            self.emit(true);
        }
        if self.control.is_cancelled() {
            return Err("Operation cancelled by user.".to_string());
        }
        Ok(())
    }

    pub fn emit(&mut self, force: bool) {
        let now = Instant::now();
        if !force && now.duration_since(self.last_emit) < Duration::from_millis(40) {
            return;
        }
        self.last_emit = now;
        let elapsed_ms = self.start.elapsed().as_millis() as u64;
        let elapsed_secs = (elapsed_ms as f64 / 1000.0).max(0.001);
        let speed_bps = self.bytes_done as f64 / elapsed_secs;

        let percent = if self.phase == "done" {
            100.0
        } else if self.total_bytes > 0 {
            ((self.bytes_done as f64 / self.total_bytes as f64) * 100.0).clamp(0.0, 99.9) as f32
        } else if self.total_files > 0 {
            ((self.files_done as f64 / self.total_files as f64) * 100.0).clamp(0.0, 99.9) as f32
        } else {
            0.0
        };

        let file_percent = if self.phase == "done" {
            100.0
        } else if self.file_total_bytes > 0 {
            ((self.file_bytes_done as f64 / self.file_total_bytes as f64) * 100.0)
                .clamp(0.0, 100.0) as f32
        } else {
            percent
        };

        let eta_ms = if self.phase == "done" {
            Some(0)
        } else if speed_bps > 100.0 && self.total_bytes > self.bytes_done {
            let rem = (self.total_bytes - self.bytes_done) as f64;
            Some(((rem / speed_bps) * 1000.0) as u64)
        } else {
            None
        };

        (self.callback)(ProgressEvent {
            op_id: self.op_id.clone(),
            phase: self.phase.clone(),
            archive_name: self.archive_name.clone(),
            current_file: self.current_file.clone(),
            files_done: self.files_done,
            total_files: self.total_files,
            bytes_done: self.bytes_done,
            total_bytes: self.total_bytes,
            file_bytes_done: self.file_bytes_done,
            file_total_bytes: self.file_total_bytes,
            percent,
            file_percent,
            speed_bps,
            elapsed_ms,
            eta_ms,
            paused: self.control.is_paused(),
        });
    }
}

/// Streams from `reader` into `writer` in 64 KiB chunks while updating `emitter` and honoring pause/cancel.
pub fn copy_with_progress<R: Read + ?Sized, W: Write + ?Sized>(
    reader: &mut R,
    writer: &mut W,
    emitter: &mut ProgressEmitter<'_>,
) -> Result<u64, String> {
    let mut buf = [0u8; 65536];
    let mut written = 0u64;
    loop {
        emitter.check()?;
        let n = reader.read(&mut buf).map_err(|e| format!("Read error: {e}"))?;
        if n == 0 {
            break;
        }
        writer
            .write_all(&buf[..n])
            .map_err(|e| format!("Write error: {e}"))?;
        written += n as u64;
        emitter.add_bytes(n as u64)?;
    }
    Ok(written)
}

/// Streams a `Read` into an `io::Write` sink for testing / hashing with progress.
pub fn read_to_hash_with_progress<R: Read + ?Sized, F: FnMut(&[u8])>(
    reader: &mut R,
    mut on_chunk: F,
    emitter: &mut ProgressEmitter<'_>,
) -> Result<u64, String> {
    let mut buf = [0u8; 65536];
    let mut read_total = 0u64;
    loop {
        emitter.check()?;
        let n = reader.read(&mut buf).map_err(|e| format!("Read error: {e}"))?;
        if n == 0 {
            break;
        }
        on_chunk(&buf[..n]);
        read_total += n as u64;
        emitter.add_bytes(n as u64)?;
    }
    Ok(read_total)
}

pub fn ensure_io_err(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, msg)
}

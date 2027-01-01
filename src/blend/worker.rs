//! A single local Blender process per input, with one frame in flight.
//! User filenames never appear in Python code or a shell command.
use super::SceneInfo;
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Command, Stdio},
};
use tempfile::TempDir;

pub(super) struct Worker {
    child: Child,
    stdout: BufReader<ChildStdout>,
    dir: TempDir,
}

impl Worker {
    pub fn open(path: &Path) -> Result<(Self, SceneInfo)> {
        let dir = tempfile::tempdir()?;
        let script = dir.path().join("render.py");
        fs::write(&script, include_str!("render.py"))?;
        let mut child = Command::new(ironshot::cycles::Settings::default().blender)
            .args([
                "--background",
                "--factory-startup",
                "--disable-autoexec",
                "--offline-mode",
                "--python-exit-code",
                "1",
                "--python",
            ])
            .arg(script)
            .arg("--")
            .arg(std::path::absolute(path)?)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("Install Blender 4.2+ and set IRONSHOT_BLENDER to the executable")?;
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut worker = Self { child, stdout, dir };
        worker.expect("IRONSHOT_READY")?;
        let info = serde_json::from_slice(&fs::read(worker.dir.path().join("scene.json"))?)?;
        Ok((worker, info))
    }

    pub fn configure(&self, job: Value) -> Result<PathBuf> {
        fs::write(self.dir.path().join("job.json"), serde_json::to_vec(&job)?)?;
        Ok(self.dir.path().join(if job["exr"] == true {
            "frame.exr"
        } else {
            "frame.png"
        }))
    }

    pub fn render(&mut self, frame: u32) -> Result<()> {
        writeln!(self.child.stdin.as_mut().unwrap(), "{frame}")?;
        self.expect("IRONSHOT_FRAME")
    }

    fn expect(&mut self, marker: &str) -> Result<()> {
        let mut tail = VecDeque::new();
        let mut line = Vec::new();
        loop {
            line.clear();
            if self.stdout.read_until(b'\n', &mut line)? == 0 {
                let status = self.child.wait()?;
                bail!(
                    "Blender exited with {status}\n{}",
                    tail.into_iter().collect::<String>()
                );
            }
            let text = String::from_utf8_lossy(&line);
            if text.trim() == marker {
                return Ok(());
            }
            if let Some(device) = text.strip_prefix("IRONSHOT_DEVICE ") {
                eprint!("Cycles device: {device}");
            }
            if tail.len() == 12 {
                tail.pop_front();
            }
            tail.push_back(text.into_owned());
        }
    }

    pub fn finish(mut self) -> Result<()> {
        drop(self.child.stdin.take());
        std::io::copy(&mut self.stdout, &mut std::io::sink())?;
        let status = self.child.wait()?;
        ensure!(status.success(), "Blender exited with {status}");
        Ok(())
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.child.stdin.is_some() {
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
    }
}

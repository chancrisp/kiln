//! The programs the harness runs: Kiln's own binary, Pandoc and LibreOffice.
//! Every child has no window and a time limit.

use std::ffi::OsString;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What a finished child left.
pub struct Done {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `cmd` with no window, and kills it if it runs past `limit`.
pub fn run(cmd: &mut Command, limit: Duration) -> Result<Done, String> {
    cmd.creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("could not start: {e}"))?;
    let mut out = child.stdout.take().expect("piped");
    let mut err = child.stderr.take().expect("piped");
    let out_reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = out.read_to_end(&mut v);
        v
    });
    let err_reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err.read_to_end(&mut v);
        v
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() > limit => {
                // `soffice.com` starts the program that does the work, which
                // outlives it unless the whole tree of this child is ended.
                let _ = Command::new("taskkill")
                    .args(["/F", "/T", "/PID", &child.id().to_string()])
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(format!("could not wait: {e}")),
        }
    };
    let stdout = String::from_utf8_lossy(&out_reader.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err_reader.join().unwrap_or_default()).into_owned();
    match status {
        Some(s) => Ok(Done {
            ok: s.success(),
            stdout,
            stderr,
        }),
        None => Err(format!("timed out after {} s", limit.as_secs())),
    }
}

/// The programs on this PC.
pub struct Tools {
    pub kiln: PathBuf,
    pub pandoc: Option<PathBuf>,
    pub soffice: Option<PathBuf>,
    /// The LibreOffice profile folder, as a `file:///` URL.
    pub profile: String,
}

impl Tools {
    pub fn find(work: &Path) -> Tools {
        // KILN_TEST_NO_HELPERS is read only by a debug or test-hooks build.
        // In a release build it is ignored, and the helpers would do the
        // work that is being measured as Kiln's own.
        if !cfg!(debug_assertions) {
            panic!(
                "the harness needs a debug build: a release build of kiln ignores KILN_TEST_NO_HELPERS"
            );
        }
        let pandoc = std::env::var_os("LOCALAPPDATA")
            .map(|l| PathBuf::from(l).join("Pandoc").join("pandoc.exe"))
            .filter(|p| p.is_file())
            .or_else(|| which("pandoc.exe"));
        let soffice = Some(PathBuf::from(
            r"C:\Program Files\LibreOffice\program\soffice.com",
        ))
        .filter(|p| p.is_file());
        let profile = format!(
            "file:///{}",
            work.join("lo-profile").to_string_lossy().replace('\\', "/")
        );
        Tools {
            kiln: PathBuf::from(env!("CARGO_BIN_EXE_kiln")),
            pandoc,
            soffice,
            profile,
        }
    }

    /// Kiln's own engine: `kiln convert input ext -o dir` with the helper
    /// programs hidden from it. Returns the files it wrote.
    pub fn kiln_convert(
        &self,
        input: &Path,
        ext: &str,
        dir: &Path,
    ) -> Result<Vec<PathBuf>, String> {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(&self.kiln);
        cmd.arg("convert")
            .arg(input)
            .arg(ext)
            .arg("-o")
            .arg(dir)
            .env("KILN_TEST_NO_HELPERS", "1");
        let done = run(&mut cmd, Duration::from_secs(240))?;
        if !done.ok {
            let line = done.stderr.lines().find(|l| !l.trim().is_empty());
            return Err(format!("kiln failed: {}", line.unwrap_or("no message")));
        }
        let files: Vec<PathBuf> = done.stdout.lines().map(PathBuf::from).collect();
        if files.is_empty() {
            return Err("kiln wrote no file".to_string());
        }
        Ok(files)
    }

    fn pandoc_run(&self, args: &[OsString]) -> Result<Done, String> {
        let exe = self.pandoc.as_ref().ok_or("no Pandoc")?;
        let mut cmd = Command::new(exe);
        cmd.args(args);
        let done = run(&mut cmd, Duration::from_secs(90))?;
        if done.ok {
            Ok(done)
        } else {
            let line = done.stderr.lines().find(|l| !l.trim().is_empty());
            Err(format!("pandoc failed: {}", line.unwrap_or("no message")))
        }
    }

    /// Pandoc's conversion of `input` (of Pandoc format `from`) to `out`. The
    /// document goes through Pandoc's own AST with its metadata emptied: Pandoc
    /// prints a title, author and date into the body of an HTML, EPUB or ODT
    /// file, where Kiln keeps them in the file's properties, as its spec says.
    pub fn pandoc_convert(
        &self,
        input: &Path,
        from: &str,
        to: &str,
        out: &Path,
    ) -> Result<(), String> {
        let mut ast = self.pandoc_json(input, from)?;
        ast["meta"] = serde_json::json!({});
        let parent = out.parent().ok_or("no folder")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let json = parent.join("ast.json");
        std::fs::write(&json, ast.to_string()).map_err(|e| e.to_string())?;
        let mut args: Vec<OsString> = ["-f", "json", "-t", to, "--wrap=none", "-o"]
            .iter()
            .map(OsString::from)
            .collect();
        args.push(out.into());
        args.push(json.into());
        if matches!(to, "html5" | "epub3") {
            args.push("--standalone".into());
            args.push("--metadata=pagetitle:Reference".into());
        }
        self.pandoc_run(&args).map(|_| ())
    }

    fn pandoc_read(&self, input: &Path, from: &str, to: &str) -> Result<String, String> {
        let mut args: Vec<OsString> = ["-f", from, "-t", to, "--wrap=none"]
            .iter()
            .map(OsString::from)
            .collect();
        args.push(input.into());
        self.pandoc_run(&args).map(|d| d.stdout)
    }

    /// The plain text Pandoc reads from `input`.
    pub fn pandoc_text(&self, input: &Path, from: &str) -> Result<String, String> {
        self.pandoc_read(input, from, "plain")
    }

    /// Pandoc's AST of `input`.
    pub fn pandoc_json(&self, input: &Path, from: &str) -> Result<serde_json::Value, String> {
        let json = self.pandoc_read(input, from, "json")?;
        serde_json::from_str(&json).map_err(|e| format!("pandoc's JSON: {e}"))
    }

    /// LibreOffice converts `files` to `target` (a type, or `type:Filter name`)
    /// into `outdir`, in one run. `infilter` opens them with one filter.
    pub fn soffice_batch(
        &self,
        files: &[PathBuf],
        target: &str,
        infilter: Option<&str>,
        outdir: &Path,
    ) -> Result<(), String> {
        let exe = self.soffice.as_ref().ok_or("no LibreOffice")?;
        if files.is_empty() {
            return Ok(());
        }
        std::fs::create_dir_all(outdir).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(exe);
        cmd.env("SAL_DISABLE_DEFAULTPRINTER", "1")
            .env("SAL_DISABLE_PRINTERLIST", "1")
            .arg(format!("-env:UserInstallation={}", self.profile))
            .args(["--headless", "--norestore", "--nologo"]);
        if let Some(f) = infilter {
            cmd.arg(format!("--infilter={f}"));
        }
        cmd.arg("--convert-to")
            .arg(target)
            .arg("--outdir")
            .arg(outdir);
        cmd.args(files);
        let limit = Duration::from_secs(120 + 25 * files.len() as u64);
        let done = run(&mut cmd, limit)?;
        if done.ok {
            Ok(())
        } else {
            let first = done.stderr.lines().next().unwrap_or("");
            Err(format!("soffice failed: {first}"))
        }
    }
}

fn which(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    })
}

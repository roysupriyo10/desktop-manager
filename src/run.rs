//! Starting other programs.

use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};

/// Starts a program that outlives this one, with nothing of this one's attached to it.
pub fn detached(command: &[String], folder: Option<&str>) -> Result<()> {
    let (program, args) = command.split_first().context("nothing to run")?;
    let mut child = Command::new(program);
    child
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(folder) = folder {
        child.current_dir(folder);
    }
    // SAFETY: setsid is safe to call between fork and exec, and touches no memory of ours.
    unsafe {
        child.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    child
        .spawn()
        .with_context(|| format!("starting {program}"))?;
    Ok(())
}

/// Runs a program to its end and returns what it printed.
pub fn output(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .with_context(|| format!("running {program}"))?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        bail!("{program} {}: {}", args.join(" "), error.trim());
    }
    Ok(String::from_utf8(output.stdout)?)
}

pub fn words(command: &[&str]) -> Vec<String> {
    command.iter().map(|word| word.to_string()).collect()
}

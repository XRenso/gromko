//! Start with the computer: a file in the autostart folder that every desktop reads.

use crate::{lang::tr, update};
use anyhow::{Context, Result};
use std::{fs, io::ErrorKind, path::PathBuf};

fn file() -> PathBuf {
    super::config_home().join("autostart/gromko.desktop")
}

pub fn enabled() -> bool {
    file().exists()
}

pub fn set(on: bool) -> Result<()> {
    let change = || -> Result<()> {
        let file = file();
        if on {
            if let Some(dir) = file.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::write(&file, entry(&update::exe()?.to_string_lossy()))?;
        } else if let Err(e) = fs::remove_file(&file)
            && e.kind() != ErrorKind::NotFound
        {
            return Err(e.into());
        }
        Ok(())
    };
    change().context(tr!("cannot change autostart"))
}

/// There was no version with another name on Linux.
pub fn migrate() -> Result<()> {
    Ok(())
}

/// With sound at once and without a window.
fn entry(exe: &str) -> String {
    let mut path = String::new();
    for c in exe.chars() {
        match c {
            // The file format takes one backslash away, and the command line takes the other one.
            '"' | '`' | '$' => path += "\\\\",
            '\\' => path += "\\\\\\",
            '%' => path.push('%'),
            _ => {}
        }
        path.push(c);
    }
    format!("[Desktop Entry]\nType=Application\nName=Gromko\nExec=\"{path}\" --start --tray\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_survives_strange_paths() {
        let line = |exe| entry(exe).lines().nth(3).unwrap().to_owned();
        assert_eq!(
            line("/home/me/My Apps/gromko"),
            r#"Exec="/home/me/My Apps/gromko" --start --tray"#
        );
        assert_eq!(line("/a$b/5%"), r#"Exec="/a\\$b/5%%" --start --tray"#);
    }
}

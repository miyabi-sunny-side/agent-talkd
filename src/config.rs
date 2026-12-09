use std::{
    env,
    ffi::OsString,
    net::{Ipv4Addr, SocketAddr},
    num::NonZeroU16,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use tracing::level_filters::LevelFilter;

pub struct Config {
    pub http_addr: SocketAddr,
    pub home: PathBuf,
    pub data_dir: PathBuf,
    pub projects_dir: PathBuf,
    pub herdr_socket: PathBuf,
    pub task_server_url: Option<String>,
    pub log_level: LevelFilter,
}

impl Config {
    pub fn discover() -> Result<Self> {
        let home = PathBuf::from(env::var_os("HOME").context("HOME is required")?);
        let port = parse_port(env::var("PORT"))?;
        let http_addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
        let data_dir =
            resolve_data_dir(&home, env::var_os("DATA_DIR"), env::var_os("XDG_DATA_HOME"));
        let projects_dir = resolve_projects_dir(&home, env::var_os("PROJECTS_DIR"));
        let task_server_url = env::var("TASK_SERVER_URL")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        Ok(Self {
            http_addr,
            herdr_socket: herdr_socket(
                &home,
                env::var_os("HERDR_SOCKET_PATH"),
                env::var_os("HERDR_SESSION"),
            ),
            data_dir,
            projects_dir,
            home,
            task_server_url,
            log_level: match env::var("LOG_LEVEL").as_deref() {
                Ok("off") => LevelFilter::OFF,
                Ok("error") => LevelFilter::ERROR,
                Ok("warn") => LevelFilter::WARN,
                Ok("debug") => LevelFilter::DEBUG,
                Ok("trace") => LevelFilter::TRACE,
                _ => LevelFilter::INFO,
            },
        })
    }
}

fn resolve_data_dir(
    home: &Path,
    data_dir: Option<OsString>,
    xdg_data_home: Option<OsString>,
) -> PathBuf {
    match (
        data_dir.filter(|s| !s.is_empty()),
        xdg_data_home.filter(|s| !s.is_empty()),
    ) {
        (Some(dir), _) => dir.into(),
        (None, Some(xdg)) => PathBuf::from(xdg).join("agent-talk"),
        (None, None) => home.join(".local/share/agent-talk"),
    }
}

fn resolve_projects_dir(home: &Path, projects_dir: Option<OsString>) -> PathBuf {
    match projects_dir.filter(|s| !s.is_empty()) {
        Some(dir) => dir.into(),
        None => home.join("projects"),
    }
}

/// Herdr's documented socket precedence after the CLI-only `--session` flag:
/// `HERDR_SOCKET_PATH`, then `HERDR_SESSION`, then the default session.
fn herdr_socket(home: &Path, socket: Option<OsString>, session: Option<OsString>) -> PathBuf {
    let config = home.join(".config/herdr");
    match (
        socket.filter(|s| !s.is_empty()),
        session.filter(|s| !s.is_empty()),
    ) {
        (Some(socket), _) => socket.into(),
        (None, Some(session)) => config.join("sessions").join(session).join("herdr.sock"),
        (None, None) => config.join("herdr.sock"),
    }
}

fn parse_port(value: Result<String, env::VarError>) -> Result<u16> {
    match value {
        Err(env::VarError::NotPresent) => Ok(5002),
        value => {
            let value = value.context("PORT must be a number from 1 to 65535")?;
            anyhow::ensure!(
                !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()),
                "PORT must be a number from 1 to 65535"
            );
            value
                .parse::<NonZeroU16>()
                .map(NonZeroU16::get)
                .context("PORT must be a number from 1 to 65535")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn herdr_socket_follows_the_documented_precedence() {
        let home = std::path::Path::new("/home/user");
        assert_eq!(
            herdr_socket(home, None, None),
            PathBuf::from("/home/user/.config/herdr/herdr.sock")
        );
        assert_eq!(
            herdr_socket(home, None, Some("work".into())),
            PathBuf::from("/home/user/.config/herdr/sessions/work/herdr.sock")
        );
        assert_eq!(
            herdr_socket(home, Some("/run/h.sock".into()), Some("work".into())),
            PathBuf::from("/run/h.sock")
        );
        assert_eq!(
            herdr_socket(home, Some("".into()), Some("".into())),
            PathBuf::from("/home/user/.config/herdr/herdr.sock"),
            "empty variables are unset"
        );
    }

    #[test]
    fn port_defaults_only_when_absent_and_accepts_the_full_range() {
        assert_eq!(parse_port(Err(env::VarError::NotPresent)).unwrap(), 5002);
        for port in [1, 5002, 65535] {
            assert_eq!(parse_port(Ok(port.to_string())).unwrap(), port);
        }
    }

    #[test]
    fn data_dir_prefers_explicit_then_xdg_then_home_local_share() {
        let home = std::path::Path::new("/home/user");
        assert_eq!(
            resolve_data_dir(home, None, None),
            PathBuf::from("/home/user/.local/share/agent-talk"),
            "defaults to ~/.local/share/agent-talk"
        );
        assert_eq!(
            resolve_data_dir(home, None, Some("/var/data".into())),
            PathBuf::from("/var/data/agent-talk"),
            "uses XDG_DATA_HOME/agent-talk when set"
        );
        assert_eq!(
            resolve_data_dir(home, Some("/srv/talk".into()), Some("/var/data".into())),
            PathBuf::from("/srv/talk"),
            "DATA_DIR overrides XDG_DATA_HOME"
        );
        assert_eq!(
            resolve_data_dir(home, Some("".into()), Some("".into())),
            PathBuf::from("/home/user/.local/share/agent-talk"),
            "empty env vars are treated as unset"
        );
    }

    #[test]
    fn projects_dir_prefers_explicit_then_home_projects() {
        let home = std::path::Path::new("/home/user");
        assert_eq!(
            resolve_projects_dir(home, None),
            PathBuf::from("/home/user/projects"),
            "defaults to ~/projects"
        );
        assert_eq!(
            resolve_projects_dir(home, Some("".into())),
            PathBuf::from("/home/user/projects"),
            "empty PROJECTS_DIR falls back to ~/projects"
        );
        assert_eq!(
            resolve_projects_dir(home, Some("/srv/repos".into())),
            PathBuf::from("/srv/repos"),
            "uses explicit PROJECTS_DIR when set"
        );
    }
}

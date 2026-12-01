use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

pub(crate) fn config_home() -> PathBuf {
    match env::var_os("XDG_CONFIG_HOME") {
        Some(val) if !val.is_empty() && Path::new(&val).is_absolute() => PathBuf::from(val),
        _ => home().join(".config"),
    }
}

pub(crate) fn plugin_config_dir() -> PathBuf {
    env::var("HERDR_PLUGIN_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| config_home().join("herdr/plugins/config/herdr-navigator"))
}

pub(crate) fn migrate_legacy_plugin_config() {
    let current = plugin_config_dir();
    let legacy = config_home().join("herdr/plugins/config/herdr-picker-plus");
    if current != legacy {
        let _ = copy_missing_files(&legacy, &current);
    }
}

fn copy_missing_files(from: &Path, to: &Path) -> io::Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let destination = to.join(entry.file_name());
        if entry.file_type()?.is_file() && !destination.exists() {
            fs::copy(entry.path(), destination)?;
        }
    }
    Ok(())
}
/// Herdr's own `config.toml`: `$XDG_CONFIG_HOME/herdr/config.toml`, else
/// `~/.config/herdr/config.toml`. Read live (not cached) so tests that set
/// `XDG_CONFIG_HOME` see the change.
pub(crate) fn herdr_config_path() -> PathBuf {
    env::var("XDG_CONFIG_HOME")
        .map(|xdg| Path::new(&xdg).join("herdr/config.toml"))
        .unwrap_or_else(|_| home().join(".config/herdr/config.toml"))
}

/// Herdr's `config.toml`, parsed; `None` when it is missing or invalid TOML.
pub(crate) fn herdr_config() -> Option<toml::Value> {
    fs::read_to_string(herdr_config_path())
        .ok()?
        .parse::<toml::Value>()
        .ok()
}

pub(crate) fn herdr_plus_projects_dir() -> PathBuf {
    config_home().join("herdr/plugins/config/cloudmanic.herdr-plus/projects")
}
pub(crate) fn herdr_plus_quick_actions_dir() -> PathBuf {
    config_home().join("herdr/plugins/config/cloudmanic.herdr-plus/quick-actions")
}
/// Cached: `HOME` is fixed for the process, and the row renderer asks for it
/// once per visible path per frame.
pub(crate) fn home() -> PathBuf {
    static HOME: OnceLock<PathBuf> = OnceLock::new();
    HOME.get_or_init(|| {
        env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/"))
    })
    .clone()
}
pub(crate) fn expand_path(s: &str) -> PathBuf {
    if let Some(rest) = s.strip_prefix("~/") {
        home().join(rest)
    } else if s == "~" {
        home()
    } else {
        PathBuf::from(s.replace("$HOME", &home().display().to_string()))
    }
}
pub(crate) fn basename(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("workspace")
        .to_string()
}
pub(crate) fn canonical_str(path: &Path) -> Option<String> {
    fs::canonicalize(path).ok().map(|p| p.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        ffi::OsString,
        sync::{Mutex, MutexGuard},
        time::{SystemTime, UNIX_EPOCH},
    };

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvGuard {
        _lock: MutexGuard<'static, ()>,
        xdg_config_home: Option<OsString>,
        plugin_config_dir: Option<OsString>,
    }

    impl EnvGuard {
        fn acquire() -> Self {
            let lock = ENV_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            Self {
                _lock: lock,
                xdg_config_home: env::var_os("XDG_CONFIG_HOME"),
                plugin_config_dir: env::var_os("HERDR_PLUGIN_CONFIG_DIR"),
            }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.xdg_config_home {
                Some(val) => env::set_var("XDG_CONFIG_HOME", val),
                None => env::remove_var("XDG_CONFIG_HOME"),
            }
            match &self.plugin_config_dir {
                Some(val) => env::set_var("HERDR_PLUGIN_CONFIG_DIR", val),
                None => env::remove_var("HERDR_PLUGIN_CONFIG_DIR"),
            }
        }
    }

    #[test]
    fn xdg_config_home_respected() {
        let _guard = EnvGuard::acquire();
        let xdg = env::temp_dir().join("herdr-navigator-xdg-config-home");
        assert!(xdg.is_absolute());

        env::remove_var("HERDR_PLUGIN_CONFIG_DIR");
        env::set_var("XDG_CONFIG_HOME", &xdg);

        assert_eq!(config_home(), xdg);
        assert_eq!(
            plugin_config_dir(),
            xdg.join("herdr/plugins/config/herdr-navigator")
        );
        assert_eq!(
            herdr_plus_projects_dir(),
            xdg.join("herdr/plugins/config/cloudmanic.herdr-plus/projects")
        );
        assert_eq!(
            herdr_plus_quick_actions_dir(),
            xdg.join("herdr/plugins/config/cloudmanic.herdr-plus/quick-actions")
        );

        let override_dir = env::temp_dir().join("herdr-navigator-plugin-override");
        env::set_var("HERDR_PLUGIN_CONFIG_DIR", &override_dir);
        assert_eq!(plugin_config_dir(), override_dir);
        assert_eq!(
            herdr_plus_projects_dir(),
            xdg.join("herdr/plugins/config/cloudmanic.herdr-plus/projects")
        );
        assert_eq!(
            herdr_plus_quick_actions_dir(),
            xdg.join("herdr/plugins/config/cloudmanic.herdr-plus/quick-actions")
        );
    }

    #[test]
    fn relative_xdg_ignored() {
        let _guard = EnvGuard::acquire();
        env::remove_var("HERDR_PLUGIN_CONFIG_DIR");

        let default_config = home().join(".config");
        for relative in ["relative/xdg/config", ".config", ""] {
            env::set_var("XDG_CONFIG_HOME", relative);
            assert_eq!(config_home(), default_config);
            assert_eq!(
                plugin_config_dir(),
                default_config.join("herdr/plugins/config/herdr-navigator")
            );
            assert_eq!(
                herdr_plus_projects_dir(),
                default_config.join("herdr/plugins/config/cloudmanic.herdr-plus/projects")
            );
            assert_eq!(
                herdr_plus_quick_actions_dir(),
                default_config.join("herdr/plugins/config/cloudmanic.herdr-plus/quick-actions")
            );
        }

        env::remove_var("XDG_CONFIG_HOME");
        assert_eq!(config_home(), default_config);
    }

    #[test]
    fn legacy_config_files_copy_without_overwriting_new_values() {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let old = env::temp_dir().join(format!("herdr-navigator-old-{suffix}"));
        let new = env::temp_dir().join(format!("herdr-navigator-new-{suffix}"));
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(old.join("config.toml"), "old").unwrap();
        fs::write(old.join("jump-back-workspace"), "w1").unwrap();
        fs::write(new.join("config.toml"), "new").unwrap();

        copy_missing_files(&old, &new).unwrap();

        assert_eq!(fs::read_to_string(new.join("config.toml")).unwrap(), "new");
        assert_eq!(
            fs::read_to_string(new.join("jump-back-workspace")).unwrap(),
            "w1"
        );
        let _ = fs::remove_dir_all(old);
        let _ = fs::remove_dir_all(new);
    }
}

/// Reported paths remain text even when they happen to name a process-host file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OwnedPath {
    Process {
        owner: crate::navigation::ProcessHostRef,
        path: PathBuf,
    },
    Reported {
        scope: crate::model::ServerScope,
        text: String,
        home: Option<String>,
    },
}
impl OwnedPath {
    pub(crate) fn process(path: PathBuf) -> Self {
        Self::Process {
            owner: crate::navigation::ProcessHostRef,
            path,
        }
    }
    pub(crate) fn reported(scope: &crate::model::ServerScope, text: &str) -> Option<Self> {
        (!text.is_empty()).then(|| Self::Reported {
            scope: scope.clone(),
            text: text.into(),
            home: None,
        })
    }
    pub(crate) fn process_path(&self) -> Result<&Path, String> {
        match self {
            Self::Process { path, .. } => Ok(path),
            Self::Reported { .. } => {
                Err("reported server path is not a process filesystem path".into())
            }
        }
    }
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Process { path, .. } => path.display().to_string(),
            Self::Reported { text, .. } => text.clone(),
        }
    }
    pub(crate) fn display(&self) -> String {
        let text = self.text();
        let owner_home = match self {
            Self::Process { .. } => Some(home().display().to_string()),
            Self::Reported { home, .. } => home.clone(),
        };
        if let Some(home) = owner_home.filter(|home| !home.is_empty() && home != "/") {
            if text == home {
                return "~".into();
            }
            if let Some(rest) = text.strip_prefix(&format!("{home}/")) {
                return format!("~/{rest}");
            }
        }
        text
    }
}

#[cfg(test)]
mod ownership_tests {
    use super::*;
    use crate::{model::ServerScope, navigation::NavigationContext};

    #[test]
    fn foreign_paths_cannot_cross_the_process_filesystem_interface() {
        let scope = ServerScope::ephemeral(1);
        for text in [
            "~",
            "~/repo",
            "$HOME/repo",
            "/tmp",
            &home().display().to_string(),
        ] {
            let path = OwnedPath::reported(&scope, text).unwrap();
            assert!(path.process_path().is_err());
            assert_eq!(path.text(), text);
            assert_eq!(path.display(), text);
        }
        assert!(OwnedPath::reported(&scope, "").is_none());
    }

    #[test]
    fn only_an_explicit_owner_home_shortens_a_reported_path() {
        let path = OwnedPath::Reported {
            scope: ServerScope::ephemeral(1),
            text: "/owner/home/repo".into(),
            home: Some("/owner/home".into()),
        };
        assert_eq!(path.display(), "~/repo");
        assert!(path.process_path().is_err());
    }

    #[test]
    fn process_paths_keep_filesystem_access_but_do_not_imply_server_ownership() {
        let path = OwnedPath::process(std::env::temp_dir());
        assert!(path.process_path().unwrap().is_dir());
        assert!(NavigationContext::unmanaged().reuse_key(&path).is_err());
        assert!(NavigationContext::colocated().reuse_key(&path).is_ok());
    }
}

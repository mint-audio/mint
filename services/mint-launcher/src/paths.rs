use std::path::{Path, PathBuf};

/// Every file the launcher manages lives below one root folder.
#[derive(Clone, Debug)]
pub struct Home {
    pub root: PathBuf,
}

impl Home {
    pub fn resolve(flag: Option<PathBuf>) -> Self {
        let root = flag
            .or_else(|| std::env::var_os("MINT_HOME").map(PathBuf::from))
            .unwrap_or_else(|| home_dir().join("mint-server"));
        let root = if root.is_absolute() {
            root
        } else {
            std::env::current_dir().unwrap_or_default().join(root)
        };
        Self { root }
    }

    pub fn join(&self, part: &str) -> PathBuf {
        self.root.join(part)
    }

    pub fn config_dir(&self) -> PathBuf {
        self.join("config")
    }
    pub fn settings_file(&self) -> PathBuf {
        self.join("config/mint.toml")
    }
    pub fn secrets_file(&self) -> PathBuf {
        self.join("config/mint.env")
    }
    pub fn admin_password_file(&self) -> PathBuf {
        self.join("config/admin-password")
    }
    /// Cloudflare Tunnel connector token (0600); read only by cloudflared via --token-file.
    pub fn tunnel_token_file(&self) -> PathBuf {
        self.join("config/cloudflared-token")
    }
    /// The session of the account signed in with `mint youtube login`. The plugin owns it; backups keep it.
    pub fn youtube_cookies(&self) -> PathBuf {
        self.join("config/youtube-cookies.txt")
    }
    /// Where plugins come from, with the key each place signs with (0600: an address can hold a password).
    pub fn plugin_sources(&self) -> PathBuf {
        self.join("config/plugin-sources.json")
    }
    /// Which plugins were installed from there. Backups keep both files, but not the programs.
    pub fn plugin_list(&self) -> PathBuf {
        self.join("config/plugins.json")
    }
    /// Whether a new Mint still has to get its first plugin (`starter.rs`).
    pub fn starter_plugin(&self) -> PathBuf {
        self.join("config/starter-plugin")
    }
    /// Which parts of Mint have gone on as plugins (`moved.rs`).
    pub fn moved(&self) -> PathBuf {
        self.join("config/moved")
    }
    /// Installed plugins: `<id>/<version>/`, and `<id>/current` for the one in use.
    pub fn plugins(&self) -> PathBuf {
        self.join("plugins")
    }
    pub fn bin(&self) -> PathBuf {
        self.join("bin")
    }
    pub fn launcher(&self) -> PathBuf {
        self.join("bin/mint")
    }
    pub fn src(&self) -> PathBuf {
        self.join("src")
    }
    pub fn releases(&self) -> PathBuf {
        self.join("releases")
    }
    pub fn current(&self) -> PathBuf {
        self.join("current")
    }
    pub fn previous(&self) -> PathBuf {
        self.join("previous")
    }
    pub fn build(&self) -> PathBuf {
        self.join("build")
    }
    pub fn worktree(&self) -> PathBuf {
        self.join("build/worktree")
    }
    /// Where the Android and Windows apps are built, apart from the server's, which each update wipes.
    pub fn apps_worktree(&self) -> PathBuf {
        self.join("build/apps")
    }
    pub fn app_builds(&self) -> PathBuf {
        self.join("data/app-builds.json")
    }
    /// Held while apps are built.
    pub fn apps_lock(&self) -> PathBuf {
        self.join("run/apps.lock")
    }
    pub fn data(&self) -> PathBuf {
        self.join("data")
    }
    pub fn postgres_data(&self) -> PathBuf {
        self.join("data/postgres")
    }
    pub fn redis_data(&self) -> PathBuf {
        self.join("data/redis")
    }
    pub fn caddy_data(&self) -> PathBuf {
        self.join("data/caddy")
    }
    pub fn backups(&self) -> PathBuf {
        self.join("data/backups")
    }
    /// Nightly copies, apart from the ones updates make so neither pushes the other out.
    pub fn nightly(&self) -> PathBuf {
        self.join("data/nightly")
    }
    pub fn backup_status(&self) -> PathBuf {
        self.join("data/backup-status.json")
    }
    /// What the supervisor tells the browser's Health page.
    pub fn server_status(&self) -> PathBuf {
        self.join("run/server-status.json")
    }
    /// Where the plugins that run here listen, for mintd; holds their tokens.
    pub fn local_plugins(&self) -> PathBuf {
        self.join("run/plugins.json")
    }
    /// What plugins with a `link` have yet to hear, which mintd keeps beside that list.
    pub fn link(&self) -> PathBuf {
        self.join("run/link")
    }
    /// There while an administrator wants the update installed tonight.
    pub fn update_request(&self) -> PathBuf {
        self.join("run/update-request")
    }
    /// Held while a copy is written or put back.
    pub fn backup_lock(&self) -> PathBuf {
        self.join("run/backup.lock")
    }
    /// The Android and Windows apps members can download.
    pub fn phone_app(&self) -> PathBuf {
        self.join("data/app")
    }
    pub fn library_default(&self) -> PathBuf {
        self.join("data/music/library")
    }
    pub fn acquired(&self) -> PathBuf {
        self.join("data/music/acquired")
    }
    pub fn cache(&self) -> PathBuf {
        self.join("cache")
    }
    pub fn analysis_scratch(&self) -> PathBuf {
        self.join("cache/analysis")
    }
    pub fn acquisition_scratch(&self) -> PathBuf {
        self.join("cache/acquisition")
    }
    pub fn ytmusic_cache(&self) -> PathBuf {
        self.join("cache/ytmusic")
    }
    /// Pictures, lyrics and DJ lines.
    pub fn kept(&self) -> PathBuf {
        self.join("cache/kept")
    }
    /// The last list of each source.
    pub fn source_lists(&self) -> PathBuf {
        self.join("cache/plugin-sources")
    }
    /// What a plugin that is a feature, or has a `link`, keeps for itself. It stays when the plugin goes.
    pub fn plugin_data(&self) -> PathBuf {
        self.join("data/plugins")
    }
    /// The key of the source that the plugin with that data came from.
    pub fn plugin_maker(&self, id: &str) -> PathBuf {
        self.plugin_data().join(format!(".from-{id}"))
    }
    /// What a plugin can fetch again.
    pub fn plugin_cache(&self, id: &str) -> PathBuf {
        self.cache().join("plugins").join(id)
    }
    pub fn mp3_cache(&self) -> PathBuf {
        self.join("cache/mp3")
    }
    /// Songs split for Sing.
    /// Transitions between songs, made once each.
    pub fn mix(&self) -> PathBuf {
        self.cache().join("mix")
    }

    /// Songs that a release from before split for singing along.
    pub fn sing(&self) -> PathBuf {
        self.join("cache/sing")
    }
    pub fn logs(&self) -> PathBuf {
        self.join("logs")
    }
    pub fn log(&self, service: &str) -> PathBuf {
        self.join(&format!("logs/{service}.log"))
    }
    pub fn run(&self) -> PathBuf {
        self.join("run")
    }
    pub fn pid_file(&self, service: &str) -> PathBuf {
        self.join(&format!("run/{service}.pid"))
    }
    /// What a service read when it started (`plugins.rs`).
    pub fn started(&self, service: &str) -> PathBuf {
        self.join(&format!("run/{service}.started"))
    }
    pub fn tools(&self) -> PathBuf {
        self.join("tools")
    }
    pub fn run_lock(&self) -> PathBuf {
        self.join("run/ops.lock")
    }

    /// Release directory selected by the `current` symlink, if any.
    pub fn current_release(&self) -> Option<PathBuf> {
        std::fs::canonicalize(self.current()).ok()
    }
    pub fn previous_release(&self) -> Option<PathBuf> {
        std::fs::canonicalize(self.previous()).ok()
    }

    pub fn ensure_layout(&self) -> std::io::Result<()> {
        for dir in [
            self.config_dir(),
            self.bin(),
            self.releases(),
            self.build(),
            self.data(),
            self.backups(),
            self.redis_data(),
            self.join("data/music"),
            self.phone_app(),
            self.library_default(),
            self.acquired(),
            self.cache(),
            self.ytmusic_cache(),
            self.kept(),
            self.mp3_cache(),
            self.logs(),
            self.run(),
            self.tools(),
        ] {
            std::fs::create_dir_all(&dir)?;
        }
        for private in [
            self.config_dir(),
            self.run(),
            self.analysis_scratch(),
            self.acquisition_scratch(),
            self.backups(),
            self.nightly(),
        ] {
            std::fs::create_dir_all(&private)?;
            set_mode(&private, 0o700)?;
        }
        Ok(())
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn set_mode(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// Writes a file atomically with the given mode, never exposing partial content.
pub fn write_private(path: &Path, contents: &[u8], mode: u32) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("tmp-write");
    let _ = std::fs::remove_file(&tmp);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)?;
    file.write_all(contents)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)
}

/// Replaces a symlink atomically.
pub fn switch_symlink(link: &Path, target: &Path) -> std::io::Result<()> {
    let tmp = link.with_extension("tmp-link");
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(target, &tmp)?;
    std::fs::rename(&tmp, link)
}

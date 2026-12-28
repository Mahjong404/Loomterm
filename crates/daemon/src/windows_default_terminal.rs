//! The user's Loomterm default-terminal selection and its COM activation paths.

use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    path::{Path, PathBuf},
    process::{Child, Command},
};

use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};

use crate::windows_registry as registry;

pub(crate) const TERMINAL: &str = "{C8601324-6EED-4078-81BD-8EC105A7CD3D}";
const CONSOLE: &str = "{2EACA947-7F5F-4CFA-BA87-8F7FBEEFBE69}";
const PROXY: &str = "{3171DE52-6EFA-4AEF-8A9F-D02BD67E7A4F}";
const INTERFACES: [&str; 3] = [
    "{E686C757-9A35-4A1C-B3CE-0BCC8B5C69F4}",
    "{6F23DA90-15C5-4203-9DB0-64E73F1B1B00}",
    "{746E6BC0-AB05-4E38-AB14-71E86763141F}",
];
const STARTUP: &str = r"Console\%%Startup";
const STATE: &str = r"Software\Loomterm\DefaultTerminal";
const CLASSES: &str = r"Software\Classes";
const LEGACY_HOST: &str = "loomterm-legacy-handoff.exe";
const PACKAGED_HOST: &str = "loomterm-handoff.exe";
const SERVICE_EXE: &str = "loomterm-service.exe";
const GUI_EXE: &str = "loomterm-desktop.exe";
const CONSOLE_EXE: &str = "OpenConsole.exe";
const PROXY_DLL: &str = "OpenConsoleProxy.dll";

#[derive(Clone)]
pub struct Application {
    folder: PathBuf,
    host: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Selection {
    Ours,
    OtherCopy(String),
    Elsewhere,
}

pub(crate) fn production_root() -> anyhow::Result<PathBuf> {
    Ok(dirs::data_local_dir()
        .context("platform has no local data directory")?
        .join("Loomterm")
        .join("daemon"))
}

impl Application {
    pub fn installed() -> anyhow::Result<Self> {
        let program = std::env::current_exe()?;
        let mut folder = program.parent().context("Loomterm has no directory")?;
        if folder
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("bin"))
            && folder
                .parent()
                .is_some_and(|root| root.join(SERVICE_EXE).is_file())
        {
            folder = folder
                .parent()
                .context("Loomterm install root is missing")?;
        }
        // The v0.1.0 install root contains the service and desktop side by
        // side. Legacy builds retain their historical filenames.
        let host = if folder.join(LEGACY_HOST).is_file() || folder.join(".fingerprint").is_dir() {
            LEGACY_HOST
        } else {
            PACKAGED_HOST
        };
        Ok(Self {
            folder: folder.into(),
            host,
        })
    }

    pub(crate) fn for_daemon(root: &Path) -> anyhow::Result<Option<Self>> {
        if root != production_root()? {
            return Ok(None);
        }
        let application = Self::installed()?;
        Ok(application.available().then_some(application))
    }

    pub fn available(&self) -> bool {
        [
            self.host,
            SERVICE_EXE,
            GUI_EXE,
            "loomterm-updater.exe",
            CONSOLE_EXE,
            PROXY_DLL,
            "conpty.dll",
        ]
        .iter()
        .all(|file| self.folder.join(file).is_file())
    }

    pub fn selection(&self) -> anyhow::Result<Selection> {
        selection(&Keys::SYSTEM, &self.host_command())
    }

    pub fn owns_registration(&self) -> anyhow::Result<bool> {
        Ok(registry::text(STATE, Some("Owner"))?
            .is_some_and(|owner| owner.eq_ignore_ascii_case(self.host_command())))
    }

    pub(crate) fn enabled(&self) -> anyhow::Result<bool> {
        if !selected_pair(&Keys::SYSTEM)? {
            return Ok(false);
        }
        let Some(owner) = registry::text(STATE, Some("Owner"))? else {
            return Ok(false);
        };
        Ok(registry::text(&terminal_key(&Keys::SYSTEM), None)?
            .is_some_and(|value| value.eq_ignore_ascii_case(&owner)))
    }

    pub fn make_default(&self) -> anyhow::Result<()> {
        ensure_system_profile()?;
        let _lock = lock_registration()?;
        ensure!(
            self.available(),
            "Loomterm's Windows Handoff binaries are missing"
        );
        enable(&Keys::SYSTEM, &self.folder, self.host_command())
    }

    pub fn restore_default(&self) -> anyhow::Result<()> {
        ensure_system_profile()?;
        let _lock = lock_registration()?;
        restore(&Keys::SYSTEM, &self.host_command())
    }

    pub fn restore_if_owned(&self) -> anyhow::Result<()> {
        ensure_system_profile()?;
        let _lock = lock_registration()?;
        if self.owns_registration()? {
            restore(&Keys::SYSTEM, &self.host_command())?;
        }
        Ok(())
    }

    pub(crate) fn launch_gui(&self) -> std::io::Result<Child> {
        Command::new(self.folder.join(GUI_EXE))
            .env_remove("LOOMTERM_ROOT")
            .spawn()
    }

    fn host_command(&self) -> OsString {
        command(&self.folder.join(self.host))
    }
}

fn lock_registration() -> anyhow::Result<File> {
    let folder = production_root()?;
    fs::create_dir_all(&folder)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(folder.join("default-terminal.lock"))
        .context("open default-terminal registration lock")?;
    file.try_lock()
        .context("default-terminal registration is busy")?;
    Ok(file)
}

fn ensure_system_profile() -> anyhow::Result<()> {
    ensure!(
        std::env::var_os("LOOMTERM_ROOT").is_none(),
        "default terminal settings are unavailable in an isolated Loomterm profile"
    );
    Ok(())
}

struct Keys<'a> {
    classes: &'a str,
    startup: &'a str,
    state: &'a str,
    merged_classes: bool,
}

impl Keys<'_> {
    const SYSTEM: Self = Self {
        classes: CLASSES,
        startup: STARTUP,
        state: STATE,
        merged_classes: true,
    };
}

fn command(exe: &Path) -> OsString {
    let mut command = OsString::from("\"");
    command.push(exe);
    command.push("\"");
    command
}

fn terminal_key(keys: &Keys) -> String {
    format!(r"{}\CLSID\{TERMINAL}\LocalServer32", keys.classes)
}

fn selection(keys: &Keys, expected: &OsStr) -> anyhow::Result<Selection> {
    if !selected_pair(keys)? {
        return Ok(Selection::Elsewhere);
    }
    let found = registry::text(&terminal_key(keys), None)?;
    Ok(match found {
        Some(found) if found.eq_ignore_ascii_case(expected) => Selection::Ours,
        Some(found) => Selection::OtherCopy(found.to_string_lossy().into()),
        None => Selection::OtherCopy(String::new()),
    })
}

fn selected_pair(keys: &Keys) -> anyhow::Result<bool> {
    Ok(registry::text(keys.startup, Some("DelegationTerminal"))?
        .is_some_and(|value| value.eq_ignore_ascii_case(TERMINAL))
        && registry::text(keys.startup, Some("DelegationConsole"))?
            .is_some_and(|value| value.eq_ignore_ascii_case(CONSOLE)))
}

#[derive(Deserialize, Serialize)]
struct Change {
    key: String,
    name: Option<String>,
    former: Option<Vec<u16>>,
    installed: Vec<u16>,
}

impl Change {
    fn plan(key: String, name: Option<&str>, value: &OsStr) -> anyhow::Result<Self> {
        use std::os::windows::ffi::OsStrExt as _;
        let former = registry::text(&key, name)?.map(|value| value.encode_wide().collect());
        Ok(Self {
            key,
            name: name.map(str::to_owned),
            former,
            installed: value.encode_wide().collect(),
        })
    }

    fn apply(&self) -> anyhow::Result<()> {
        use std::os::windows::ffi::OsStringExt as _;
        registry::set(
            &self.key,
            self.name.as_deref(),
            &OsString::from_wide(&self.installed),
        )
    }

    fn restore(&self) -> anyhow::Result<()> {
        use std::os::windows::ffi::OsStringExt as _;
        let current = registry::text(&self.key, self.name.as_deref())?;
        if current.as_deref() != Some(OsString::from_wide(&self.installed).as_os_str()) {
            return Ok(());
        }
        match &self.former {
            Some(former) => registry::set(
                &self.key,
                self.name.as_deref(),
                &OsString::from_wide(former),
            ),
            None => registry::delete_named_value(&self.key, self.name.as_deref()),
        }
    }
}

fn enable(keys: &Keys, folder: &Path, host: OsString) -> anyhow::Result<()> {
    match selection(keys, &host)? {
        Selection::Ours => return Ok(()),
        Selection::OtherCopy(_) => {
            anyhow::bail!("restore the default terminal in the other Loomterm installation first")
        }
        Selection::Elsewhere => {}
    }
    ensure!(
        registry::text(keys.state, Some("Owner"))?.is_none(),
        "restore this Loomterm installation's previous default-terminal registration first"
    );
    let mut changes = vec![Change::plan(terminal_key(keys), None, &host)?];
    let console = format!(r"CLSID\{CONSOLE}\LocalServer32");
    let proxy = format!(r"CLSID\{PROXY}\InProcServer32");
    for (key, name, value) in [
        (console, None, command(&folder.join(CONSOLE_EXE))),
        (proxy.clone(), None, folder.join(PROXY_DLL).into_os_string()),
        (proxy, Some("ThreadingModel"), "Both".into()),
    ]
    .into_iter()
    .chain(INTERFACES.map(|interface| {
        (
            format!(r"Interface\{interface}\ProxyStubClsid32"),
            None,
            PROXY.into(),
        )
    })) {
        let user_key = format!(r"{}\{key}", keys.classes);
        let present = if keys.merged_classes {
            registry::class_text(&key, name)?
        } else {
            registry::text(&user_key, name)?
        };
        if present.is_none() {
            changes.push(Change::plan(user_key, name, &value)?);
        } else if key.starts_with("Interface\\") {
            ensure!(
                present.is_some_and(|present| present.eq_ignore_ascii_case(&value)),
                "the registered Windows console handoff proxy uses a different CLSID"
            );
        }
    }
    for (name, value) in [
        ("DelegationConsole", CONSOLE),
        ("DelegationTerminal", TERMINAL),
    ] {
        changes.push(Change::plan(
            keys.startup.into(),
            Some(name),
            value.as_ref(),
        )?);
    }
    // Record all values before publishing the selection. Unfinished registration is recoverable.
    registry::set(
        keys.state,
        Some("Changes"),
        serde_json::to_string(&changes)?.as_ref(),
    )?;
    registry::set(keys.state, Some("Owner"), &host)?;
    if let Err(error) = changes.iter().try_for_each(Change::apply) {
        return match restore(keys, &host) {
            Ok(()) => Err(error),
            Err(rollback) => Err(error.context(format!(
                "default terminal rollback also failed: {rollback:#}"
            ))),
        };
    }
    Ok(())
}

fn restore(keys: &Keys, host: &OsStr) -> anyhow::Result<()> {
    let Some(owner) = registry::text(keys.state, Some("Owner"))? else {
        return Ok(());
    };
    ensure!(
        owner.eq_ignore_ascii_case(host),
        "default-terminal registration belongs to another copy"
    );
    let changes = registry::text(keys.state, Some("Changes"))?
        .context("default-terminal registration is missing its restore data")?;
    let changes = serde_json::from_str::<Vec<Change>>(&changes.to_string_lossy())?;
    let restore_console = {
        use std::os::windows::ffi::OsStrExt as _;
        let previous = changes
            .iter()
            .find(|change| {
                change.key == keys.startup && change.name.as_deref() == Some("DelegationTerminal")
            })
            .context("default-terminal registration is missing its previous selection")?;
        let selected = registry::text(keys.startup, Some("DelegationTerminal"))?;
        selected
            .as_deref()
            .is_some_and(|value| value.eq_ignore_ascii_case(TERMINAL))
            || selected
                .as_deref()
                .map(|value| value.encode_wide().collect::<Vec<_>>())
                == previous.former
    };
    for change in changes.iter().rev() {
        if !restore_console
            && change.key == keys.startup
            && change.name.as_deref() == Some("DelegationConsole")
        {
            continue;
        }
        change.restore()?;
    }
    registry::delete_value(keys.state, "Owner")?;
    registry::delete_value(keys.state, "Changes")
}

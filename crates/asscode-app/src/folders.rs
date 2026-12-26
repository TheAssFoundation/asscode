//! The owner's folders: the one policy the desktop manages (`~/.config/asscode/policies/folders.toml`). The Folders
//! page adds and removes folders and switches them read-only; nobody edits TOML. Other settings in the file (hidden
//! files, commands, MCP servers) are kept as they are. Every change is checked by the real policy loader before it
//! counts; a change the loader refuses is rolled back.
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    path::{Path, PathBuf},
};

const HEADER: &str = "# Your folders, managed by AssCode's Folders page (add and remove folders there).\n";

/// One folder as the page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub path: PathBuf,
    pub read_only: bool,
}

/// Where things are: the home folder (to keep it and its private folders out) and the managed policy file.
#[derive(Clone, Debug)]
pub struct Places {
    pub home: PathBuf,
    pub policy: PathBuf,
}

impl Places {
    /// `$XDG_CONFIG_HOME/asscode/policies/folders.toml` (default `~/.config/...`).
    pub fn from_env() -> Result<Self> {
        // Tests run in parallel in one process and share its environment: a test that has not set a private config
        // folder must get none, never the owner's real one.
        #[cfg(test)]
        if std::env::var_os("XDG_CONFIG_HOME").is_none_or(|config| !PathBuf::from(config).starts_with("/tmp")) {
            anyhow::bail!("tests never use the owner's real config (no private XDG_CONFIG_HOME under /tmp)");
        }
        let home = PathBuf::from(std::env::var_os("HOME").context("no home folder")?);
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        Ok(Self { policy: config.join("asscode/policies/folders.toml"), home })
    }

    #[cfg(test)]
    fn under(home: &Path) -> Self {
        Self { home: home.to_path_buf(), policy: home.join(".config/asscode/policies/folders.toml") }
    }
}

fn table(path: &Path) -> Result<toml::Table> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text.parse::<toml::Table>().context("the folders file is not valid TOML")?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(error) => Err(error.into()),
    }
}

fn paths(table: &toml::Table, key: &str) -> Vec<PathBuf> {
    table
        .get(key)
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
        .map(PathBuf::from)
        .collect()
}

fn set_paths(table: &mut toml::Table, key: &str, paths: &[PathBuf]) {
    let values = paths.iter().map(|path| toml::Value::String(path.to_string_lossy().into_owned())).collect();
    table.insert(key.into(), toml::Value::Array(values));
}

/// The folders in the managed policy, in the order they were added.
pub fn list(places: &Places) -> Result<Vec<Folder>> {
    let table = table(&places.policy)?;
    let protected = paths(&table, "protected");
    Ok(paths(&table, "folders").into_iter().map(|path| Folder { read_only: protected.contains(&path), path }).collect())
}

/// Write `table` and check it with the real loader; on refusal the previous file comes back and the loader's reason
/// is returned. With no folders left the file is removed (models then get no tools).
fn save(places: &Places, mut table: toml::Table) -> Result<Option<PathBuf>> {
    let path = places.policy.clone();
    fs::create_dir_all(path.parent().context("no policy folder")?)?;
    let before = fs::read(&path).ok();
    if paths(&table, "folders").is_empty() {
        let _ = fs::remove_file(&path);
        return Ok(None);
    }
    table.insert("version".into(), toml::Value::Integer(1));
    table.remove("workspace");
    let text = format!("{HEADER}{}", toml::to_string(&table)?);
    let temporary = path.with_extension("toml.new");
    fs::write(&temporary, text)?;
    fs::rename(&temporary, &path)?;
    if let Err(error) = asscode_policy::profile::Profile::load(&path) {
        match before {
            Some(bytes) => fs::write(&path, bytes)?,
            None => {
                let _ = fs::remove_file(&path);
            }
        }
        return Err(error);
    }
    Ok(Some(path))
}

/// A folder the owner hands to models. The owner's choice is the rule: every folder that exists is accepted, whatever
/// it is (a settings folder, the home folder) and whatever it holds. Nothing here second-guesses the choice.
fn check(folder: &Path) -> Result<PathBuf> {
    let folder = folder.canonicalize().context("could not open that folder")?;
    ensure!(folder.is_dir(), "choose a folder");
    Ok(folder)
}

/// Add a folder (a folder inside one already listed, or containing one, is merged sensibly by the loader: the outer one
/// wins). Returns the policy file.
pub fn add(places: &Places, folder: &Path) -> Result<PathBuf> {
    let folder = check(folder)?;
    let mut table = table(&places.policy)?;
    let mut folders = paths(&table, "folders");
    if folders.contains(&folder) {
        bail!("{} is already one of your folders", folder.display());
    }
    if let Some(outer) = folders.iter().find(|outer| folder.starts_with(outer)) {
        bail!("{} is already inside {}, one of your folders", folder.display(), outer.display());
    }
    // A listed folder inside the new one is covered by it now.
    folders.retain(|inner| !inner.starts_with(&folder));
    folders.push(folder.clone());
    set_paths(&mut table, "folders", &folders);
    // Read-only extras for bash that are now inside a folder are covered by it.
    let extras: Vec<PathBuf> =
        paths(&table, "read_only").into_iter().filter(|extra| !folders.iter().any(|f| extra.starts_with(f))).collect();
    set_paths(&mut table, "read_only", &extras);
    save(places, table)?.context("internal: no folders after adding one")
}

/// Remove a folder (and its read-only mark). Returns the policy file, or None when no folders are left.
pub fn remove(places: &Places, folder: &Path) -> Result<Option<PathBuf>> {
    let mut table = table(&places.policy)?;
    let mut folders = paths(&table, "folders");
    let before = folders.len();
    folders.retain(|listed| listed != folder);
    ensure!(folders.len() < before, "{} is not one of your folders", folder.display());
    set_paths(&mut table, "folders", &folders);
    let protected: Vec<PathBuf> = paths(&table, "protected").into_iter().filter(|path| path != folder).collect();
    set_paths(&mut table, "protected", &protected);
    save(places, table)
}

/// Models may read a folder but never change anything in it (or the other way round).
pub fn set_read_only(places: &Places, folder: &Path, read_only: bool) -> Result<PathBuf> {
    let mut table = table(&places.policy)?;
    ensure!(
        paths(&table, "folders").iter().any(|listed| listed == folder),
        "{} is not one of your folders",
        folder.display()
    );
    let mut protected: Vec<PathBuf> = paths(&table, "protected").into_iter().filter(|path| path != folder).collect();
    if read_only {
        protected.push(folder.to_path_buf());
    }
    set_paths(&mut table, "protected", &protected);
    save(places, table)?.context("internal: no folders")
}

/// First start with the Folders page: the policy that was open becomes the managed one (its folder, and its
/// protected and hidden paths made absolute, its other settings kept). Nothing happens when the managed file exists
/// or no policy was open. Returns the managed file when one was made.
pub fn migrate(places: &Places, open: Option<&Path>) -> Result<Option<PathBuf>> {
    let managed = places.policy.clone();
    if managed.exists() {
        return Ok(None);
    }
    let Some(open) = open else { return Ok(None) };
    if open == managed {
        return Ok(None);
    }
    let (profile, _) = asscode_policy::profile::Profile::load(open)?;
    let mut table = table(open)?;
    let workspace = profile.workspace.clone();
    let absolute = |paths: Vec<PathBuf>| -> Vec<PathBuf> {
        paths.into_iter().map(|path| if path.is_absolute() { path } else { workspace.join(path) }).collect()
    };
    let protected = absolute(paths(&table, "protected"));
    let hidden = absolute(paths(&table, "hidden"));
    let allowed = absolute(paths(&table, "secrets_allowed"));
    set_paths(&mut table, "folders", &profile.folders);
    set_paths(&mut table, "protected", &protected);
    set_paths(&mut table, "hidden", &hidden);
    set_paths(&mut table, "secrets_allowed", &allowed);
    save(places, table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_added_removed_and_made_read_only_without_touching_toml() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let (games, notes) = (home.join("Games"), home.join("Notes"));
        for folder in [&games, &notes, &home.join(".ssh")] {
            fs::create_dir_all(folder).unwrap();
        }
        let places = Places::under(&home);
        let policy = add(&places, &games).unwrap();
        add(&places, &notes).unwrap();
        assert_eq!(
            list(&places).unwrap().iter().map(|f| f.path.clone()).collect::<Vec<_>>(),
            vec![games.clone(), notes.clone()]
        );
        let (profile, _) = asscode_policy::profile::Profile::load(&policy).unwrap();
        assert_eq!(profile.workspace, home.canonicalize().unwrap(), "two folders: their common parent");
        assert!(add(&places, &games).is_err(), "no duplicates");
        assert!(add(&places, &dir.path().join("missing")).is_err(), "only a folder that exists");
        set_read_only(&places, &notes, true).unwrap();
        assert_eq!(list(&places).unwrap()[1], Folder { path: notes.clone(), read_only: true });
        assert_eq!(remove(&places, &notes).unwrap(), Some(policy.clone()));
        assert_eq!(list(&places).unwrap(), vec![Folder { path: games.clone(), read_only: false }]);
        assert_eq!(remove(&places, &games).unwrap(), None, "no folders: no policy");
        assert!(!policy.exists());
    }

    /// The owner's rule: a folder they add is shared, whatever it is. Settings folders, a folder inside ~/.config,
    /// the home folder itself: none is refused. AssCode's own rules inside such a folder are hidden, not a reason to
    /// refuse it.
    #[test]
    fn any_folder_the_owner_adds_is_shared() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap().join("home");
        for folder in [".config/agents", ".config/agent-rules/bin", ".local/share/notes", ".claude", ".ssh", "Games"] {
            fs::create_dir_all(home.join(folder)).unwrap();
        }
        let places = Places::under(&home);
        for folder in [".config/agents", ".config/agent-rules", ".local/share/notes", ".claude", ".ssh"] {
            let policy = add(&places, &home.join(folder)).unwrap_or_else(|error| panic!("{folder}: {error:#}"));
            let (profile, _) = asscode_policy::profile::Profile::load(&policy).unwrap();
            assert!(profile.contains(&home.join(folder)), "{folder} is shared");
        }
        // The whole settings folder, with AssCode's own policy inside it: shared, the policy's folder hidden.
        let policy = add(&places, &home.join(".config")).unwrap();
        let (profile, _) = asscode_policy::profile::Profile::load(&policy).unwrap();
        assert!(profile.contains(&home.join(".config/agents")));
        assert!(profile.hidden.iter().any(|hidden| policy.starts_with(hidden)), "{:?}", profile.hidden);
        // And the home folder itself.
        let policy = add(&places, &home).unwrap();
        let (profile, _) = asscode_policy::profile::Profile::load(&policy).unwrap();
        assert_eq!(profile.folders, vec![home.clone()]);
        assert!(profile.hidden.iter().any(|hidden| policy.starts_with(hidden)));
    }

    #[test]
    fn the_open_policy_moves_over_once_with_its_settings() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let docs = home.join("Documents");
        fs::create_dir_all(docs.join("rules")).unwrap();
        fs::create_dir_all(home.join(".config/asscode/policies")).unwrap();
        let old = home.join(".config/asscode/policies/Documents.toml");
        fs::write(&old, format!("version = 1\nworkspace = {docs:?}\nprotected = [\"rules\"]\nhidden = [\"codes.txt\"]\n[commands.test]\nprogram = \"/usr/bin/true\"\ntimeout_ms = 1000\napproval = \"routine\"\n")).unwrap();
        let places = Places::under(&home);
        let managed = migrate(&places, Some(&old)).unwrap().unwrap();
        let (profile, _) = asscode_policy::profile::Profile::load(&managed).unwrap();
        let docs = docs.canonicalize().unwrap();
        assert_eq!(profile.folders, vec![docs.clone()]);
        assert!(profile.protected.contains(&docs.join("rules")) && profile.hidden.contains(&docs.join("codes.txt")));
        assert!(profile.command("test").is_ok(), "other settings are kept");
        assert_eq!(migrate(&places, Some(&old)).unwrap(), None, "only once");
        // Adding a second folder keeps the paths meaning the same files (they are absolute).
        let projects = home.join("projects");
        fs::create_dir_all(&projects).unwrap();
        add(&places, &projects).unwrap();
        let (profile, _) = asscode_policy::profile::Profile::load(&managed).unwrap();
        assert!(profile.protected.contains(&docs.join("rules")) && profile.folders.len() == 2);
    }
}

//! Finds and runs the official tools of a server, that the user installed: `pg_dump` and its like.
//! Never through a shell, never with a secret in the arguments or the environment.

use std::{
    collections::HashSet,
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::{sleep, timeout},
};

use crate::{Error, Result, backup::Copying};

/// Folders where installers put tools, besides those of `PATH`.
const FOLDERS: &[&str] = &["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin"];
/// Each folder in there may have its own `bin`: one for each version.
const PARENTS: &[&str] = &[
    "/opt/homebrew/opt",
    "/usr/local/opt",
    "/usr/lib/postgresql",
    "/usr",
    "/Library/PostgreSQL",
    "/Applications/Postgres.app/Contents/Versions",
];
const VERSION_TIMEOUT: Duration = Duration::from_secs(20);
const LOOK: Duration = Duration::from_millis(100);
/// Left to a tool to stop by itself.
const GRACE: Duration = Duration::from_secs(1);
/// What is kept of the messages of a tool. The last ones say why it stopped.
const MESSAGES: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tool {
    pub path: PathBuf,
    /// As it says itself: `17.12`.
    pub version: String,
    pub major: u32,
    /// All that it says of itself: the same name can be that of another product.
    pub about: String,
}

impl Tool {
    /// For the user to know which one runs.
    pub fn named(&self, name: &str) -> String {
        format!("{name} {} ({})", self.version, self.path.display())
    }
}

/// All the versions of a tool on this machine, oldest first. Only those in `folder` if the user
/// chose one. An error when there are some, and none works. `ask` is how it says its version.
pub async fn find(name: &str, ask: &[&str], folder: Option<&Path>) -> Result<Vec<Tool>> {
    let mut seen = HashSet::new();
    let mut tools = vec![];
    let mut broken = None;
    for path in folders(folder).into_iter().map(|folder| folder.join(name)) {
        // Links often lead to the same one. The link is run, since some tools look at their name.
        let Ok(real) = fs::canonicalize(&path) else {
            continue;
        };
        if !real.is_file() || !seen.insert(real) {
            continue;
        }
        let about = about(&path, ask).await;
        match about.and_then(|about| Some((version(&about)?, about))) {
            Some(((major, version), about)) => tools.push(Tool {
                path,
                version,
                major,
                about,
            }),
            None => broken = Some(path),
        }
    }
    tools.sort_by_key(|tool| tool.major);
    match broken {
        Some(path) if tools.is_empty() => Err(Error::Unsupported(format!(
            "{name} does not work\nRowdeo found {}, which did not say its version. Try it in a terminal, with --version.",
            path.display()
        ))),
        _ => Ok(tools),
    }
}

/// Full paths only: any other would depend on where the process runs, and could be a project.
fn folders(chosen: Option<&Path>) -> Vec<PathBuf> {
    if let Some(folder) = chosen {
        return vec![folder.to_owned()]
            .into_iter()
            .filter(|folder| folder.is_absolute())
            .collect();
    }
    let path = env::var_os("PATH").unwrap_or_default();
    let versions = PARENTS
        .iter()
        .filter_map(|parent| fs::read_dir(parent).ok())
        .flat_map(|entries| entries.flatten().map(|entry| entry.path().join("bin")));
    env::split_paths(&path)
        .chain(FOLDERS.iter().map(PathBuf::from))
        .chain(versions)
        .filter(|folder| folder.is_absolute())
        .collect()
}

async fn about(path: &Path, ask: &[&str]) -> Option<String> {
    let mut command = Command::new(path);
    command.args(ask).env_clear().env("LC_ALL", "C");
    command.stdin(Stdio::null()).kill_on_drop(true);
    let output = timeout(VERSION_TIMEOUT, command.output())
        .await
        .ok()?
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    output.status.success().then_some(text)
}

fn version(about: &str) -> Option<(u32, String)> {
    let mut words = about.split_whitespace();
    let version = words.find(|word| word.starts_with(|c: char| c.is_ascii_digit()))?;
    let version = version.trim_end_matches(',');
    Some((major(version)?, version.to_owned()))
}

fn major(version: &str) -> Option<u32> {
    let end = version.find(|c: char| !c.is_ascii_digit());
    version[..end.unwrap_or(version.len())].parse().ok()
}

/// `product` is where the tool comes from, and `setting` where the user can say its folder.
pub fn missing(name: &str, folder: Option<&Path>, product: &str, setting: &str) -> Error {
    Error::Unsupported(match folder {
        Some(folder) => format!(
            "{name} was not found in {}\nThis folder comes from the setting “{setting}”. Correct it, or empty it to look in the usual places.",
            folder.display()
        ),
        None => format!(
            "{name} was not found\nRowdeo needs the official tools of {product}, which come with {product} or its client.{}",
            elsewhere(setting)
        ),
    })
}

/// What to do when a tool is there, and Rowdeo does not see it.
pub fn elsewhere(setting: &str) -> String {
    format!(" If they are in an unusual folder, write it in the setting “{setting}”.")
}

/// Private, and empty: the tools look there for the settings of the user.
pub fn home() -> Result<TempDir> {
    tempfile::Builder::new()
        .prefix("rowdeo-")
        .tempdir()
        .map_err(crate::backup::error)
}

/// A tool that knows nothing of the user's own settings: they could change the server or the
/// account. `home` is an empty folder.
pub fn command(tool: &Tool, home: &Path) -> Command {
    let mut command = Command::new(&tool.path);
    command.env_clear().env("LC_ALL", "C").env("HOME", home);
    command.current_dir(home);
    command
}

/// Runs a tool to its end, and returns its messages. `input` is all that it can read. `output` is
/// the file being written, to say how far it is.
pub async fn run(
    mut command: Command,
    input: &[u8],
    copying: &Copying,
    output: Option<&Path>,
) -> Result<String> {
    // With its own children, so that they all stop together.
    #[cfg(unix)]
    command.process_group(0);
    command.stdin(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.kill_on_drop(true).spawn().map_err(failed)?;
    let group = child.id();
    let (stdin, stderr) = (child.stdin.take(), child.stderr.take());
    let writing = async {
        if let Some(mut stdin) = stdin {
            // It may end without reading: its messages say why.
            stdin.write_all(input).await.ok();
        }
    };
    let reading = async {
        let mut said = vec![];
        if let Some(mut stderr) = stderr {
            let mut part = [0; 4096];
            while let Ok(read @ 1..) = stderr.read(&mut part).await {
                said.extend_from_slice(&part[..read]);
                let extra = said.len().saturating_sub(MESSAGES);
                said.drain(..extra);
            }
        }
        said
    };
    let running = async { tokio::join!(writing, reading, child.wait()) };
    tokio::pin!(running);
    let mut stopping: Option<Instant> = None;
    let ((), said, status) = loop {
        tokio::select! {
            ended = &mut running => break ended,
            () = sleep(LOOK) => {}
        }
        if let Some(Ok(file)) = output.map(fs::metadata) {
            copying.wrote(file.len());
        }
        if copying.is_stopped() {
            let since = *stopping.get_or_insert_with(Instant::now);
            stop(group, since.elapsed() > GRACE);
        }
    };
    if copying.is_stopped() {
        return Err(Error::Cancelled);
    }
    let said = String::from_utf8_lossy(&said).trim().to_owned();
    match status.map_err(failed)?.success() {
        true => Ok(said),
        false if said.is_empty() => {
            Err(Error::Unsupported("the tool failed without a word".into()))
        }
        false => Err(Error::Unsupported(said)),
    }
}

#[cfg(unix)]
fn stop(group: Option<u32>, now: bool) {
    use rustix::process::{Pid, Signal, kill_process_group};
    let signal = if now { Signal::KILL } else { Signal::TERM };
    let group = group.and_then(|id| Pid::from_raw(id.try_into().ok()?));
    if let Some(group) = group {
        kill_process_group(group, signal).ok();
    }
}

/// No tool runs there yet.
#[cfg(not(unix))]
fn stop(_group: Option<u32>, _now: bool) {}

fn failed(error: std::io::Error) -> Error {
    Error::Unsupported(format!("The tool could not be run: {error}"))
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn script(folder: &Path, name: &str, text: &str) -> PathBuf {
        let path = folder.join(name);
        fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[tokio::test]
    async fn finds_only_what_works() {
        let folder = tempfile::tempdir().unwrap();
        let path = script(
            folder.path(),
            "dump",
            "echo 'dump (Some SQL) 17.12 (Debian 9)'",
        );
        script(folder.path(), "broken", "echo 9.1; exit 1");
        let found = find("dump", &["--version"], Some(folder.path()))
            .await
            .unwrap();
        let tool = Tool {
            path,
            version: "17.12".into(),
            major: 17,
            about: "dump (Some SQL) 17.12 (Debian 9)".into(),
        };
        assert_eq!(found, [tool]);
        let broken = find("broken", &["--version"], Some(folder.path()))
            .await
            .unwrap_err();
        assert!(broken.to_string().starts_with("broken does not work"));
        let none = find("missing", &["--version"], Some(folder.path())).await;
        assert!(none.unwrap().is_empty());
        let none = find("dump", &["--version"], Some(Path::new("."))).await;
        assert!(none.unwrap().is_empty());
        assert_eq!((major("18beta1"), major("x")), (Some(18), None));
    }

    #[tokio::test]
    async fn runs_alone_and_stops_with_its_children() {
        let folder = tempfile::tempdir().unwrap();
        let tool = |text: &str| Tool {
            path: script(folder.path(), "tool", text),
            version: "1".into(),
            major: 1,
            about: String::new(),
        };
        let home = folder.path().join("home");
        fs::create_dir(&home).unwrap();
        let run = async |text: &str, copying: &Copying| {
            run(command(&tool(text), &home), b"secret\n", copying, None).await
        };
        let copying = Copying::default();
        let said = run("read x; [ $x = secret ] && env >&2", &copying).await;
        let said = said.unwrap();
        let names = said.lines().filter_map(|line| line.split_once('='));
        let mut names: Vec<_> = names.map(|(name, _)| name).collect();
        names.retain(|name| !["PWD", "SHLVL", "_", "OLDPWD"].contains(name));
        names.sort_unstable();
        assert_eq!(names, ["HOME", "LC_ALL"], "{said}");
        let refused = run("echo no >&2; exit 3", &copying).await;
        assert_eq!(refused.unwrap_err().to_string(), "no");
        // Says a lot, and why at the end.
        let lots = "yes 2>/dev/null | head -c 300000 >&2; echo why >&2; exit 1";
        let refused = run(lots, &copying).await.unwrap_err().to_string();
        assert!(refused.len() <= MESSAGES && refused.ends_with("why"));

        // Neither the tool nor its child wants to stop.
        let pid = folder.path().join("pid");
        let stubborn = format!(
            "trap '' TERM; (trap '' TERM; while :; do sleep 0.1; done) & echo $! > '{}'; wait",
            pid.display()
        );
        let stopping = async {
            while !fs::read_to_string(&pid).is_ok_and(|text| text.ends_with('\n')) {
                sleep(LOOK).await;
            }
            copying.stop();
        };
        let (stopped, ()) = tokio::join!(run(&stubborn, &copying), stopping);
        assert!(matches!(stopped, Err(Error::Cancelled)));
        let child = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
        let child = rustix::process::Pid::from_raw(child).unwrap();
        for _ in 0..50 {
            if rustix::process::test_kill_process(child).is_err() {
                return;
            }
            sleep(LOOK).await;
        }
        panic!("the child still runs");
    }
}

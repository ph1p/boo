//! Remote sessions a terminal tab can be in: SSH, Mosh or a container shell.

/// A tool that opens a shell inside a container, pod or VM.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContainerTool {
    Docker,
    Podman,
    Nerdctl,
    Kubectl,
    /// The OpenShift CLI.
    Oc,
    Lxc,
    Limactl,
    Colima,
    Distrobox,
    Toolbox,
    Vagrant,
    Adb,
}

impl ContainerTool {
    pub const ALL: [ContainerTool; 12] = [
        Self::Docker,
        Self::Podman,
        Self::Nerdctl,
        Self::Kubectl,
        Self::Oc,
        Self::Lxc,
        Self::Limactl,
        Self::Colima,
        Self::Distrobox,
        Self::Toolbox,
        Self::Vagrant,
        Self::Adb,
    ];

    pub fn raw(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
            Self::Nerdctl => "nerdctl",
            Self::Kubectl => "kubectl",
            Self::Oc => "oc",
            Self::Lxc => "lxc",
            Self::Limactl => "limactl",
            Self::Colima => "colima",
            Self::Distrobox => "distrobox",
            Self::Toolbox => "toolbox",
            Self::Vagrant => "vagrant",
            Self::Adb => "adb",
        }
    }

    pub fn from_raw(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.raw() == raw)
    }

    /// Subcommands that open an interactive shell.
    pub fn interactive_subcommands(self) -> &'static [&'static str] {
        match self {
            Self::Docker | Self::Podman | Self::Nerdctl => &["exec", "run"],
            Self::Kubectl | Self::Oc | Self::Lxc => &["exec"],
            Self::Limactl | Self::Adb => &["shell"],
            Self::Colima | Self::Vagrant => &["ssh"],
            Self::Distrobox | Self::Toolbox => &["enter"],
        }
    }

    pub fn exec_subcommand(self) -> &'static str {
        match self {
            Self::Docker | Self::Podman | Self::Nerdctl | Self::Kubectl | Self::Oc | Self::Lxc => "exec",
            Self::Limactl | Self::Adb => "shell",
            Self::Colima | Self::Vagrant => "ssh",
            Self::Distrobox | Self::Toolbox => "enter",
        }
    }

    /// Whether `-i`/`-t` must be given for an interactive exec or run.
    pub fn requires_interactive_flag(self) -> bool {
        matches!(self, Self::Docker | Self::Podman | Self::Nerdctl | Self::Kubectl | Self::Oc)
    }

    /// SF Symbol name the macOS app shows.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Docker | Self::Podman | Self::Nerdctl => "shippingbox",
            Self::Kubectl | Self::Oc => "helm",
            Self::Lxc => "cube",
            Self::Limactl | Self::Colima => "desktopcomputer",
            Self::Distrobox | Self::Toolbox => "wrench.and.screwdriver",
            Self::Vagrant => "server.rack",
            Self::Adb => "iphone",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Oc => "openshift",
            other => other.raw(),
        }
    }

    /// Process names that identify the tool in a process tree.
    pub fn process_names(self) -> &'static [&'static str] {
        match self {
            Self::Docker => &["docker"],
            Self::Podman => &["podman"],
            Self::Nerdctl => &["nerdctl"],
            Self::Kubectl => &["kubectl"],
            Self::Oc => &["oc"],
            Self::Lxc => &["lxc"],
            Self::Limactl => &["limactl", "lima"],
            Self::Colima => &["colima"],
            Self::Distrobox => &["distrobox"],
            Self::Toolbox => &["toolbox"],
            Self::Vagrant => &["vagrant"],
            Self::Adb => &["adb"],
        }
    }

    pub fn by_process_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.process_names().contains(&name))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteSessionType {
    Ssh { host: String, alias: Option<String> },
    Mosh { host: String },
    Container { target: String, tool: ContainerTool },
}

impl RemoteSessionType {
    pub fn display_name(&self) -> &str {
        match self {
            Self::Ssh { host, .. } | Self::Mosh { host } => host,
            Self::Container { target, .. } => target,
        }
    }

    /// What the user typed (the alias when there is one): the SSH target
    /// that connections are keyed on.
    pub fn ssh_connection_target(&self) -> &str {
        match self {
            Self::Ssh { host, alias } => alias.as_deref().unwrap_or(host),
            Self::Mosh { host } => host,
            Self::Container { target, .. } => target,
        }
    }

    pub fn icon(&self) -> &'static str {
        match self {
            Self::Ssh { .. } => "globe",
            Self::Mosh { .. } => "globe.badge.chevron.backward",
            Self::Container { tool, .. } => tool.icon(),
        }
    }

    /// What the file explorer waits for while it connects, one short line.
    pub fn connecting_step(&self) -> String {
        match self {
            Self::Ssh { .. } => "Opening an SSH connection".into(),
            Self::Mosh { .. } => "Opening an SSH connection for the files".into(),
            Self::Container { tool, .. } => format!("Waiting for the {} shell", tool.label()),
        }
    }

    /// What the file explorer needs to list files, shown when connecting is
    /// slow or fails.
    pub fn access_hint(&self) -> &'static str {
        if self.is_ssh_based() {
            "Needs an SSH key without a passphrase, or one in your SSH agent."
        } else {
            "Needs the container to be running and its shell reachable."
        }
    }

    /// Whether files are listed over SSH.
    pub fn is_ssh_based(&self) -> bool {
        match self {
            Self::Ssh { .. } | Self::Mosh { .. } => true,
            Self::Container { tool, .. } => matches!(tool, ContainerTool::Vagrant | ContainerTool::Colima),
        }
    }
}

/// Git hosts an `ssh` runs against for a push or pull, never for a shell.
const FORGE_HOSTS: [&str; 9] = [
    "github.com",
    "gitlab.com",
    "bitbucket.org",
    "codeberg.org",
    "ssh.dev.azure.com",
    "vs-ssh.visualstudio.com",
    "source.developers.google.com",
    "ssh.gitlab.gnome.org",
    "sr.ht",
];

/// `ssh` options that take a value.
const SSH_WITH_VALUE: &str = "bcDEeFIiJLlmOoPpQRSWw";

impl ContainerTool {
    /// The container, pod or VM an interactive shell command opens, from its
    /// arguments without the program name: `exec -it web sh` gives `web`.
    pub fn interactive_target(self, args: &[&str]) -> Option<String> {
        let at = args.iter().position(|arg| self.interactive_subcommands().contains(arg))?;
        let mut interactive = !self.requires_interactive_flag();
        let with_value: &[&str] = match self {
            Self::Docker | Self::Podman | Self::Nerdctl => {
                &["-e", "--env", "--env-file", "-u", "--user", "-w", "--workdir", "--detach-keys", "--name"]
            }
            Self::Kubectl | Self::Oc => &["-n", "--namespace", "-c", "--container", "--context", "--kubeconfig"],
            Self::Lxc => &["-u", "--user"],
            _ => &[],
        };
        let mut words = args[at + 1..].iter();
        while let Some(word) = words.next() {
            if *word == "--" {
                return None;
            }
            if word.starts_with('-') {
                interactive |= interactive_flag(word);
                if !word.contains('=') && with_value.contains(word) {
                    words.next();
                }
                continue;
            }
            let target = word.trim_matches(|c| c == '"' || c == '\'');
            return (interactive && !target.is_empty()).then(|| target.to_string());
        }
        None
    }
}

fn interactive_flag(flag: &str) -> bool {
    match flag {
        "--interactive" | "--tty" => true,
        _ => !flag.starts_with("--") && flag[1..].chars().any(|c| c == 'i' || c == 't'),
    }
}

/// The plugin whose settings hold [`DETECT_SETTING`]: Files (Remote).
pub const SETTINGS_PLUGIN: &str = "file-tree-remote";
/// Plugin setting: detect remote sessions in tabs (default on). Off, no tab
/// counts as remote, so the remote explorer opens no SSH connections either.
pub const DETECT_SETTING: &str = "detectRemoteSessions";

/// The remote session a terminal's foreground process opens: an interactive
/// `ssh`, `mosh` or container shell. `cmd` is its command line, words joined
/// by spaces, the program name first.
pub fn detect_session(name: &str, cmd: &str) -> Option<RemoteSessionType> {
    let words: Vec<&str> = cmd.split_whitespace().collect();
    let args = words.get(1..).unwrap_or_default();
    match name {
        "ssh" => ssh_session(args),
        "mosh" => mosh_host(args).map(|host| RemoteSessionType::Mosh { host }),
        // The `mosh` wrapper runs `mosh-client -# 'host args' | ip port`.
        "mosh-client" => {
            let original = args.iter().position(|a| *a == "-#").map(|at| &args[at + 1..]);
            let host = match original {
                Some(rest) => mosh_host(&rest.iter().copied().take_while(|w| *w != "|").collect::<Vec<_>>()),
                None => args.first().map(|ip| ip.to_string()),
            };
            host.map(|host| RemoteSessionType::Mosh { host })
        }
        _ => {
            let tool = ContainerTool::by_process_name(name)?;
            tool.interactive_target(args).map(|target| RemoteSessionType::Container { target, tool })
        }
    }
}

/// An interactive login from `ssh`'s arguments: not a tunnel (`-N`, `-W`,
/// or `-D` without a command), a control command (`-O`) or a git forge.
fn ssh_session(args: &[&str]) -> Option<RemoteSessionType> {
    let (mut no_shell, mut socks) = (false, false);
    let mut words = args.iter();
    let destination = loop {
        let word = *words.next()?;
        if word == "--" {
            break *words.next()?;
        }
        let Some(flags) = word.strip_prefix('-').filter(|f| !f.is_empty()) else { break word };
        for (at, flag) in flags.char_indices() {
            match flag {
                'N' | 'W' | 'O' | 'G' | 'V' | 'Q' => no_shell = true,
                'D' => socks = true,
                _ => {}
            }
            if SSH_WITH_VALUE.contains(flag) {
                if at + 1 == flags.len() {
                    words.next();
                }
                break;
            }
        }
    };
    let has_command = words.next().is_some();
    if no_shell || (socks && !has_command) {
        return None;
    }
    let target = destination.strip_prefix("ssh://").unwrap_or(destination);
    let host = target.rsplit_once('@').map_or(target, |(_, host)| host);
    // `ssh://host:2222`: the port is not part of the host.
    let host = if destination.starts_with("ssh://") { host.split(':').next().unwrap_or(host) } else { host };
    if host.is_empty() || FORGE_HOSTS.contains(&host.to_ascii_lowercase().as_str()) {
        return None;
    }
    let alias = (destination != host).then(|| destination.to_string());
    Some(RemoteSessionType::Ssh { host: host.to_string(), alias })
}

/// The first `mosh` argument that is not an option.
fn mosh_host(args: &[&str]) -> Option<String> {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        if word.starts_with('-') {
            if ["-p", "--port", "--ssh", "--predict", "--predict-overwrite"].contains(word) {
                words.next();
            }
            continue;
        }
        return Some(word.to_string());
    }
    None
}

/// The folder a remote prompt shows in its title, as `user@host: ~/dir`
/// (the default title of Debian and Ubuntu shells).
pub fn remote_cwd_from_title(title: &str) -> Option<String> {
    let (user, rest) = title.trim().split_once('@')?;
    let (host, path) = rest.split_once(':')?;
    let path = path.trim().trim_end_matches(['#', '$']).trim_end();
    let plain = |s: &str| !s.is_empty() && !s.contains(char::is_whitespace);
    (plain(user) && plain(host) && (path.starts_with('/') || path.starts_with('~'))).then(|| path.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ssh(host: &str, alias: Option<&str>) -> Option<RemoteSessionType> {
        Some(RemoteSessionType::Ssh { host: host.into(), alias: alias.map(Into::into) })
    }

    #[test]
    fn detects_interactive_ssh() {
        assert_eq!(detect_session("ssh", "ssh nas"), ssh("nas", None));
        assert_eq!(detect_session("ssh", "ssh -p 2222 -o ServerAliveInterval=5 me@box"), ssh("box", Some("me@box")));
        assert_eq!(detect_session("ssh", "ssh -p2222 -vt box tmux attach"), ssh("box", None));
        assert_eq!(detect_session("ssh", "ssh ssh://me@box:2222"), ssh("box", Some("ssh://me@box:2222")));
        assert_eq!(detect_session("ssh", "ssh -L 8080:localhost:80 box"), ssh("box", None));
    }

    #[test]
    fn skips_tunnels_and_forges() {
        assert_eq!(detect_session("ssh", "ssh -N -L 8080:localhost:80 box"), None);
        assert_eq!(detect_session("ssh", "ssh -fND 1080 box"), None);
        assert_eq!(detect_session("ssh", "ssh -D 1080 box"), None);
        assert!(detect_session("ssh", "ssh -D 1080 box top").is_some());
        assert_eq!(detect_session("ssh", "ssh -O check box"), None);
        assert_eq!(detect_session("ssh", "ssh git@github.com git-upload-pack 'x.git'"), None);
        assert_eq!(detect_session("ssh", "ssh"), None);
        assert_eq!(detect_session("zsh", "-zsh"), None);
    }

    #[test]
    fn detects_mosh() {
        let mosh = |host: &str| Some(RemoteSessionType::Mosh { host: host.into() });
        assert_eq!(detect_session("mosh", "mosh --ssh ssh -p 22 me@box"), mosh("me@box"));
        assert_eq!(detect_session("mosh-client", "mosh-client -# me@box | 10.0.0.2 60001"), mosh("me@box"));
        assert_eq!(detect_session("mosh-client", "mosh-client 10.0.0.2 60001"), mosh("10.0.0.2"));
    }

    #[test]
    fn detects_container_shells() {
        let container = |target: &str, tool| Some(RemoteSessionType::Container { target: target.into(), tool });
        assert_eq!(detect_session("docker", "docker exec -it web sh"), container("web", ContainerTool::Docker));
        assert_eq!(
            detect_session("docker", "docker exec -u root -w /app -it 'web' bash"),
            container("web", ContainerTool::Docker)
        );
        assert_eq!(detect_session("docker", "docker exec web ls -t"), None);
        assert_eq!(detect_session("docker", "docker ps"), None);
        assert_eq!(
            detect_session("kubectl", "kubectl exec -n prod --stdin --tty=true -it api -- sh"),
            container("api", ContainerTool::Kubectl)
        );
        assert_eq!(detect_session("limactl", "limactl shell default"), container("default", ContainerTool::Limactl));
    }

    #[test]
    fn reads_the_folder_from_a_prompt_title() {
        assert_eq!(remote_cwd_from_title("me@box: ~/src").as_deref(), Some("~/src"));
        assert_eq!(remote_cwd_from_title("root@box:/etc#").as_deref(), Some("/etc"));
        assert_eq!(remote_cwd_from_title("vim notes.md"), None);
        assert_eq!(remote_cwd_from_title("me@box: make all"), None);
    }

    #[test]
    fn targets_and_names() {
        let ssh = RemoteSessionType::Ssh { host: "10.0.0.2".into(), alias: Some("devbox".into()) };
        assert_eq!(ssh.display_name(), "10.0.0.2");
        assert_eq!(ssh.ssh_connection_target(), "devbox");
        assert!(ssh.is_ssh_based());
        let pod = RemoteSessionType::Container { target: "web".into(), tool: ContainerTool::Oc };
        assert_eq!(pod.connecting_step(), "Waiting for the openshift shell");
        assert!(!pod.is_ssh_based());
        assert_eq!(ContainerTool::by_process_name("lima"), Some(ContainerTool::Limactl));
        for tool in ContainerTool::ALL {
            assert_eq!(ContainerTool::from_raw(tool.raw()), Some(tool));
        }
    }
}

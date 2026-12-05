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

    pub fn connecting_hint(&self) -> String {
        match self {
            Self::Ssh { .. } => {
                "Establishing SSH connection.\nFile explorer requires key-based auth or SSH agent.".into()
            }
            Self::Mosh { .. } => "Establishing Mosh connection.\nFile explorer uses SSH for file listing.".into(),
            Self::Container { tool, .. } => format!("Waiting for {} shell to start.", tool.label()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_and_names() {
        let ssh = RemoteSessionType::Ssh { host: "10.0.0.2".into(), alias: Some("devbox".into()) };
        assert_eq!(ssh.display_name(), "10.0.0.2");
        assert_eq!(ssh.ssh_connection_target(), "devbox");
        assert!(ssh.is_ssh_based());
        let pod = RemoteSessionType::Container { target: "web".into(), tool: ContainerTool::Oc };
        assert_eq!(pod.connecting_hint(), "Waiting for openshift shell to start.");
        assert!(!pod.is_ssh_based());
        assert_eq!(ContainerTool::by_process_name("lima"), Some(ContainerTool::Limactl));
        for tool in ContainerTool::ALL {
            assert_eq!(ContainerTool::from_raw(tool.raw()), Some(tool));
        }
    }
}

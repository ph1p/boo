//! Docker data and its parsing: Engine API JSON, HTTP responses, compose
//! grouping. Pure; nothing here touches the socket or the file system
//! except through the closures it is given.

use std::cmp::Ordering;

use boo_plugin::serde_json::Value;

pub const PROJECT_LABEL: &str = "com.docker.compose.project";
pub const WORKING_DIR_LABEL: &str = "com.docker.compose.project.working_dir";
pub const CONFIG_FILES_LABEL: &str = "com.docker.compose.project.config_files";
pub const SERVICE_LABEL: &str = "com.docker.compose.service";
pub const COMPOSE_FILE_NAMES: [&str; 4] = ["compose.yaml", "compose.yml", "docker-compose.yaml", "docker-compose.yml"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContainerState {
    Running,
    Exited,
    Paused,
    Created,
    Restarting,
    Dead,
    Removing,
    Unknown,
}

impl ContainerState {
    pub fn parse(raw: &str) -> Self {
        match raw.to_ascii_lowercase().as_str() {
            "running" => Self::Running,
            "exited" => Self::Exited,
            "paused" => Self::Paused,
            "created" => Self::Created,
            "restarting" => Self::Restarting,
            "dead" => Self::Dead,
            "removing" => Self::Removing,
            _ => Self::Unknown,
        }
    }

    /// Running, paused or restarting: listed before the stopped ones.
    pub fn is_up(self) -> bool {
        matches!(self, Self::Running | Self::Paused | Self::Restarting)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    /// The first 12 characters of the id.
    pub id: String,
    pub name: String,
    pub image: String,
    /// `Up 2 hours`, `Exited (0) 3 days ago`.
    pub status: String,
    pub state: ContainerState,
    /// `8080->80/tcp, 443/tcp`.
    pub ports: String,
    /// Unix seconds.
    pub created: Option<i64>,
    pub compose_project: Option<String>,
    pub compose_service: Option<String>,
    pub compose_working_dir: Option<String>,
    pub compose_config_files: Vec<String>,
}

impl Container {
    #[cfg(test)]
    pub fn new(id: &str, name: &str, state: ContainerState) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            image: String::new(),
            status: String::new(),
            state,
            ports: String::new(),
            created: None,
            compose_project: None,
            compose_service: None,
            compose_working_dir: None,
            compose_config_files: Vec::new(),
        }
    }

    /// The image, with a bare `sha256:` digest cut short.
    pub fn image_label(&self) -> &str {
        if self.image.starts_with("sha256:") {
            &self.image[..self.image.len().min(19)]
        } else {
            &self.image
        }
    }

    /// The first host port published, for "Open in Browser".
    pub fn first_public_port(&self) -> Option<u16> {
        first_public_port(&self.ports)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    /// 12 hex characters, without `sha256:`.
    pub id: String,
    pub repo_tag: String,
    pub size: u64,
    pub created: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    pub id: String,
    pub name: String,
    pub driver: String,
    pub scope: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub name: String,
    pub driver: String,
    pub mountpoint: String,
}

fn str_field<'a>(obj: &'a Value, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

fn prefix(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// `GET /containers/json?all=true`.
pub fn parse_containers(body: &str) -> Vec<Container> {
    let Ok(Value::Array(items)) = boo_plugin::serde_json::from_str::<Value>(body) else { return Vec::new() };
    items
        .iter()
        .filter_map(|obj| {
            let id = str_field(obj, "Id")?;
            let names = obj.get("Names")?.as_array()?;
            let image = str_field(obj, "Image")?;
            let status = str_field(obj, "Status")?;
            let state = str_field(obj, "State")?;
            let name = names.first().and_then(Value::as_str).map_or(id, |n| n.trim_matches('/'));
            let label = |key: &str| obj.get("Labels").and_then(|l| l.get(key)).and_then(Value::as_str);
            Some(Container {
                id: prefix(id, 12),
                name: name.to_string(),
                image: image.to_string(),
                status: status.to_string(),
                state: ContainerState::parse(state),
                ports: format_ports(obj.get("Ports")),
                created: obj.get("Created").and_then(Value::as_i64),
                compose_project: label(PROJECT_LABEL).filter(|p| !p.is_empty()).map(str::to_string),
                compose_service: label(SERVICE_LABEL).map(str::to_string),
                compose_working_dir: label(WORKING_DIR_LABEL).map(str::to_string),
                compose_config_files: label(CONFIG_FILES_LABEL)
                    .map(|f| f.split(',').map(|s| s.trim().to_string()).collect())
                    .unwrap_or_default(),
            })
        })
        .collect()
}

/// `8080->80/tcp, 127.0.0.1:5432->5432/tcp, 443/tcp`, skipping the IPv6
/// duplicates of published ports.
pub fn format_ports(ports: Option<&Value>) -> String {
    let Some(Value::Array(ports)) = ports else { return String::new() };
    let mut parts = Vec::new();
    for port in ports {
        let private = port.get("PrivatePort").and_then(Value::as_i64).unwrap_or(0);
        let kind = str_field(port, "Type").unwrap_or("tcp");
        match port.get("PublicPort").and_then(Value::as_i64).filter(|p| *p > 0) {
            Some(public) => {
                let ip = str_field(port, "IP").unwrap_or("");
                if ip == "::" {
                    continue;
                }
                if ip.is_empty() || ip == "0.0.0.0" {
                    parts.push(format!("{public}->{private}/{kind}"));
                } else {
                    parts.push(format!("{ip}:{public}->{private}/{kind}"));
                }
            }
            None => parts.push(format!("{private}/{kind}")),
        }
    }
    parts.join(", ")
}

pub fn first_public_port(ports: &str) -> Option<u16> {
    ports.split(',').map(str::trim).find_map(|part| {
        let (host, _) = part.split_once("->")?;
        let port = host.rsplit(':').next().unwrap_or(host);
        port.parse::<u16>().ok().filter(|p| *p > 0)
    })
}

/// `GET /images/json`.
pub fn parse_images(body: &str) -> Vec<Image> {
    let Ok(Value::Array(items)) = boo_plugin::serde_json::from_str::<Value>(body) else { return Vec::new() };
    items
        .iter()
        .filter_map(|obj| {
            let id = str_field(obj, "Id")?;
            let id = prefix(id.strip_prefix("sha256:").unwrap_or(id), 12);
            let tags: Vec<&str> = obj
                .get("RepoTags")
                .and_then(Value::as_array)
                .map(|t| t.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let repo_tag = tags.iter().find(|t| !t.contains("<none>")).or(tags.first()).copied().unwrap_or("<none>");
            Some(Image {
                id,
                repo_tag: repo_tag.to_string(),
                size: obj.get("Size").and_then(Value::as_u64).unwrap_or(0),
                created: obj.get("Created").and_then(Value::as_i64),
            })
        })
        .collect()
}

/// `GET /networks`, without the built-in bridge, host and none.
pub fn parse_networks(body: &str) -> Vec<Network> {
    let Ok(Value::Array(items)) = boo_plugin::serde_json::from_str::<Value>(body) else { return Vec::new() };
    items
        .iter()
        .filter_map(|obj| {
            Some(Network {
                id: prefix(str_field(obj, "Id")?, 12),
                name: str_field(obj, "Name")?.to_string(),
                driver: str_field(obj, "Driver").unwrap_or("").to_string(),
                scope: str_field(obj, "Scope").unwrap_or("").to_string(),
            })
        })
        .filter(|n| !["bridge", "host", "none"].contains(&n.name.as_str()))
        .collect()
}

/// `GET /volumes`.
pub fn parse_volumes(body: &str) -> Vec<Volume> {
    let Ok(json) = boo_plugin::serde_json::from_str::<Value>(body) else { return Vec::new() };
    let Some(items) = json.get("Volumes").and_then(Value::as_array) else { return Vec::new() };
    items
        .iter()
        .filter_map(|obj| {
            Some(Volume {
                name: str_field(obj, "Name")?.to_string(),
                driver: str_field(obj, "Driver").unwrap_or("").to_string(),
                mountpoint: str_field(obj, "Mountpoint").unwrap_or("").to_string(),
            })
        })
        .collect()
}

/// The `message` of an Engine API error body, else the body.
pub fn api_error(body: &str) -> String {
    boo_plugin::serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("message").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| body.trim().to_string())
}

/// An HTTP/1.1 response split into status and body, with a chunked body
/// decoded. Only the unix socket speaks raw HTTP.
#[cfg(unix)]
pub fn parse_http_response(raw: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("malformed response from the Docker daemon")?;
    let head = String::from_utf8_lossy(&raw[..end]);
    let body = &raw[end + 4..];
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or("malformed status line from the Docker daemon")?;
    let chunked = head.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("transfer-encoding:") && l.contains("chunked")
    });
    Ok((status, if chunked { decode_chunked(body) } else { body.to_vec() }))
}

#[cfg(unix)]
fn decode_chunked(mut body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(line_end) = body.windows(2).position(|w| w == b"\r\n") {
        let size_text = String::from_utf8_lossy(&body[..line_end]);
        let size_text = size_text.split(';').next().unwrap_or("").trim();
        let Ok(size) = usize::from_str_radix(size_text, 16) else { break };
        if size == 0 {
            break;
        }
        let start = line_end + 2;
        let end = (start + size).min(body.len());
        out.extend_from_slice(&body[start..end]);
        body = body.get(end + 2..).unwrap_or(&[]);
    }
    out
}

/// Where to look for the daemon socket: `DOCKER_HOST` when it is a unix
/// socket, then Colima, Docker Desktop and the system path.
pub fn socket_candidates(docker_host: Option<&str>, home: Option<&str>) -> Vec<String> {
    let mut paths = Vec::new();
    if let Some(path) = docker_host.and_then(|h| h.strip_prefix("unix://")) {
        paths.push(path.to_string());
    }
    if let Some(home) = home {
        paths.push(format!("{home}/.colima/default/docker.sock"));
        paths.push(format!("{home}/.colima/docker.sock"));
        paths.push(format!("{home}/.docker/run/docker.sock"));
    }
    paths.push("/var/run/docker.sock".to_string());
    paths
}

/// `42s`, `5m`, `3h`, `2d` since `created`, `None` when in the future.
pub fn relative_age(created: Option<i64>, now: i64) -> Option<String> {
    let elapsed = now - created?;
    if elapsed < 0 {
        return None;
    }
    Some(match elapsed {
        e if e < 60 => format!("{e}s"),
        e if e < 3600 => format!("{}m", e / 60),
        e if e < 86400 => format!("{}h", e / 3600),
        e => format!("{}d", e / 86400),
    })
}

pub fn running_count(containers: &[Container]) -> usize {
    containers.iter().filter(|c| c.state == ContainerState::Running).count()
}

/// The status bar text: `3 running`, `2/5 running`; `None` with no
/// containers.
pub fn status_text(containers: &[Container]) -> Option<String> {
    if containers.is_empty() {
        return None;
    }
    let running = running_count(containers);
    Some(if running == containers.len() {
        format!("{running} running")
    } else {
        format!("{running}/{} running", containers.len())
    })
}

/// `Containers`, `Containers (3)`, `Containers (2/3)`.
pub fn containers_title(containers: &[Container]) -> String {
    let running = running_count(containers);
    match containers.len() {
        0 => "Containers".to_string(),
        n if n == running => format!("Containers ({n})"),
        n => format!("Containers ({running}/{n})"),
    }
}

/// `Images`, `Images (4)`.
pub fn counted(title: &str, count: usize) -> String {
    if count == 0 {
        title.to_string()
    } else {
        format!("{title} ({count})")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ComposeAction {
    Up,
    Down,
    Restart,
    Stop,
}

impl ComposeAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
            Self::Restart => "restart",
            Self::Stop => "stop",
        }
    }

    fn arguments(self) -> &'static [&'static str] {
        match self {
            Self::Up => &["up", "-d"],
            Self::Down => &["down"],
            Self::Restart => &["restart"],
            Self::Stop => &["stop"],
        }
    }

    /// `up` may pull images.
    pub fn timeout_secs(self) -> u64 {
        if self == Self::Up {
            600
        } else {
            120
        }
    }
}

/// Containers sharing a `com.docker.compose.project` label.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComposeProject {
    /// `None` for a pinned folder with no containers yet, where compose
    /// derives the name itself.
    pub name: Option<String>,
    pub working_dir: Option<String>,
    pub config_files: Vec<String>,
    pub containers: Vec<Container>,
    /// The active workspace's folder is this project's directory.
    pub pinned: bool,
}

impl ComposeProject {
    pub fn id(&self) -> String {
        match &self.name {
            Some(name) => name.clone(),
            None => format!("dir:{}", self.working_dir.as_deref().unwrap_or("")),
        }
    }

    pub fn display_name(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        match &self.working_dir {
            Some(dir) => {
                let trimmed = dir.trim_end_matches('/');
                trimmed.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or(trimmed).to_string()
            }
            None => "compose".to_string(),
        }
    }

    pub fn running_count(&self) -> usize {
        running_count(&self.containers)
    }

    /// `docker` arguments for `action`. Config files that still exist are
    /// passed so `up` works from anywhere; the rest only need `-p`.
    pub fn arguments(&self, action: ComposeAction, file_exists: impl Fn(&str) -> bool) -> Vec<String> {
        let mut args = vec!["compose".to_string()];
        if let Some(name) = &self.name {
            args.extend(["-p".to_string(), name.clone()]);
        }
        for file in self.config_files.iter().filter(|f| file_exists(f)) {
            args.extend(["-f".to_string(), file.clone()]);
        }
        if let Some(dir) = &self.working_dir {
            if self.name.is_none() || action == ComposeAction::Up {
                args.extend(["--project-directory".to_string(), dir.clone()]);
            }
        }
        args.extend(action.arguments().iter().map(|a| a.to_string()));
        args
    }

    /// The shell line for `docker compose … <rest>` in a terminal.
    pub fn shell_command(&self, rest: &str) -> String {
        let quote = boo_plugin::host::shell_quote;
        let mut parts = vec!["docker".to_string(), "compose".to_string()];
        if let Some(name) = &self.name {
            parts.extend(["-p".to_string(), quote(name)]);
        }
        if let (None, Some(dir)) = (&self.name, &self.working_dir) {
            parts.extend(["--project-directory".to_string(), quote(dir)]);
        }
        parts.push(rest.to_string());
        parts.join(" ")
    }
}

/// A shell in the container, for a new tab.
pub fn exec_command(name: &str) -> String {
    format!("docker exec -it {} sh", boo_plugin::host::shell_quote(name))
}

/// The container's log, followed, for a new tab.
pub fn logs_command(name: &str) -> String {
    format!("docker logs --tail 100 -f {}", boo_plugin::host::shell_quote(name))
}

/// The container's JSON in a pager, for a new tab.
pub fn inspect_command(name: &str) -> String {
    format!("docker inspect {} | less", boo_plugin::host::shell_quote(name))
}

/// Whether `folder` holds a compose file.
pub fn has_compose_file(folder: &str, file_exists: impl Fn(&str) -> bool) -> bool {
    let folder = folder.trim_end_matches('/');
    COMPOSE_FILE_NAMES.iter().any(|name| file_exists(&format!("{folder}/{name}")))
}

/// Projects (pinned first, then by name) and the containers outside any
/// project. `pinned_folder` is the workspace folder when it holds a compose
/// file: the project started from there is pinned, or an empty placeholder
/// stands in so it can be brought up. `canonical` resolves symlinks.
pub fn group(
    containers: &[Container],
    pinned_folder: Option<&str>,
    canonical: impl Fn(&str) -> String,
) -> (Vec<ComposeProject>, Vec<Container>) {
    let mut projects: Vec<ComposeProject> = Vec::new();
    let mut loose = Vec::new();
    for container in containers {
        let Some(name) = &container.compose_project else {
            loose.push(container.clone());
            continue;
        };
        let index = match projects.iter().position(|p| p.name.as_ref() == Some(name)) {
            Some(i) => i,
            None => {
                projects.push(ComposeProject { name: Some(name.clone()), ..ComposeProject::default() });
                projects.len() - 1
            }
        };
        let project = &mut projects[index];
        if project.working_dir.is_none() {
            project.working_dir = container.compose_working_dir.clone();
        }
        if project.config_files.is_empty() {
            project.config_files = container.compose_config_files.clone();
        }
        project.containers.push(container.clone());
    }
    if let Some(folder) = pinned_folder {
        let target = canonical(folder);
        match projects.iter_mut().find(|p| p.working_dir.as_deref().map(&canonical) == Some(target.clone())) {
            Some(project) => project.pinned = true,
            None => projects.push(ComposeProject {
                name: None,
                working_dir: Some(folder.to_string()),
                pinned: true,
                ..ComposeProject::default()
            }),
        }
    }
    for project in &mut projects {
        project.containers.sort_by(|a, b| {
            natural_cmp(
                a.compose_service.as_deref().unwrap_or(&a.name),
                b.compose_service.as_deref().unwrap_or(&b.name),
            )
        });
    }
    projects.sort_by(|a, b| b.pinned.cmp(&a.pinned).then_with(|| natural_cmp(&a.display_name(), &b.display_name())));
    (projects, loose)
}

/// Case-insensitive order with digit runs compared as numbers, like
/// Finder's (`web2` before `web10`).
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut a = a.chars().peekable();
    let mut b = b.chars().peekable();
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = a.peek().copied().filter(char::is_ascii_digit) {
                    na.push(c);
                    a.next();
                }
                let mut nb = String::new();
                while let Some(c) = b.peek().copied().filter(char::is_ascii_digit) {
                    nb.push(c);
                    b.next();
                }
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let order = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTAINERS: &str = r#"[
      {"Id":"0123456789abcdef0123","Names":["/web-1"],"Image":"nginx:latest","Status":"Up 2 hours","State":"running",
       "Created":1700000000,
       "Ports":[{"IP":"0.0.0.0","PrivatePort":80,"PublicPort":8080,"Type":"tcp"},
                {"IP":"::","PrivatePort":80,"PublicPort":8080,"Type":"tcp"},
                {"IP":"127.0.0.1","PrivatePort":5432,"PublicPort":5432,"Type":"tcp"},
                {"PrivatePort":443,"Type":"tcp"}],
       "Labels":{"com.docker.compose.project":"shop","com.docker.compose.service":"web",
                 "com.docker.compose.project.working_dir":"/src/shop",
                 "com.docker.compose.project.config_files":"/src/shop/compose.yaml, /src/shop/extra.yaml"}},
      {"Id":"fedcba9876543210","Names":["/old"],"Image":"sha256:abcdef0123456789abcdef","Status":"Exited (0) 3 days ago",
       "State":"exited","Labels":{}},
      {"Id":"broken"}
    ]"#;

    #[test]
    fn parses_containers_like_swift() {
        let list = parse_containers(CONTAINERS);
        assert_eq!(list.len(), 2);
        let web = &list[0];
        assert_eq!(web.id, "0123456789ab");
        assert_eq!(web.name, "web-1");
        assert_eq!(web.state, ContainerState::Running);
        assert_eq!(web.ports, "8080->80/tcp, 127.0.0.1:5432->5432/tcp, 443/tcp");
        assert_eq!(web.first_public_port(), Some(8080));
        assert_eq!(web.created, Some(1_700_000_000));
        assert_eq!(web.compose_project.as_deref(), Some("shop"));
        assert_eq!(web.compose_service.as_deref(), Some("web"));
        assert_eq!(web.compose_config_files, ["/src/shop/compose.yaml", "/src/shop/extra.yaml"]);
        let old = &list[1];
        assert_eq!(old.state, ContainerState::Exited);
        assert_eq!(old.image_label(), "sha256:abcdef012345");
        assert_eq!(old.compose_project, None);
        assert_eq!(old.first_public_port(), None);
        assert!(parse_containers("not json").is_empty());
    }

    #[test]
    fn parses_images_networks_volumes() {
        let images = parse_images(
            r#"[{"Id":"sha256:aaaabbbbccccdddd","RepoTags":["<none>:<none>","app:1.0"],"Size":1048576,"Created":5},
                {"Id":"sha256:1111","RepoTags":null,"Size":3}]"#,
        );
        assert_eq!(
            images[0],
            Image { id: "aaaabbbbcccc".into(), repo_tag: "app:1.0".into(), size: 1_048_576, created: Some(5) }
        );
        assert_eq!(images[1].repo_tag, "<none>");

        let networks = parse_networks(
            r#"[{"Id":"0123456789abcdef","Name":"shop_default","Driver":"bridge","Scope":"local"},
                {"Id":"x","Name":"bridge"},{"Id":"y","Name":"host"},{"Id":"z","Name":"none"}]"#,
        );
        assert_eq!(networks.len(), 1);
        assert_eq!(networks[0].id, "0123456789ab");

        let volumes = parse_volumes(
            r#"{"Volumes":[{"Name":"data","Driver":"local","Mountpoint":"/var/lib/x"}],"Warnings":null}"#,
        );
        assert_eq!(
            volumes,
            vec![Volume { name: "data".into(), driver: "local".into(), mountpoint: "/var/lib/x".into() }]
        );
        assert!(parse_volumes(r#"{"Volumes":null}"#).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn http_responses_plain_and_chunked() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK";
        assert_eq!(parse_http_response(plain).unwrap(), (200, b"OK".to_vec()));
        let chunked = b"HTTP/1.1 404 Not Found\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"me\r\nb;x=1\r\nssage\":\"no\"\r\n2\r\n}\n\r\n0\r\n\r\n";
        let (status, body) = parse_http_response(chunked).unwrap();
        assert_eq!(status, 404);
        assert_eq!(api_error(&String::from_utf8(body).unwrap()), "no");
        assert!(parse_http_response(b"garbage").is_err());
    }

    #[test]
    fn socket_search_order() {
        assert_eq!(
            socket_candidates(Some("unix:///tmp/d.sock"), Some("/home/u")),
            [
                "/tmp/d.sock",
                "/home/u/.colima/default/docker.sock",
                "/home/u/.colima/docker.sock",
                "/home/u/.docker/run/docker.sock",
                "/var/run/docker.sock"
            ]
        );
        assert_eq!(socket_candidates(Some("tcp://x:2375"), None), ["/var/run/docker.sock"]);
    }

    #[test]
    fn titles_status_and_ages() {
        let mut list =
            vec![Container::new("a", "a", ContainerState::Running), Container::new("b", "b", ContainerState::Running)];
        assert_eq!(status_text(&list).as_deref(), Some("2 running"));
        assert_eq!(containers_title(&list), "Containers (2)");
        list.push(Container::new("c", "c", ContainerState::Exited));
        assert_eq!(status_text(&list).as_deref(), Some("2/3 running"));
        assert_eq!(containers_title(&list), "Containers (2/3)");
        assert_eq!(status_text(&[]), None);
        assert_eq!(containers_title(&[]), "Containers");
        assert_eq!(counted("Images", 0), "Images");
        assert_eq!(counted("Images", 4), "Images (4)");
        assert_eq!(relative_age(Some(100), 142).as_deref(), Some("42s"));
        assert_eq!(relative_age(Some(0), 3599).as_deref(), Some("59m"));
        assert_eq!(relative_age(Some(0), 7200).as_deref(), Some("2h"));
        assert_eq!(relative_age(Some(0), 200_000).as_deref(), Some("2d"));
        assert_eq!(relative_age(Some(10), 5), None);
        assert_eq!(relative_age(None, 5), None);
    }

    fn composed(name: &str, project: &str, service: &str, state: ContainerState) -> Container {
        let mut c = Container::new(name, name, state);
        c.compose_project = Some(project.into());
        c.compose_service = Some(service.into());
        c.compose_working_dir = Some(format!("/src/{project}"));
        c.compose_config_files = vec![format!("/src/{project}/compose.yaml")];
        c
    }

    #[test]
    fn groups_compose_projects() {
        let containers = vec![
            composed("s-web10", "shop", "web10", ContainerState::Running),
            Container::new("loose", "loose", ContainerState::Running),
            composed("s-web2", "shop", "web2", ContainerState::Exited),
            composed("api-1", "api", "api", ContainerState::Running),
        ];
        let id = |s: &str| s.to_string();
        let (projects, loose) = group(&containers, None, id);
        assert_eq!(loose.len(), 1);
        let names: Vec<_> = projects.iter().map(ComposeProject::display_name).collect();
        assert_eq!(names, ["api", "shop"]);
        let services: Vec<_> = projects[1].containers.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(services, ["s-web2", "s-web10"]);
        assert_eq!(projects[1].running_count(), 1);

        let (projects, _) = group(&containers, Some("/src/shop"), id);
        assert!(projects[0].pinned && projects[0].name.as_deref() == Some("shop"));

        let (projects, _) = group(&containers, Some("/work/new-app/"), id);
        assert_eq!(projects[0].name, None);
        assert_eq!(projects[0].display_name(), "new-app");
        assert_eq!(projects[0].id(), "dir:/work/new-app/");
        assert!(projects[0].containers.is_empty());
    }

    #[test]
    fn compose_arguments_and_shell_lines() {
        let project = ComposeProject {
            name: Some("shop".into()),
            working_dir: Some("/src/shop".into()),
            config_files: vec!["/src/shop/compose.yaml".into(), "/gone.yaml".into()],
            ..ComposeProject::default()
        };
        let exists = |f: &str| f != "/gone.yaml";
        assert_eq!(
            project.arguments(ComposeAction::Up, exists),
            ["compose", "-p", "shop", "-f", "/src/shop/compose.yaml", "--project-directory", "/src/shop", "up", "-d"]
        );
        assert_eq!(
            project.arguments(ComposeAction::Down, exists),
            ["compose", "-p", "shop", "-f", "/src/shop/compose.yaml", "down"]
        );
        assert_eq!(project.shell_command("logs --tail 100 -f"), "docker compose -p shop logs --tail 100 -f");

        let pinned = ComposeProject { working_dir: Some("/my app".into()), pinned: true, ..ComposeProject::default() };
        assert_eq!(
            pinned.arguments(ComposeAction::Stop, exists),
            ["compose", "--project-directory", "/my app", "stop"]
        );
        assert_eq!(pinned.shell_command("ps"), "docker compose --project-directory '/my app' ps");
        assert_eq!(ComposeAction::Up.timeout_secs(), 600);
        assert_eq!(ComposeAction::Down.timeout_secs(), 120);
    }

    #[test]
    fn compose_file_detection_and_natural_order() {
        assert!(has_compose_file("/a/", |p| p == "/a/docker-compose.yml"));
        assert!(!has_compose_file("/a", |_| false));
        assert_eq!(natural_cmp("web2", "web10"), Ordering::Less);
        assert_eq!(natural_cmp("Api", "api"), Ordering::Equal);
        assert_eq!(natural_cmp("b", "A"), Ordering::Greater);
        assert_eq!(natural_cmp("x", "x1"), Ordering::Less);
    }

    #[test]
    fn terminal_commands_quote_names() {
        assert_eq!(exec_command("web-1"), "docker exec -it web-1 sh");
        assert_eq!(logs_command("my app"), "docker logs --tail 100 -f 'my app'");
        assert_eq!(inspect_command("db"), "docker inspect db | less");
    }
}

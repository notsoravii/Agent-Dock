use agentdock_core::Scope;
use clap::{Args, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

/// One terminal. Every agent. Complete control.
///
/// Run without a command to open the terminal interface.
#[derive(Parser)]
#[command(name = "agentdock", version, propagate_version = true, disable_help_subcommand = true)]
pub struct Cli {
    #[command(flatten)]
    pub global: Global,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Args, Clone)]
#[command(next_help_heading = "Global options")]
pub struct Global {
    /// Print machine-readable JSON
    #[arg(long, global = true)]
    pub json: bool,
    /// Use this project instead of the current directory
    #[arg(long, global = true, value_name = "DIR")]
    pub project: Option<PathBuf>,
    /// Apply changes without asking
    #[arg(long, short = 'y', global = true)]
    pub yes: bool,
    /// Show what would change and stop
    #[arg(long, global = true)]
    pub dry_run: bool,
    /// Disable colors (also: NO_COLOR)
    #[arg(long, global = true)]
    pub no_color: bool,
}

#[derive(Subcommand)]
pub enum Command {
    /// Look for agents, skills, servers and credentials, and report what changed
    Scan,
    /// One-screen summary
    Status,
    /// Check that AgentDock itself can work here
    Doctor,
    /// Show how agents, skills, servers, providers and credentials connect
    Map(MapArgs),
    /// Inspect AI agents
    #[command(subcommand)]
    Agents(Agents),
    /// Manage skills
    #[command(subcommand)]
    Skills(Skills),
    /// Manage API providers and their keys
    #[command(subcommand)]
    Api(Api),
    /// Manage MCP servers
    #[command(subcommand)]
    Mcp(Mcp),
    /// List every credential reference, masked
    Credentials,
    /// List problems and recommendations
    Audit,
    /// Create and manage backups
    Backup(BackupArgs),
    /// Restore files from a backup
    Restore(RestoreArgs),
    /// List past changes
    History {
        /// Number of entries
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Work with agent configuration files
    #[command(subcommand)]
    Config(Config),
    /// Run a program with keys from the OS credential store in its environment
    Exec {
        #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
}

#[derive(Args)]
pub struct MapArgs {
    /// Only connections of this agent, skill, server, provider or variable
    pub name: Option<String>,
    /// Only connections that do not work
    #[arg(long, group = "view")]
    pub broken: bool,
    /// Only MCP servers used by several agents
    #[arg(long, group = "view")]
    pub shared: bool,
    /// Only things one agent sees twice
    #[arg(long, group = "view")]
    pub duplicates: bool,
    /// Only things nothing uses
    #[arg(long, group = "view")]
    pub removable: bool,
}

#[derive(Subcommand)]
pub enum Agents {
    /// List supported agents and which are installed
    List,
    /// Everything about one agent
    Inspect { agent: String },
    /// What AgentDock can do with each agent
    Matrix,
}

/// Agents to act on.
#[derive(Args)]
pub struct Targets {
    /// Agent, or several separated by commas
    #[arg(long = "agent", short = 'a', value_delimiter = ',', value_name = "AGENT")]
    pub agents: Vec<String>,
    #[command(flatten)]
    pub place: Place,
}

#[derive(Args)]
pub struct Place {
    /// Use the project's configuration instead of the user's
    #[arg(long, short = 'l')]
    pub local: bool,
}

impl Place {
    pub fn scope(&self) -> Scope {
        if self.local { Scope::Project } else { Scope::Global }
    }
}

#[derive(Subcommand)]
pub enum Skills {
    /// List installed skills
    List {
        /// Only skills this agent loads
        #[arg(long, short = 'a')]
        agent: Option<String>,
        /// Only skills no agent loads
        #[arg(long)]
        unused: bool,
    },
    /// Search names and descriptions
    Search {
        query: String,
        /// Search a folder or Git repository instead of installed skills
        #[arg(long = "in", value_name = "SOURCE")]
        source: Option<String>,
    },
    /// Details of one skill
    Inspect { name: String },
    /// Install from a folder, a Git URL or owner/repo[/folder][#branch]
    Install {
        /// Folder, Git URL or owner/repo
        source: String,
        /// Which skill, when the source has several
        #[arg(long)]
        skill: Option<String>,
        #[command(flatten)]
        targets: Targets,
    },
    /// Make an installed skill available to more agents
    Connect {
        /// Name, or full path when several skills share it
        name: String,
        #[command(flatten)]
        targets: Targets,
    },
    /// Stop one agent from loading a skill
    Disconnect {
        name: String,
        #[arg(long, short = 'a')]
        agent: String,
        /// Agree that other agents sharing the folder lose it too
        #[arg(long)]
        shared: bool,
    },
    /// Delete a skill everywhere it is installed
    Remove {
        name: String,
        /// Agree that every agent using it loses it
        #[arg(long)]
        shared: bool,
    },
    /// Update skills from where they were installed
    Update {
        name: Option<String>,
        /// Only look for updates
        #[arg(long)]
        check: bool,
    },
}

#[derive(Subcommand)]
pub enum Api {
    /// List providers, the agents that use them and their credentials
    List,
    /// Details and agent compatibility of one provider
    Inspect { provider: String },
    /// Register a provider, optionally with a key in the OS credential store
    Add {
        /// A built-in id such as openrouter, or a new one with --base-url
        id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, value_name = "URL")]
        base_url: Option<String>,
        /// Environment variable that holds the key (its name, not the key)
        #[arg(long, value_name = "NAME")]
        env: Option<String>,
        /// Default model for new connections
        #[arg(long)]
        model: Option<String>,
        /// Ask for the key and keep it in the OS credential store
        #[arg(long)]
        store_key: bool,
    },
    /// Unregister a provider and delete its stored key
    Remove { id: String },
    /// Write a provider into agents' configuration
    Connect {
        id: String,
        #[command(flatten)]
        targets: Targets,
        /// Model to select
        #[arg(long)]
        model: Option<String>,
    },
    /// Remove a provider from an agent's configuration, yours and the project's
    Disconnect {
        id: String,
        #[arg(long, short = 'a')]
        agent: String,
    },
    /// Check a key with the provider (sends the key to that provider)
    Test {
        id: String,
        /// Test the address and key this agent is configured with
        #[arg(long, short = 'a')]
        agent: Option<String>,
        /// List the models
        #[arg(long)]
        models: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum RemoteKind {
    Http,
    Sse,
}

#[derive(Args)]
pub struct SecretChoice {
    /// Replace literal secrets by environment variable references
    #[arg(long, group = "secret_choice")]
    pub use_env: bool,
    /// Write literal secrets into the new file as well
    #[arg(long, group = "secret_choice")]
    pub copy_secrets: bool,
}

#[derive(Subcommand)]
pub enum Mcp {
    /// List configured servers
    List {
        #[arg(long, short = 'a')]
        agent: Option<String>,
    },
    /// Details of one server
    Inspect { name: String },
    /// Add a new server: `mcp add NAME --agent A -- COMMAND ARGS` or `--url URL`
    Add {
        /// Name the agents will show
        name: String,
        #[command(flatten)]
        targets: Targets,
        /// Address of a remote server
        #[arg(long, conflicts_with = "command")]
        url: Option<String>,
        #[arg(long, value_enum, default_value = "http", requires = "url")]
        transport: RemoteKind,
        /// NAME to pass through, or NAME=VALUE; ${VAR} refers to a variable
        #[arg(long, short = 'e', value_name = "NAME[=VALUE]", conflicts_with = "url")]
        env: Vec<String>,
        /// "Name: value"; ${VAR} refers to a variable
        #[arg(long, short = 'H', value_name = "HEADER", requires = "url")]
        header: Vec<String>,
        #[command(flatten)]
        secrets: SecretChoice,
        /// Program and arguments of a local server
        #[arg(last = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// Copy a server to more agents
    Connect {
        name: String,
        #[command(flatten)]
        targets: Targets,
        /// Agent to copy from, when definitions differ
        #[arg(long)]
        from: Option<String>,
        /// Name to use for the copy
        #[arg(long = "as", value_name = "NAME")]
        rename: Option<String>,
        #[command(flatten)]
        secrets: SecretChoice,
    },
    /// Remove a server from one agent
    Disconnect {
        name: String,
        #[arg(long, short = 'a')]
        agent: String,
        #[command(flatten)]
        place: Place,
    },
    /// Remove a server from every agent
    Remove {
        name: String,
        /// Agree that every agent using it loses it
        #[arg(long)]
        shared: bool,
    },
    /// Check configuration without starting anything
    Validate { name: Option<String> },
    /// Start or contact a server and perform the MCP handshake
    Test {
        name: String,
        /// Test this agent's definition
        #[arg(long, short = 'a')]
        agent: Option<String>,
        /// Seconds to wait
        #[arg(long, default_value_t = 30)]
        timeout: u64,
    },
    /// Print servers as a shareable document without secrets
    Export { names: Vec<String> },
    /// Add servers from an exported file or .mcp.json
    Import {
        file: PathBuf,
        /// Only this server
        #[arg(long)]
        name: Option<String>,
        #[command(flatten)]
        targets: Targets,
        #[command(flatten)]
        secrets: SecretChoice,
    },
}

#[derive(Args)]
pub struct BackupArgs {
    #[command(subcommand)]
    pub action: Option<Backup>,
    #[command(flatten)]
    pub create: BackupCreate,
}

#[derive(Args)]
pub struct BackupCreate {
    /// Only what this agent uses
    #[arg(long, short = 'a')]
    pub agent: Option<String>,
    /// Skills
    #[arg(long)]
    pub skills: bool,
    /// Files that define MCP servers
    #[arg(long)]
    pub mcp: bool,
    /// Files that define providers
    #[arg(long)]
    pub providers: bool,
    /// Also back up files that only hold credentials
    #[arg(long)]
    pub credential_files: bool,
    /// Store secrets in plaintext in the backup
    #[arg(long)]
    pub include_secrets: bool,
}

#[derive(Subcommand)]
pub enum Backup {
    /// List backups
    List,
    /// Contents of a backup
    Show { id: String },
    /// Check backups against their checksums
    Verify { id: Option<String> },
    /// Delete a backup and its stored secrets
    Delete { id: String },
    /// Delete all but the newest backups
    Prune {
        #[arg(long, value_name = "COUNT")]
        keep: usize,
    },
}

#[derive(Args)]
pub struct RestoreArgs {
    /// Backup id, see `agentdock backup list`
    #[arg(required_unless_present = "last")]
    pub id: Option<String>,
    /// Undo the most recent change
    #[arg(long, conflicts_with = "id")]
    pub last: bool,
    /// Only files of this agent
    #[arg(long, short = 'a')]
    pub agent: Option<String>,
    /// Only this file or folder
    #[arg(long)]
    pub path: Option<PathBuf>,
}

#[derive(Subcommand)]
pub enum Config {
    /// List the configuration files of every agent
    Files,
    /// Check that every configuration file can be parsed
    Validate,
    /// Write the masked inventory as JSON
    Export {
        /// File to write; prints when omitted
        #[arg(long, short = 'o')]
        output: Option<PathBuf>,
    },
}

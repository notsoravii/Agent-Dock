//! Credentials: the OS credential store, and the masked table of which secret
//! is used where.

use agentdock_core::{CredSource, CredStatus, Credential, Env, Inventory, mask};
use anyhow::{Context, Result, bail};
use std::cell::RefCell;
use std::collections::BTreeMap;

/// Somewhere safe to keep a secret. The real one is the OS keychain.
pub trait SecretStore {
    fn set(&self, account: &str, secret: &str) -> Result<()>;
    fn get(&self, account: &str) -> Result<Option<String>>;
    fn delete(&self, account: &str) -> Result<()>;
    /// Human-readable name, for messages.
    fn name(&self) -> &'static str;
}

const SERVICE: &str = "agentdock";

/// Windows Credential Manager, macOS Keychain or the freedesktop Secret Service.
pub struct Keychain;

impl Keychain {
    fn entry(account: &str) -> Result<keyring::Entry> {
        keyring::Entry::new(SERVICE, account).context("the OS credential store is not available")
    }
}

impl SecretStore for Keychain {
    fn set(&self, account: &str, secret: &str) -> Result<()> {
        Self::entry(account)?.set_password(secret).context("the OS credential store refused the secret")
    }
    fn get(&self, account: &str) -> Result<Option<String>> {
        match Self::entry(account)?.get_password() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e).context("the OS credential store could not be read"),
        }
    }
    fn delete(&self, account: &str) -> Result<()> {
        match Self::entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e).context("the OS credential store could not be changed"),
        }
    }
    fn name(&self) -> &'static str {
        match agentdock_core::Os::current() {
            agentdock_core::Os::Windows => "Windows Credential Manager",
            agentdock_core::Os::MacOs => "macOS Keychain",
            agentdock_core::Os::Linux => "Secret Service",
        }
    }
}

/// Used when `AGENTDOCK_KEYCHAIN=off`: remembers nothing, says so.
pub struct NoStore;

impl SecretStore for NoStore {
    fn set(&self, _: &str, _: &str) -> Result<()> {
        bail!("the OS credential store is turned off (AGENTDOCK_KEYCHAIN=off)")
    }
    fn get(&self, _: &str) -> Result<Option<String>> {
        Ok(None)
    }
    fn delete(&self, _: &str) -> Result<()> {
        Ok(())
    }
    fn name(&self) -> &'static str {
        "no credential store"
    }
}

/// For tests: lives and dies with the process.
#[derive(Default)]
pub struct MemoryStore(RefCell<BTreeMap<String, String>>);

impl SecretStore for MemoryStore {
    fn set(&self, account: &str, secret: &str) -> Result<()> {
        self.0.borrow_mut().insert(account.into(), secret.into());
        Ok(())
    }
    fn get(&self, account: &str) -> Result<Option<String>> {
        Ok(self.0.borrow().get(account).cloned())
    }
    fn delete(&self, account: &str) -> Result<()> {
        self.0.borrow_mut().remove(account);
        Ok(())
    }
    fn name(&self) -> &'static str {
        "memory"
    }
}

pub fn store_for(env: &Env) -> Box<dyn SecretStore> {
    match env.var("AGENTDOCK_KEYCHAIN") {
        Some("off") => Box::new(NoStore),
        _ => Box::new(Keychain),
    }
}

/// Keychain account holding the key registered for a provider.
pub fn provider_account(id: &str) -> String {
    format!("provider/{id}")
}

/// Build the credential table and the list of unset variables. Secrets are
/// compared here, in memory, to find reuse; only masks and group numbers leave.
pub fn collect(env: &Env, inventory: &Inventory) -> (Vec<Credential>, Vec<String>) {
    let mut rows: Vec<(Credential, Option<String>)> = vec![];
    let mut missing: Vec<String> = vec![];

    // The process environment wins; otherwise the `.env` files this agent loads.
    let from_env = |agent: &str, var: &str| {
        let dotenv = || inventory.agent(agent)?.dotenv.iter().find(|d| d.name == var && !d.value.is_empty());
        match env.var(var).or_else(|| Some(dotenv()?.value.as_str())) {
            Some(value) => (mask::mask(value), CredStatus::Present, Some(value.to_string())),
            None => ("—".to_string(), CredStatus::Missing, None),
        }
    };

    let origin = |agent: &str, var: &str| {
        let dotenv = || inventory.agent(agent)?.dotenv.iter().find(|d| d.name == var && !d.value.is_empty());
        match dotenv().filter(|_| env.var(var).is_none()) {
            Some(d) => format!("env ${var} from {}", inventory.show(&d.file)),
            None => format!("env ${var}"),
        }
    };

    for p in inventory.providers() {
        let (name, (masked, status, secret)) = match &p.credential {
            CredSource::Env(var) => (var.clone(), from_env(p.agent, var)),
            CredSource::Literal { field, secret } => {
                (field.clone(), (mask::mask(secret), CredStatus::Exposed, Some(secret.clone())))
            }
            CredSource::AgentManaged(how) => (how.to_string(), ("—".into(), CredStatus::Unverified, None)),
            CredSource::NotNeeded => continue,
            CredSource::Unknown => ("—".into(), ("—".into(), CredStatus::Missing, None)),
        };
        if let (CredSource::Env(var), CredStatus::Missing) = (&p.credential, status) {
            missing.push(var.clone());
        }
        rows.push((
            Credential {
                owner: p.kind.clone(),
                agent: p.agent,
                source: match &p.credential {
                    CredSource::Env(var) => origin(p.agent, var),
                    other => other.describe(),
                },
                name,
                masked,
                status,
                file: p.file.clone(),
                group: None,
            },
            secret,
        ));
    }

    for server in inventory.mcp() {
        let mut push =
            |name: String, source: String, (masked, status, secret): (String, CredStatus, Option<String>)| {
                rows.push((
                    Credential {
                        owner: format!("mcp:{}", server.name),
                        agent: server.agent,
                        source,
                        name,
                        masked,
                        status,
                        file: server.file.clone(),
                        group: None,
                    },
                    secret,
                ));
            };
        for (name, secret) in server.transport.literal_secrets() {
            push(name, "plaintext in file".into(), (mask::mask(secret), CredStatus::Exposed, Some(secret.into())));
        }
        for var in server.transport.required_env() {
            let found = from_env(server.agent, &var);
            if found.1 == CredStatus::Missing {
                missing.push(var.clone());
            }
            if mask::is_secret_name(&var) {
                push(var.clone(), origin(server.agent, &var), found);
            }
        }
    }

    let mut groups: Vec<String> = vec![];
    let table = rows
        .into_iter()
        .map(|(mut row, secret)| {
            row.group = secret.map(|s| match groups.iter().position(|g| *g == s) {
                Some(i) => i + 1,
                None => {
                    groups.push(s);
                    groups.len()
                }
            });
            row
        })
        .collect();
    missing.sort();
    missing.dedup();
    (table, missing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentdock_core::*;

    const KEY: &str = "sk-or-abcdefghijklmnopqrstuvwxyz";

    fn agent(providers: Vec<ProviderRef>, mcp: Vec<McpServer>) -> Agent {
        let none = Cap::none("");
        Agent {
            id: "a",
            name: "A",
            installed: true,
            evidence: vec![],
            binary: None,
            version: None,
            capabilities: Capabilities {
                detection: none,
                version: none,
                skills: none,
                mcp: none,
                providers: none,
                credentials: none,
            },
            files: vec![],
            skill_dirs: vec![],
            mcp,
            providers,
            dotenv: vec![],
        }
    }

    fn provider(credential: CredSource) -> ProviderRef {
        ProviderRef {
            id: "openrouter".into(),
            kind: "openrouter".into(),
            agent: "a",
            scope: Scope::Global,
            file: "f".into(),
            pointer: vec!["apiKey".into()],
            base_url: None,
            models: vec![],
            credential,
            active: false,
        }
    }

    #[test]
    fn table_is_masked_and_groups_reused_keys() {
        let env = Env::new(Os::Linux, "/h").with_var("OR_KEY", KEY);
        let mcp = McpServer {
            name: "gh".into(),
            agent: "a",
            scope: Scope::Global,
            file: "f".into(),
            pointer: vec![],
            transport: Transport::Stdio {
                command: Val::lit("x"),
                args: vec![],
                cwd: None,
                env: vec![("TOKEN".into(), Val::lit("hunter2")), ("T2".into(), Val::env("UNSET_TOKEN"))],
            },
            enabled: true,
            extras: vec![],
        };
        let inv = Inventory {
            agents: vec![agent(
                vec![
                    provider(CredSource::Env("OR_KEY".into())),
                    provider(CredSource::Literal { field: "apiKey".into(), secret: KEY.into() }),
                    provider(CredSource::NotNeeded),
                ],
                vec![mcp],
            )],
            ..Default::default()
        };
        let (rows, missing) = collect(&env, &inv);
        assert_eq!(
            rows.iter().map(|r| r.status).collect::<Vec<_>>(),
            [CredStatus::Present, CredStatus::Exposed, CredStatus::Exposed, CredStatus::Missing]
        );
        assert_eq!(rows[0].group, rows[1].group);
        assert_ne!(rows[0].group, rows[2].group);
        assert_eq!(missing, ["UNSET_TOKEN"]);
        let text = format!("{rows:?}{}", serde_json::to_string(&rows).unwrap());
        assert!(!text.contains("abcdefgh") && !text.contains("hunter2"), "{text}");
    }

    #[test]
    fn a_disabled_store_fails_loudly_on_write() {
        assert!(NoStore.set("a", "b").is_err());
        assert_eq!(NoStore.get("a").unwrap(), None);
    }
}

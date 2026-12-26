//! API providers: the registry, connecting them to agents, and — only when
//! explicitly asked — checking that a key works.

use agentdock_adapters::{Adapter, ProviderSpec, catalog, catalog::Auth, find};
use agentdock_backup::{Ctx, Plan};
use agentdock_core::*;
use agentdock_credentials::provider_account;
use agentdock_storage::ProviderRecord;
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use std::time::Duration;

/// Validate a provider description before it is stored or written anywhere.
pub fn check(p: &ProviderRecord) -> Result<()> {
    let id_ok = (1..=40).contains(&p.id.len())
        && p.id.starts_with(|c: char| c.is_ascii_lowercase())
        && p.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'));
    ensure!(id_ok, "`{}` is not a valid provider id (lowercase letters, digits, - and _)", printable(&p.id));
    check_url(&p.base_url)?;
    if let Some(var) = &p.env_key {
        ensure!(
            val::is_var_name(var),
            "`{}` is not a valid environment variable name; give the name, not the key",
            mask::redact(var)
        );
    }
    Ok(())
}

fn check_url(url: &str) -> Result<()> {
    let host = catalog::host(url).with_context(|| format!("`{}` is not a URL", mask::redact_url(url)))?;
    ensure!(
        url.starts_with("https://") || (url.starts_with("http://") && is_local(&host)),
        "the address must use https"
    );
    ensure!(
        !url.contains(['@', '?', '#', '"', '\\']) && !url.contains(char::is_whitespace),
        "the address must not contain credentials or parameters"
    );
    Ok(())
}

fn is_local(host: &str) -> bool {
    host.starts_with("[::1]") || matches!(host.split(':').next(), Some("localhost" | "127.0.0.1"))
}

/// A registered provider, or one from the built-in catalog.
pub fn lookup(ctx: &Ctx, id: &str) -> Result<ProviderRecord> {
    if let Some(record) = ctx.store.provider(id)? {
        return Ok(record);
    }
    let Some(p) = catalog::by_id(id) else {
        let known: Vec<&str> = catalog::PROVIDERS.iter().map(|p| p.id).collect();
        bail!(
            "unknown provider `{id}`. Built in: {}. Register another with `agentdock api add <id> --base-url <url>`",
            known.join(", ")
        )
    };
    if let Some(record) = ctx.store.provider(p.id)? {
        return Ok(record);
    }
    Ok(ProviderRecord {
        id: p.id.into(),
        name: p.name.into(),
        base_url: p.base_url.into(),
        env_key: p.env.first().map(|e| e.to_string()),
        model: None,
    })
}

fn spec(p: &ProviderRecord, model: Option<&str>) -> ProviderSpec {
    ProviderSpec {
        id: p.id.clone(),
        name: p.name.clone(),
        base_url: p.base_url.clone(),
        env_key: p.env_key.clone(),
        model: model.map(String::from).or(p.model.clone()),
    }
}

/// Whether AgentDock can connect this provider to this agent, or why not. Asks
/// the adapter to produce the edit, so the answer is what would really happen.
pub fn compatible(env: &Env, adapter: &dyn Adapter, p: &ProviderRecord) -> Result<(), String> {
    // A model is a choice the user makes later, not an incompatibility.
    let spec = spec(p, Some(p.model.as_deref().unwrap_or("model")));
    adapter.provider_add(env, Scope::Global, &spec).map(|_| ()).map_err(|e| format!("{e:#}"))
}

pub fn plan_connect(
    ctx: &Ctx,
    inv: &Inventory,
    p: &ProviderRecord,
    model: Option<&str>,
    agents: &[&'static dyn Adapter],
    scope: Scope,
) -> Result<Plan> {
    check(p)?;
    ensure!(!agents.is_empty(), "choose at least one agent with --agent");
    ensure!(scope == Scope::Global || ctx.env.project.is_some(), "you are not inside a project");
    let mut plan = Plan::new("provider", format!("connect provider {}", p.id));
    let kind = catalog::identify(&p.id, Some(&p.base_url));
    for adapter in agents {
        let agent = inv.agent(adapter.id()).context("agent was not scanned")?;
        // Writing over an entry would drop settings we know nothing about.
        if let Some(there) = agent
            .providers
            .iter()
            .find(|q| q.scope == scope && q.file.is_file() && (q.id == p.id || (kind != "custom" && q.kind == kind)))
        {
            plan.notes.push(format!("{} already has {} in {}", adapter.name(), there.id, inv.show(&there.file)));
            continue;
        }
        let spec = spec(p, model);
        let edit = adapter.provider_add(ctx.env, scope, &spec)?;
        plan.edit(&edit.path, &edit.edits)?;
        plan.notes.extend(edit.notes);
        if let Some(var) = adapter.provider_key(&spec)
            && agent.environment(ctx.env).var(&var).is_none()
        {
            // `exec` hands out a stored key under the provider's own variable.
            let stored =
                p.env_key.as_ref() == Some(&var) && ctx.secrets.get(&provider_account(&p.id)).ok().flatten().is_some();
            let how = if stored {
                format!("start it with `agentdock exec -- {}`", adapter.binaries().first().unwrap_or(&adapter.id()))
            } else {
                "set it before starting the agent".into()
            };
            plan.warnings.push(format!("{} reads the key from ${var}, which is not set; {how}", adapter.name()));
        }
        if !agent.installed {
            plan.warnings.push(format!("{} does not appear to be installed", adapter.name()));
        }
    }
    Ok(plan)
}

pub fn plan_disconnect(ctx: &Ctx, inv: &Inventory, id: &str, adapter: &dyn Adapter) -> Result<Plan> {
    let agent = inv.agent(adapter.id()).context("agent was not scanned")?;
    let kind = catalog::by_id(id).map_or(id, |p| p.id);
    let exact: Vec<&ProviderRef> = agent.providers.iter().filter(|p| p.id == id).collect();
    let hits = if exact.is_empty() { agent.providers.iter().filter(|p| p.kind == kind).collect() } else { exact };
    ensure!(!hits.is_empty(), "{} is not connected to `{id}`", adapter.name());
    let mut plan = Plan::new("provider", format!("disconnect provider {id} from {}", adapter.name()));
    // Last first: removing a list entry shifts the ones after it.
    for p in hits.into_iter().rev() {
        if p.file == std::path::Path::new(ENVIRONMENT) {
            bail!(
                "{} finds {id} through the environment ({}); unset the variable to disconnect it",
                adapter.name(),
                p.credential.describe()
            );
        }
        let edit = adapter.provider_remove(ctx.env, p)?;
        if edit.delete {
            plan.remove(&edit.path)?;
        } else {
            plan.edit(&edit.path, &edit.edits)?;
        }
        plan.notes.extend(edit.notes);
        if p.active {
            plan.warnings.push(format!("{} currently uses this provider and will need another one", adapter.name()));
        }
    }
    Ok(plan)
}

/// Variables whose keys are in the OS credential store and not already set.
pub fn stored_env(ctx: &Ctx) -> Result<Vec<(String, String)>> {
    let mut out = vec![];
    for p in ctx.store.providers()? {
        if let Some(var) = p.env_key.filter(|v| ctx.env.var(v).is_none())
            && let Some(secret) = ctx.secrets.get(&provider_account(&p.id))?
        {
            out.push((var, secret));
        }
    }
    Ok(out)
}

// ---- testing ----

/// Everything a test will do, for the user to agree to beforehand.
pub struct Trial {
    pub provider: String,
    pub url: String,
    /// Where the key comes from, in words.
    pub key_source: String,
    auth: Auth,
    key: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub ok: bool,
    pub detail: String,
    pub models: Vec<String>,
    pub millis: u64,
}

/// Decide what would be sent where. With `agent`, exactly the endpoint and key
/// that agent is configured with; a key is never paired with another host.
pub fn plan_test(ctx: &Ctx, inv: &Inventory, id: &str, agent: Option<&str>) -> Result<Trial> {
    let (kind, base_url, source, key) = match agent {
        Some(agent) => {
            let agent = inv.agent(agent).context("agent was not scanned")?;
            let p = agent
                .providers
                .iter()
                .find(|p| p.id == id || p.kind == id)
                .with_context(|| format!("{} is not connected to `{id}`", agent.name))?;
            let base = p
                .base_url
                .clone()
                .or_else(|| catalog::by_id(&p.kind).map(|c| c.base_url.into()))
                .context("this provider has no known address")?;
            let key = match &p.credential {
                CredSource::Env(var) => agent.environment(ctx.env).var(var).map(String::from),
                CredSource::Literal { secret, .. } => Some(secret.clone()),
                CredSource::NotNeeded => None,
                CredSource::AgentManaged(how) => {
                    bail!("{} keeps this credential itself ({how}); test it from the agent", agent.name)
                }
                CredSource::Unknown => bail!("{} has no credential for `{id}`", agent.name),
            };
            (p.kind.clone(), base, p.credential.describe(), key)
        }
        None => {
            let p = lookup(ctx, id)?;
            let from_env = p.env_key.as_ref().and_then(|v| Some((format!("env ${v}"), ctx.env.var(v)?.to_string())));
            let found = match from_env {
                Some(hit) => Some(hit),
                None => ctx.secrets.get(&provider_account(&p.id))?.map(|s| (ctx.secrets.name().to_string(), s)),
            };
            let wanted = p.env_key.as_ref().map_or("no key".to_string(), |v| format!("env ${v}"));
            let (source, key) = found.map_or((wanted, None), |(s, k)| (s, Some(k)));
            (catalog::identify(&p.id, Some(&p.base_url)), p.base_url, source, key)
        }
    };
    check_url(&base_url)?;
    let known = catalog::by_id(&kind);
    let auth = known.map_or(Auth::Bearer, |p| p.auth);
    ensure!(
        key.is_some() || auth == Auth::None || known.is_none(),
        "no key was found for `{id}` ({source} is not set)"
    );
    // OpenRouter's model list is public; this endpoint needs a valid key.
    let path = if kind == "openrouter" { "key" } else { "models" };
    Ok(Trial {
        provider: kind,
        url: format!("{}/{path}", base_url.trim_end_matches('/')),
        key_source: source,
        auth,
        key,
    })
}

/// Send one GET request. Costs nothing: no text is generated.
pub fn test(trial: &Trial, limit: Duration) -> Report {
    let start = std::time::Instant::now();
    let mut report = request(trial, limit).unwrap_or_else(|e| Report {
        ok: false,
        detail: format!("{e:#}"),
        models: vec![],
        millis: 0,
    });
    if let Some(key) = &trial.key {
        report.detail = report.detail.replace(key, "••••");
    }
    report.detail = printable(&mask::redact(&report.detail));
    report.millis = start.elapsed().as_millis() as u64;
    report
}

fn request(trial: &Trial, limit: Duration) -> Result<Report> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(limit))
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .user_agent(concat!("agentdock/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let mut request = agent.get(&trial.url).header("Accept", "application/json");
    if let Some(key) = &trial.key {
        request = match trial.auth {
            Auth::Bearer | Auth::None => request.header("Authorization", format!("Bearer {key}")),
            Auth::Anthropic => request.header("x-api-key", key).header("anthropic-version", "2023-06-01"),
            Auth::Google => request.header("x-goog-api-key", key),
        };
    }
    let mut response = request.call().context("the provider could not be reached")?;
    let status = response.status().as_u16();
    match status {
        200..=299 => {}
        300..=399 => bail!("the provider answered with a redirect, which was not followed"),
        400 | 401 | 403 => bail!("reachable, but the key was rejected (HTTP {status})"),
        404 => bail!("reachable, but there is no API at this address (HTTP 404)"),
        429 => bail!("reachable, but the account is rate limited or out of credit (HTTP 429)"),
        _ => bail!("the provider answered with HTTP {status}"),
    }
    let body: serde_json::Value =
        response.body_mut().with_config().limit(8 * 1024 * 1024).read_json().context("the answer is not JSON")?;
    let list = body.get("data").or(body.get("models")).and_then(|v| v.as_array());
    let models: Vec<String> = list
        .into_iter()
        .flatten()
        .filter_map(|m| m.get("id").or(m.get("name"))?.as_str())
        .map(|m| printable(m.strip_prefix("models/").unwrap_or(m)))
        .collect();
    let detail = match trial.provider.as_str() {
        "openrouter" => "the key is valid".into(),
        // Its model list answers without a key too.
        "nvidia" => format!("reachable, {} model(s); NVIDIA does not check the key here", models.len()),
        _ => format!("connected, {} model(s)", models.len()),
    };
    Ok(Report { ok: true, detail, models, millis: 0 })
}

/// Agents that use a provider, for messages and listings.
pub fn users(inv: &Inventory, id: &str) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = inv.providers().filter(|p| p.kind == id || p.id == id).map(|p| p.agent).collect();
    out.dedup();
    out
}

/// Every agent that could be connected, with the reason for those that cannot.
pub fn compatibility(env: &Env, p: &ProviderRecord) -> Vec<(&'static str, Result<(), String>)> {
    agentdock_adapters::all().iter().map(|a| (a.id(), compatible(env, *a, p))).collect()
}

pub fn adapter(id: &str) -> Result<&'static dyn Adapter> {
    find(id)
}

#[cfg(test)]
mod tests;

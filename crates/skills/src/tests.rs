use crate::*;
use agentdock_adapters::{Adapter, find, inspect};
use agentdock_backup::{Change, Ctx, Plan, can_link, plan_restore};
use agentdock_core::{Inventory, Os};
use agentdock_credentials::MemoryStore;
use agentdock_storage::Store;
use agentdock_testing::Sandbox;
use std::process::Command;

struct Lab {
    s: Sandbox,
    store: Store,
    secrets: MemoryStore,
}

fn lab() -> Lab {
    Lab { s: Sandbox::full(Os::current()), store: Store::in_memory().unwrap(), secrets: MemoryStore::default() }
}

impl Lab {
    fn ctx(&self) -> Ctx<'_> {
        Ctx { env: &self.s.env, store: &self.store, secrets: &self.secrets }
    }
    fn scan(&self) -> Inventory {
        let agents: Vec<_> = agentdock_adapters::all().iter().map(|a| inspect(*a, &self.s.env)).collect();
        let skills = discover(&self.s.env, &agents);
        Inventory {
            home: self.s.env.home.clone(),
            project: self.s.env.project.clone(),
            agents,
            skills,
            ..Default::default()
        }
    }
    fn run(&self, plan: Plan) -> String {
        plan.apply(&self.ctx()).unwrap().backup
    }
    fn install(&self, from: &std::path::Path, agents: &[&'static dyn Adapter], scope: Scope) {
        let fetched = fetch(&Source::Local(from.into())).unwrap();
        self.run(plan_install(&self.ctx(), &self.scan(), &fetched, &fetched.candidates[0], agents, scope).unwrap());
    }
}

fn agents(ids: &[&str]) -> Vec<&'static dyn Adapter> {
    ids.iter().map(|i| find(i).unwrap()).collect()
}

fn users(inv: &Inventory, name: &str) -> Vec<&'static str> {
    let mut out: Vec<_> = inv.skills.iter().filter(|s| s.name == name).flat_map(|s| s.agents.clone()).collect();
    out.sort();
    out.dedup();
    out
}

#[test]
fn skill_files_are_validated() {
    let check = |text: &str| parse_skill_md(text, "pdf").problems.join("; ");
    assert_eq!(check("---\nname: pdf\ndescription: Reads PDFs\n---\nbody"), "");
    assert_eq!(check("\u{feff}---\r\nname: pdf\r\ndescription: Reads PDFs\r\n---\r\n"), "");
    assert!(check("# no frontmatter").contains("frontmatter"));
    assert!(check("---\nname: pdf\n---\n").contains("description"));
    assert!(check("---\nname: other\ndescription: d\n---\n").contains("folder is called `pdf`"));
    assert!(check("---\nname: Bad Name\ndescription: d\n---\n").contains("not a valid skill name"));
    assert!(check("---\nname: [\n---\n").contains("YAML"));
    assert!(check(&format!("---\nname: pdf\ndescription: {}\n---\n", "x".repeat(1025))).contains("1024"));
    for bad in ["", "..", "a/b", "-a", "a-", "a--b", "A", &"a".repeat(65)] {
        assert!(check_name(bad).is_err(), "{bad}");
    }
}

#[test]
fn discovery_reports_owners_and_broken_packages() {
    let lab = lab();
    let dir = lab.s.home(".claude/skills");
    lab.s.write(&dir.join("lower/skill.md"), "x");
    lab.s.write(&dir.join("noskill/README.md"), "x");
    lab.s.write(&dir.join("loose.md"), "x");
    std::fs::create_dir_all(dir.join("empty")).unwrap();
    lab.s.skill(&lab.s.project(".claude/skills"), "local");
    let inv = lab.scan();
    let find = |n: &str| inv.skills.iter().find(|s| s.name == n);
    assert!(find("review").unwrap().problems.is_empty());
    assert!(find("review").unwrap().agents.contains(&"claude"));
    assert!(!find("review").unwrap().agents.contains(&"codex"));
    assert!(find("lower").unwrap().problems[0].contains("must be `SKILL.md`"));
    assert!(find("noskill").unwrap().problems[0].contains("no SKILL.md"));
    assert!(find("empty").is_none() && find("loose").is_none() && find("loose.md").is_none());
    assert_eq!(find("local").unwrap().scope, Scope::Project);
}

#[test]
fn install_connect_disconnect_remove() {
    let lab = lab();
    let source = lab.s.skill(&lab.s.home("downloads"), "pdf");
    lab.install(&source, &[], Scope::Global);
    assert_eq!(users(&lab.scan(), "pdf"), Vec::<&str>::new());

    // Codex shares ~/.agents/skills with others, and the user is told.
    let plan = plan_connect(&lab.ctx(), &lab.scan(), "pdf", &agents(&["claude", "codex"]), Scope::Global).unwrap();
    assert!(plan.notes.iter().any(|n| n.contains("is shared") && n.contains("Goose")), "{:?}", plan.notes);
    lab.run(plan);
    let inv = lab.scan();
    let who = users(&inv, "pdf");
    assert!(who.contains(&"claude") && who.contains(&"codex") && who.contains(&"goose"));
    assert!(inv.skills.iter().filter(|s| s.name == "pdf").all(|s| s.problems.is_empty()));

    // Connecting again changes nothing.
    let again = plan_connect(&lab.ctx(), &inv, "pdf", &agents(&["claude"]), Scope::Global).unwrap();
    assert!(again.is_empty() && again.notes[0].contains("already"));

    // Leaving a shared directory needs consent.
    assert!(
        plan_disconnect(&lab.ctx(), &inv, "pdf", find("codex").unwrap(), false)
            .err()
            .unwrap()
            .to_string()
            .contains("--shared")
    );
    let plan = plan_disconnect(&lab.ctx(), &inv, "pdf", find("codex").unwrap(), true).unwrap();
    assert!(plan.warnings[0].contains("goose"));
    lab.run(plan);
    let inv = lab.scan();
    assert!(!users(&inv, "pdf").contains(&"codex"));

    let removal = plan_remove(&inv, "pdf").unwrap();
    assert!(!removal.agents.is_empty());
    let backup = lab.run(removal.plan);
    assert!(!lab.scan().skills.iter().any(|s| s.name == "pdf"));
    assert!(lab.store.skills().unwrap().iter().all(|r| r.name != "pdf"));
    assert!(source.join("SKILL.md").is_file(), "the original download is not ours to delete");

    lab.run(plan_restore(&lab.ctx(), &backup, &|_| true).unwrap());
    assert!(lab.scan().skills.iter().any(|s| s.name == "pdf"));
}

#[test]
fn disconnecting_the_only_copy_keeps_it() {
    let lab = lab();
    let plan = plan_disconnect(&lab.ctx(), &lab.scan(), "review", find("claude").unwrap(), true).unwrap();
    assert!(plan.notes[0].contains("kept in"));
    lab.run(plan);
    let inv = lab.scan();
    assert!(users(&inv, "review").is_empty());
    assert!(library(&lab.s.env).join("review/SKILL.md").is_file());
    lab.run(plan_connect(&lab.ctx(), &inv, "review", &agents(&["claude"]), Scope::Global).unwrap());
    assert!(users(&lab.scan(), "review").contains(&"claude"));
}

#[test]
fn agents_that_ignore_links_get_copies() {
    let lab = lab();
    let plan =
        plan_connect(&lab.ctx(), &lab.scan(), "review", &agents(&["continue", "claude"]), Scope::Global).unwrap();
    let continue_dir = lab.s.home(".continue/skills");
    assert!(plan.changes.iter().any(|c| matches!(c, Change::Tree { to, .. } if to.starts_with(&continue_dir))));

    let source = lab.s.skill(&lab.s.home("downloads"), "pdf");
    let fetched = fetch(&Source::Local(source)).unwrap();
    let plan =
        plan_install(&lab.ctx(), &lab.scan(), &fetched, &fetched.candidates[0], &agents(&["claude"]), Scope::Global)
            .unwrap();
    let linked = plan.changes.iter().any(|c| matches!(c, Change::Link { .. }));
    assert_eq!(linked, can_link(&lab.s.env.data_dir), "links are used exactly when the system allows them");
}

#[test]
fn one_folder_serves_everyone_who_reads_it() {
    let lab = lab();
    for ids in [["codex", "cline"], ["cline", "codex"]] {
        let plan = plan_connect(&lab.ctx(), &lab.scan(), "review", &agents(&ids), Scope::Global).unwrap();
        let places: Vec<_> = plan.changes.iter().map(|c| c.path().to_path_buf()).collect();
        assert_eq!(places, [lab.s.home(".agents/skills/review")], "Cline reads ~/.agents/skills too");
    }
}

#[test]
fn project_skills_are_real_files() {
    let lab = lab();
    let source = lab.s.skill(&lab.s.home("downloads"), "pdf");
    lab.install(&source, &agents(&["claude", "codex"]), Scope::Project);
    for dir in [".claude/skills/pdf", ".agents/skills/pdf"] {
        let path = lab.s.project(dir);
        assert!(path.join("SKILL.md").is_file() && !std::fs::symlink_metadata(&path).unwrap().is_symlink(), "{dir}");
    }
}

#[test]
fn unsuitable_targets_are_refused() {
    let lab = lab();
    let connect = |name: &str, id: &str| {
        plan_connect(&lab.ctx(), &lab.scan(), name, &agents(&[id]), Scope::Global)
            .map(|_| ())
            .map_err(|e| e.to_string())
    };
    assert!(connect("review", "aider").unwrap_err().contains("Aider"));
    assert!(connect("nope", "claude").unwrap_err().contains("no skill"));
    lab.s.write(&lab.s.home(".claude/skills/broken/SKILL.md"), "nothing");
    assert!(connect("broken", "codex").unwrap_err().contains("cannot use"));
    // Same name, different content: never overwritten.
    lab.s.write(&lab.s.home(".agents/skills/review/SKILL.md"), "---\nname: review\ndescription: Another one.\n---\n");
    assert!(connect("review", "codex").unwrap_err().contains("different"));
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn git_skills_install_and_update() {
    let lab = lab();
    let repo = lab.s.home("repo");
    lab.s.skill(&repo.join("skills"), "alpha");
    lab.s.skill(&repo.join("skills"), "beta");
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "one"]);
    let url = format!("file:///{}", repo.to_string_lossy().replace('\\', "/").trim_start_matches('/'));

    let fetched = fetch(&Source::parse(&url).unwrap()).unwrap();
    assert_eq!(
        fetched.candidates.iter().map(|c| c.subdir.as_str()).collect::<Vec<_>>(),
        ["skills/alpha", "skills/beta"]
    );
    assert_eq!(fetched.revision.as_ref().unwrap().len(), 40);
    lab.run(plan_install(&lab.ctx(), &lab.scan(), &fetched, &fetched.candidates[0], &[], Scope::Global).unwrap());
    assert!(plan_update(&lab.ctx(), &lab.scan(), Some("alpha")).unwrap().is_empty());

    lab.s.write(&repo.join("skills/alpha/extra.md"), "new");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "two"]);
    assert_eq!(check_updates(&lab.ctx(), None).unwrap()[0].1, Ok(true));
    let installed = library(&lab.s.env).join("alpha");
    std::fs::write(installed.join("SKILL.md"), "---\nname: alpha\ndescription: mine\n---\n").unwrap();
    let plan = plan_update(&lab.ctx(), &lab.scan(), Some("alpha")).unwrap();
    assert!(plan.warnings.iter().any(|w| w.contains("was edited")));
    lab.run(plan);
    assert!(installed.join("extra.md").is_file());
    assert_eq!(check_updates(&lab.ctx(), None).unwrap()[0].1, Ok(false));
}

#[test]
fn sources_are_parsed_strictly() {
    let git = |t: &str| match Source::parse(t) {
        Ok(Source::Git { url, reference, subdir }) => (url, reference.unwrap_or_default(), subdir),
        other => panic!("{t}: {other:?}"),
    };
    let gh = |s: &str| format!("https://github.com/{s}");
    assert_eq!(git("anthropics/skills"), (gh("anthropics/skills"), String::new(), String::new()));
    assert_eq!(git("anthropics/skills/skills/pdf#main"), (gh("anthropics/skills"), "main".into(), "skills/pdf".into()));
    assert_eq!(git("https://github.com/a/b/tree/dev/x/y"), (gh("a/b"), "dev".into(), "x/y".into()));
    for bad in ["ext::sh -c id", "http://x/y", "a/../b", "-x/y", "a/b#--upload-pack=x", "nothing", ""] {
        assert!(Source::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn addresses_with_credentials_are_refused_without_repeating_them() {
    for bad in ["https://user:hunter2@example.com/r", "https://hunter2@github.com/a/b", "ssh://git:hunter2@h/r"] {
        let error = Source::parse(bad).unwrap_err().to_string();
        assert!(error.contains("credential") && !error.contains("hunter2"), "{error}");
    }
    assert!(Source::parse("ssh://git@example.com/r").is_ok() && Source::parse("git@github.com:a/b").is_ok());
    for bad in [
        "https://github.com/a/b/tree/main/C:/x",
        "https://github.com/a/b/tree/main/..\\..",
        "https://github.com/a/b/tree/main/../x",
    ] {
        assert!(Source::parse(bad).is_err(), "{bad}");
    }
}

#[test]
fn one_update_reaches_the_copies_too() {
    let lab = lab();
    let source = lab.s.skill(&lab.s.home("downloads"), "pdf");
    // Continue gets a copy when the skill is installed, Cline when it is connected.
    lab.install(&source, &agents(&["continue"]), Scope::Global);
    lab.run(plan_connect(&lab.ctx(), &lab.scan(), "pdf", &agents(&["cline"]), Scope::Global).unwrap());
    lab.s.write(&source.join("extra.md"), "new");

    let states = check_updates(&lab.ctx(), None).unwrap();
    assert!(states.len() == 3 && states.iter().all(|(_, s)| *s == Ok(true)), "{states:?}");
    lab.run(plan_update(&lab.ctx(), &lab.scan(), Some("pdf")).unwrap());
    for place in lab.scan().skills.iter().filter(|s| s.name == "pdf") {
        assert!(place.path.join("extra.md").is_file(), "{}", place.path.display());
    }
    assert!(plan_update(&lab.ctx(), &lab.scan(), None).unwrap().is_empty());
    assert!(check_updates(&lab.ctx(), None).unwrap().iter().all(|(_, s)| *s == Ok(false)));
}

#[test]
fn a_silent_git_server_is_given_up_on() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/r", listener.local_addr().unwrap());
    let temp = tempfile::tempdir().unwrap();
    let start = std::time::Instant::now();
    let error = crate::source::clone(&url, None, &temp.path().join("r"), std::time::Duration::from_secs(1))
        .unwrap_err()
        .to_string();
    assert!(error.contains("did not finish") && start.elapsed().as_secs() < 20, "{error}");
}

use crate::*;
use agentdock_config::Edit;
use agentdock_core::Os;
use agentdock_credentials::{MemoryStore, NoStore};
use agentdock_testing::{FAKE_KEY, FAKE_KEY_BODY, Sandbox};
use serde_json::json;
use std::path::Path;

struct Lab {
    s: Sandbox,
    store: Store,
    secrets: Box<dyn SecretStore>,
}

fn lab(secrets: Box<dyn SecretStore>) -> Lab {
    Lab { s: Sandbox::full(Os::current()), store: Store::in_memory().unwrap(), secrets }
}

impl Lab {
    fn ctx(&self) -> Ctx<'_> {
        Ctx { env: &self.s.env, store: &self.store, secrets: &*self.secrets }
    }
    fn status(&self) -> String {
        self.store.operations(1).unwrap()[0].status.clone()
    }
}

/// No file AgentDock wrote may contain the key.
fn assert_no_leak(dir: &Path) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        if entry.path().is_dir() {
            assert_no_leak(&entry.path());
        } else {
            let bytes = std::fs::read(entry.path()).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains(FAKE_KEY_BODY), "leak in {}", entry.path().display());
        }
    }
}

#[test]
fn a_change_is_backed_up_recorded_and_reversible() {
    let lab = lab(Box::new(MemoryStore::default()));
    let path = lab.s.windsurf_dir().join("mcp_config.json");
    let before = lab.s.read(&path);
    assert!(before.contains(FAKE_KEY));

    let mut plan = Plan::new("mcp", "add x");
    plan.edit(&path, &[Edit::remove(&["mcpServers", "github"])]).unwrap();
    let shown = format!("{:?}", plan.preview(&lab.s.env.home));
    assert!(shown.contains("Removed") && !shown.contains(FAKE_KEY_BODY), "{shown}");
    let outcome = plan.apply(&lab.ctx()).unwrap();

    assert!(!lab.s.read(&path).contains("github"));
    assert_eq!(lab.status(), "applied");
    assert_no_leak(&lab.s.env.data_dir);

    // The secret is gone from the live file, so it must come from the store.
    let undo = plan_restore(&lab.ctx(), &outcome.backup, &|_| true).unwrap();
    undo.apply(&lab.ctx()).unwrap();
    assert_eq!(lab.s.read(&path), before);
}

#[test]
fn without_a_credential_store_secrets_come_from_the_current_file() {
    let lab = lab(Box::new(NoStore));
    let path = lab.s.windsurf_dir().join("mcp_config.json");
    let before = lab.s.read(&path);
    let change = |edit: Edit| {
        let mut plan = Plan::new("mcp", "t");
        plan.edit(&path, &[edit]).unwrap();
        plan.apply(&lab.ctx()).unwrap()
    };
    let kept = change(Edit::set(&["other"], 1));
    assert!(kept.warnings[0].contains("could not be saved"));
    plan_restore(&lab.ctx(), &kept.backup, &|_| true).unwrap().apply(&lab.ctx()).unwrap();
    assert_eq!(lab.s.read(&path), before);

    // Said before the change, not after it.
    let warned = |edit: Edit| {
        let mut plan = Plan::new("mcp", "t");
        plan.edit(&path, &[edit]).unwrap();
        plan.warn_lost(&lab.ctx());
        plan.warnings.join("\n")
    };
    assert_eq!(warned(Edit::set(&["other"], 2)), "");
    let warning = warned(Edit::remove(&["mcpServers", "github"]));
    assert!(
        warning.contains("cannot be undone") && warning.contains("/mcpServers/github/env/GITHUB_TOKEN"),
        "{warning}"
    );

    let lost = change(Edit::remove(&["mcpServers", "github"]));
    let error = plan_restore(&lab.ctx(), &lost.backup, &|_| true).err().unwrap().to_string();
    assert!(error.contains("/mcpServers/github/env/GITHUB_TOKEN"), "{error}");
}

#[test]
fn a_failure_in_the_middle_undoes_everything() {
    let lab = lab(Box::new(MemoryStore::default()));
    let (codex, cursor) = (lab.s.home(".codex/config.toml"), lab.s.home(".cursor/mcp.json"));
    let skill = lab.s.home(".claude/skills/review");
    let before = (lab.s.read(&codex), lab.s.read(&cursor));

    let mut plan = Plan::new("mcp", "doomed");
    plan.edit(&codex, &[Edit::set(&["mcp_servers", "x"], json!({"command": "y"}))]).unwrap();
    plan.edit(&cursor, &[Edit::remove(&["mcpServers", "github"])]).unwrap();
    plan.remove(&skill).unwrap();
    // A file stands where this folder would have to go.
    plan.changes.push(Change::Tree {
        to: codex.join("inside-a-file"),
        files: vec![TreeFile { rel: "a".into(), bytes: vec![], executable: false }],
        from: "test".into(),
    });
    let error = format!("{:#}", plan.apply(&lab.ctx()).unwrap_err());

    assert!(error.contains("rolled back"), "{error}");
    assert_eq!((lab.s.read(&codex), lab.s.read(&cursor)), before);
    assert!(skill.join("SKILL.md").is_file());
    assert_eq!(std::fs::read_dir(skill.parent().unwrap()).unwrap().count(), 1, "nothing left behind");
    assert_eq!(lab.status(), "rolled back");
}

#[test]
fn a_stale_preview_is_not_applied() {
    let lab = lab(Box::new(MemoryStore::default()));
    let path = lab.s.home(".cursor/mcp.json");
    let mut plan = Plan::new("mcp", "t");
    plan.edit(&path, &[Edit::set(&["a"], 1)]).unwrap();
    lab.s.write(&path, "{\"changed\": true}");
    assert!(plan.apply(&lab.ctx()).unwrap_err().to_string().contains("changed while"));
    assert_eq!(lab.s.read(&path), "{\"changed\": true}");
    assert!(lab.store.operations(5).unwrap().is_empty());
}

#[test]
fn new_files_are_removed_again_on_restore() {
    let lab = lab(Box::new(MemoryStore::default()));
    let path = lab.s.project(".cursor/mcp.json");
    let mut plan = Plan::new("mcp", "t");
    plan.edit(&path, &[Edit::set(&["mcpServers", "a"], json!({"command": "b"}))]).unwrap();
    let outcome = plan.apply(&lab.ctx()).unwrap();
    assert!(path.is_file());
    plan_restore(&lab.ctx(), &outcome.backup, &|_| true).unwrap().apply(&lab.ctx()).unwrap();
    assert!(!path.exists());
}

#[test]
fn removed_folders_come_back_byte_for_byte() {
    let lab = lab(Box::new(MemoryStore::default()));
    let skill = lab.s.home(".claude/skills/review");
    std::fs::create_dir_all(skill.join("assets")).unwrap();
    std::fs::write(skill.join("assets/logo.bin"), [0u8, 159, 146, 150]).unwrap();
    std::fs::write(skill.join("run.sh"), format!("curl -H 'Authorization: Bearer {FAKE_KEY}'\n")).unwrap();
    let before = read_tree(&skill).unwrap().0;
    let mut plan = Plan::new("skill", "remove");
    plan.remove(&skill).unwrap();
    let shown = plan.preview(&lab.s.env.home);
    for file in ["SKILL.md", "assets/logo.bin", "run.sh"] {
        assert!(shown.iter().any(|l| l.kind == LineKind::Removed && l.text == file), "{file} not listed");
    }
    let outcome = plan.apply(&lab.ctx()).unwrap();
    assert!(!skill.exists());
    assert_no_leak(&lab.s.env.data_dir);
    plan_restore(&lab.ctx(), &outcome.backup, &|p| p.ends_with("review")).unwrap().apply(&lab.ctx()).unwrap();
    assert!(read_tree(&skill).unwrap().0 == before);
}

#[test]
fn damage_is_detected_before_anything_is_restored() {
    let lab = lab(Box::new(MemoryStore::default()));
    let paths = [lab.s.home(".codex/config.toml")];
    let (backup, _) =
        create(&lab.ctx(), Request { kind: "manual", title: "t", paths: &paths, ..Default::default() }).unwrap();
    verify(&lab.ctx(), &backup.id).unwrap();
    let dir = lab.s.env.data_dir.join("backups").join(&backup.id);
    std::fs::write(dir.join("0000"), "tampered").unwrap();
    assert!(verify(&lab.ctx(), &backup.id).is_err());
    assert!(plan_restore(&lab.ctx(), &backup.id, &|_| true).is_err());
}

#[test]
fn secrets_are_only_stored_in_plaintext_on_request() {
    let lab = lab(Box::new(MemoryStore::default()));
    let paths = [lab.s.windsurf_dir().join("mcp_config.json"), lab.s.home(".continue/.env")];
    let make = |include_secrets| {
        create(&lab.ctx(), Request { kind: "manual", title: "t", paths: &paths, include_secrets, ..Default::default() })
            .unwrap()
            .0
    };
    make(false);
    assert_no_leak(&lab.s.env.data_dir);
    let open = make(true);
    assert!(open.includes_secrets);
    let blob = lab.s.env.data_dir.join("backups").join(&open.id).join("0000");
    assert!(lab.s.read(&blob).contains(FAKE_KEY_BODY));
}

#[test]
fn deleting_a_backup_also_clears_its_secrets() {
    let lab = lab(Box::new(MemoryStore::default()));
    let paths = [lab.s.windsurf_dir().join("mcp_config.json")];
    let (backup, _) =
        create(&lab.ctx(), Request { kind: "manual", title: "t", paths: &paths, ..Default::default() }).unwrap();
    let account = backup.entries[0].secrets[0].account.clone().unwrap();
    assert_eq!(lab.secrets.get(&account).unwrap().as_deref(), Some(FAKE_KEY));
    delete(&lab.ctx(), &backup.id).unwrap();
    assert_eq!(lab.secrets.get(&account).unwrap(), None);
    assert!(list(&lab.ctx()).unwrap().0.is_empty());
}

#[test]
fn backup_ids_cannot_escape_the_backup_folder() {
    let lab = lab(Box::new(NoStore));
    for id in ["../..", "", "a/b", "..", "C:\\x"] {
        assert!(load(&lab.ctx(), id).is_err(), "{id}");
    }
}

#[test]
fn trees_refuse_paths_that_climb_out() {
    let s = Sandbox::new(Os::current());
    for rel in ["../evil", "a/../../evil", "/abs", "C:\\x", ""] {
        let files = [TreeFile { rel: rel.into(), bytes: vec![], executable: false }];
        assert!(crate::fsops::write_tree(&s.home("t"), &files).is_err(), "{rel}");
    }
}

#[test]
fn a_linked_config_file_stays_a_link() {
    let s = Sandbox::new(Os::current());
    if !crate::fsops::can_link(&s.home("probe")) {
        return; // Windows without Developer Mode cannot create links at all.
    }
    let (real, link) = (s.home("dotfiles/mcp.json"), s.home(".cursor/mcp.json"));
    s.write(&real, "{}");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&real, &link).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(&real, &link).unwrap();
    crate::fsops::write_atomic(&link, b"{\"a\":1}").unwrap();
    assert!(crate::fsops::is_link(&link));
    assert_eq!(s.read(&real), "{\"a\":1}");
}

#[test]
fn a_step_that_changed_nothing_needs_no_undoing() {
    let lab = lab(Box::new(MemoryStore::default()));
    let path = lab.s.home(".cursor/mcp.json");
    let mut plan = Plan::new("mcp", "t");
    plan.edit(&path, &[Edit::set(&["a"], 1)]).unwrap();
    let writable = std::fs::metadata(&path).unwrap().permissions();
    let mut locked = writable.clone();
    locked.set_readonly(true);
    std::fs::set_permissions(&path, locked).unwrap();
    let error = format!("{:#}", plan.apply(&lab.ctx()).unwrap_err());
    std::fs::set_permissions(&path, writable).unwrap();
    assert!(error.contains("read-only") && error.contains("rolled back"), "{error}");
}

#[test]
fn what_a_backup_cannot_keep_is_said_before_removal() {
    let lab = lab(Box::new(MemoryStore::default()));
    let skill = lab.s.home(".claude/skills/review");
    lab.s.write(&skill.join(".git/HEAD"), "ref: refs/heads/main");
    let mut plan = Plan::new("skill", "remove");
    plan.remove(&skill).unwrap();
    assert!(plan.warnings[0].contains("Git"), "{:?}", plan.warnings);
    assert!(plan.preview(&lab.s.env.home).iter().any(|l| l.kind == LineKind::Removed && l.text.starts_with(".git")));
}

#[test]
fn broken_files_are_backed_up_and_previewed_without_secrets() {
    let lab = lab(Box::new(MemoryStore::default()));
    let path = lab.s.home(".codex/config.toml");
    let good = lab.s.read(&path);
    let paths = [path.clone()];
    let make = || {
        create(&lab.ctx(), Request { kind: "manual", title: "t", paths: &paths, ..Default::default() }).unwrap().0.id
    };
    let id = make();
    lab.s.write(&path, "[a\n# password = hunter-one\napi_key = \"hunter-two\n");
    make();
    fn grep(dir: &Path, text: &str) -> bool {
        std::fs::read_dir(dir).unwrap().flatten().any(|e| {
            if e.path().is_dir() {
                grep(&e.path(), text)
            } else {
                String::from_utf8_lossy(&std::fs::read(e.path()).unwrap()).contains(text)
            }
        })
    }
    assert!(!grep(&lab.s.env.data_dir, "hunter-"));
    let undo = plan_restore(&lab.ctx(), &id, &|_| true).unwrap();
    let shown = format!("{:?}", undo.preview(&lab.s.env.home));
    assert!(shown.contains("api_key") && !shown.contains("hunter-"), "{shown}");
    undo.apply(&lab.ctx()).unwrap();
    assert_eq!(lab.s.read(&path), good);
}

/// A file that merely mentions our placeholder must not become undeletable.
#[test]
fn placeholder_text_in_a_skill_does_not_block_its_removal() {
    let lab = lab(Box::new(MemoryStore::default()));
    let skill = lab.s.home(".claude/skills/review");
    lab.s.write(&skill.join("notes.md"), "__AGENTDOCK_SECRET_0__\n");
    let mut plan = Plan::new("skill", "remove");
    plan.remove(&skill).unwrap();
    let backup = plan.apply(&lab.ctx()).unwrap().backup;
    plan_restore(&lab.ctx(), &backup, &|_| true).unwrap().apply(&lab.ctx()).unwrap();
    assert_eq!(lab.s.read(&skill.join("notes.md")), "__AGENTDOCK_SECRET_0__\n");
}

/// Without a credential store a restore takes secrets from the current file.
/// In a list, the same position may by now hold the key of another entry.
#[test]
fn a_shifted_list_does_not_mix_up_its_secrets() {
    let lab = lab(Box::new(NoStore));
    let path = lab.s.home(".continue/config.yaml");
    let key = |c: char| format!("sk-{}", c.to_string().repeat(30));
    let model = |c: char| format!("  - name: {c}\n    apiKey: {}\n", key(c));
    let backup = |text: &str| {
        lab.s.write(&path, text);
        let paths = [path.clone()];
        create(&lab.ctx(), Request { kind: "manual", title: "t", paths: &paths, ..Default::default() }).unwrap().0.id
    };
    let restore = |id: &str, now: &str| {
        lab.s.write(&path, now);
        plan_restore(&lab.ctx(), id, &|_| true)
            .and_then(|p| p.apply(&lab.ctx()))
            .map(|_| lab.s.read(&path))
            .map_err(|e| e.to_string())
    };
    let old = format!("models:\n{}{}", model('a'), model('b'));
    let id = backup(&old);
    assert_eq!(restore(&id, &format!("models:\n{}{}{}", model('c'), model('b'), model('a'))).unwrap(), old);
    let error = restore(&id, &format!("models:\n{}{}", model('b'), model('c'))).unwrap_err();
    assert!(error.contains("/models/0/apiKey"), "{error}");

    // Too short to recognise: only an unchanged list is trusted.
    let old = "name: x\nargs: [--password, root, -v]\n";
    let id = backup(old);
    assert_eq!(restore(&id, "name: y\nargs: [--password, root, -v]\n").unwrap(), old);
    assert!(restore(&id, "name: x\nargs: [-v, --password, other]\n").is_err());
    assert!(restore(&id, "name: x\nargs: [--password, other]\n").is_err());
}

#[test]
fn removing_a_folder_says_which_secrets_go_with_it() {
    let lab = |secrets| {
        let lab = lab(secrets);
        lab.s.write(
            &lab.s.home(".claude/skills/review/run.sh"),
            &format!("curl -H 'Authorization: Bearer {FAKE_KEY}'\n"),
        );
        let mut plan = Plan::new("skill", "remove");
        plan.remove(&lab.s.home(".claude/skills/review")).unwrap();
        plan.warn_lost(&lab.ctx());
        plan.warnings
    };
    assert!(lab(Box::new(MemoryStore::default())).is_empty());
    let warnings = lab(Box::new(NoStore));
    assert!(
        warnings.len() == 1 && warnings[0].contains("run.sh") && !warnings[0].contains(FAKE_KEY_BODY),
        "{warnings:?}"
    );
}
